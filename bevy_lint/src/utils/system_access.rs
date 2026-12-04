//! Utilities for describing which components a system's parameters access.
//!
//! Bevy validates a system's parameters at runtime, panicking with [B0001] when two queries access
//! the same component in conflicting ways. This module recreates a conservative subset of that
//! check statically, by inspecting the types of a function's parameters.
//!
//! When a parameter contains a type that is not understood, it is skipped entirely so that lints
//! built on this module do not emit false positives.
//!
//! [B0001]: https://bevy.org/learn/errors/b0001

use clippy_utils::source::snippet;
use rustc_hir::{Body, FnDecl, Mutability, PatKind, intravisit::FnKind};
use rustc_lint::LateContext;
use rustc_middle::ty::{Ty, TyKind};
use rustc_span::{Span, def_id::LocalDefId};

/// Whether a system parameter reads or writes some data.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Access {
    Read,
    Write,
}

impl Access {
    /// Returns true if two accesses of the same data cannot coexist, which is when at least one
    /// of them is a write.
    pub fn conflicts(self, other: Self) -> bool {
        self == Self::Write || other == Self::Write
    }
}

impl From<Mutability> for Access {
    fn from(mutability: Mutability) -> Self {
        match mutability {
            Mutability::Not => Self::Read,
            Mutability::Mut => Self::Write,
        }
    }
}

/// A single component accessed by a query.
#[derive(Clone, Copy, Debug)]
pub struct ComponentAccess<'tcx> {
    pub ty: Ty<'tcx>,
    pub access: Access,
}

/// The components a query accesses, and the filters that restrict which entities it matches.
#[derive(Default, Debug)]
pub struct QueryAccess<'tcx> {
    /// Components read or written by this query.
    pub data: Vec<ComponentAccess<'tcx>>,
    /// Components that every entity matched by this query must have.
    pub required: Vec<Ty<'tcx>>,
    /// Components that no entity matched by this query may have.
    pub without: Vec<Ty<'tcx>>,
}

impl<'tcx> QueryAccess<'tcx> {
    /// Creates a [`QueryAccess`] from a `Query` type.
    ///
    /// Returns [`None`] if the type is not a `Query`, or if its data or filters contain a type
    /// that is not understood.
    fn from_query_ty(cx: &LateContext<'tcx>, ty: Ty<'tcx>) -> Option<Self> {
        if !crate::paths::QUERY.matches_ty(cx, ty) {
            return None;
        }

        let TyKind::Adt(_, args) = ty.kind() else {
            return None;
        };

        let mut types = args.types();
        let (data, filter) = (types.next()?, types.next()?);

        let mut query = Self::default();
        query.add_data(data)?;
        query.add_filter(cx, filter)?;

        Some(query)
    }

    /// Adds the accesses from query data, such as `&T` or `(&T, &mut U)`.
    fn add_data(&mut self, ty: Ty<'tcx>) -> Option<()> {
        match ty.kind() {
            TyKind::Ref(_, component, mutability) => {
                self.data.push(ComponentAccess {
                    ty: *component,
                    access: Access::from(*mutability),
                });
                self.required.push(*component);
            }
            TyKind::Tuple(items) => {
                for item in *items {
                    self.add_data(item)?;
                }
            }
            _ => return None,
        }

        Some(())
    }

    /// Adds the restrictions from a query filter, such as `With<T>` or `(With<T>, Without<U>)`.
    fn add_filter(&mut self, cx: &LateContext<'tcx>, ty: Ty<'tcx>) -> Option<()> {
        if let TyKind::Tuple(items) = ty.kind() {
            for item in *items {
                self.add_filter(cx, item)?;
            }
        } else if crate::paths::WITH.matches_ty(cx, ty) {
            self.required.push(first_type_arg(ty)?);
        } else if crate::paths::WITHOUT.matches_ty(cx, ty) {
            self.without.push(first_type_arg(ty)?);
        } else {
            return None;
        }

        Some(())
    }

    /// Returns true if no entity can match both queries, because one query requires a component
    /// that the other excludes.
    pub fn is_disjoint_with(&self, other: &Self) -> bool {
        self.required.iter().any(|ty| other.without.contains(ty))
            || other.required.iter().any(|ty| self.without.contains(ty))
    }

    /// Returns the components that both queries access, where at least one of them writes.
    ///
    /// This does not consider whether the queries are disjoint.
    pub fn conflicting_components(&self, other: &Self) -> Vec<Ty<'tcx>> {
        let mut conflicts = Vec::new();

        for ours in &self.data {
            for theirs in &other.data {
                if ours.ty == theirs.ty
                    && ours.access.conflicts(theirs.access)
                    && !conflicts.contains(&ours.ty)
                {
                    conflicts.push(ours.ty);
                }
            }
        }

        conflicts
    }
}

/// The kind of data a system parameter accesses.
#[derive(Debug)]
pub enum ParamKind<'tcx> {
    Query(QueryAccess<'tcx>),
}

/// A system parameter, and the data it accesses.
#[derive(Debug)]
pub struct SystemParamAccess<'tcx> {
    /// The name of the parameter, as written in the function signature.
    pub name: String,
    /// The span of the entire parameter, including its pattern and type.
    pub span: Span,
    pub kind: ParamKind<'tcx>,
}

/// Returns the system parameters of a function that are understood by this module.
///
/// Parameters that are not system parameters, or whose types are not understood, are skipped.
/// Closures are always skipped, as they are rarely used as systems with conflicting parameters.
pub fn collect_system_params<'tcx>(
    cx: &LateContext<'tcx>,
    kind: FnKind<'tcx>,
    decl: &'tcx FnDecl<'tcx>,
    body: &'tcx Body<'tcx>,
    def_id: LocalDefId,
) -> Vec<SystemParamAccess<'tcx>> {
    if matches!(kind, FnKind::Closure) {
        return Vec::new();
    }

    let fn_sig = cx
        .tcx
        .fn_sig(def_id)
        .instantiate_identity()
        .skip_normalization();

    let input_tys = fn_sig.inputs().skip_binder();

    // These should always be the same length, but if they are not then we cannot reliably pair
    // types with their parameters.
    if input_tys.len() != body.params.len() || input_tys.len() != decl.inputs.len() {
        return Vec::new();
    }

    input_tys
        .iter()
        .zip(body.params)
        .filter_map(|(&ty, param)| {
            let kind = ParamKind::Query(QueryAccess::from_query_ty(cx, ty)?);

            let name = match param.pat.kind {
                PatKind::Binding(_, _, ident, _) => ident.to_string(),
                _ => snippet(cx, param.pat.span, "_").into_owned(),
            };

            Some(SystemParamAccess {
                name,
                span: param.span,
                kind,
            })
        })
        .collect()
}

/// Returns the first generic type argument of an ADT, such as `T` in `With<T>`.
fn first_type_arg(ty: Ty<'_>) -> Option<Ty<'_>> {
    let TyKind::Adt(_, args) = ty.kind() else {
        return None;
    };

    args.types().next()
}
