//! Utilities for describing which components a system's parameters access.
//!
//! Bevy validates a system's parameters at runtime, panicking with [B0001] when two queries access
//! the same component in conflicting ways. This module recreates a conservative subset of that
//! check statically, by inspecting the types of a function's parameters.
//!
//! When a query contains a type that is not understood, it is skipped entirely so that lints built
//! on this module do not emit false positives.
//!
//! [B0001]: https://bevy.org/learn/errors/b0001

use clippy_utils::{
    paths::PathLookup,
    source::snippet,
    ty::{implements_trait, option_arg_ty},
};
use rustc_hir::{
    self as hir, Body, FnDecl, Mutability, PatKind, QPath,
    def::{DefKind, Res},
    intravisit::FnKind,
};
use rustc_lint::LateContext;
use rustc_middle::ty::{Ty, TyKind, print::with_forced_trimmed_paths};
use rustc_span::{Span, def_id::LocalDefId};

use crate::{span_assert_eq, utils::hir_parse::generic_type_at};

/// The system parameters that query entities, all of which take query data and filter arguments.
static QUERY_PATHS: [&PathLookup; 3] = [
    &crate::paths::QUERY,
    &crate::paths::SINGLE,
    &crate::paths::POPULATED,
];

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

/// How two queries, or a query and itself, conflict.
#[derive(Debug)]
pub enum Conflict<'tcx> {
    /// Both access every component, such as with `EntityMut`.
    AllComponents,
    /// Both access these specific components.
    Components(Vec<Ty<'tcx>>),
}

/// The most filter sets a query may have before it is skipped.
///
/// Each `Or<..>` multiplies the number of filter sets, so this keeps deeply nested filters from
/// taking too long to check.
const MAX_FILTER_SETS: usize = 32;

/// A set of filters that an entity must all satisfy, such as `(With<A>, Without<B>)`.
#[derive(Clone, Default, Debug)]
pub struct FilterSet<'tcx> {
    /// Components that the entity must have.
    pub with: Vec<Ty<'tcx>>,
    /// Components that the entity must not have.
    pub without: Vec<Ty<'tcx>>,
}

impl FilterSet<'_> {
    /// Returns true if no entity can satisfy both filter sets, because one requires a component
    /// that the other excludes.
    fn is_ruled_out_by(&self, other: &Self) -> bool {
        self.with.iter().any(|ty| other.without.contains(ty))
            || other.with.iter().any(|ty| self.without.contains(ty))
    }

    /// Returns the filter sets matching entities that satisfy any set in `left` and any set in
    /// `right`.
    ///
    /// Returns [`None`] if there would be more than [`MAX_FILTER_SETS`].
    fn and<'tcx>(
        left: &[FilterSet<'tcx>],
        right: &[FilterSet<'tcx>],
    ) -> Option<Vec<FilterSet<'tcx>>> {
        if left.len() * right.len() > MAX_FILTER_SETS {
            return None;
        }

        let mut sets = Vec::with_capacity(left.len() * right.len());

        for left in left {
            for right in right {
                let mut set = left.clone();
                set.with.extend_from_slice(&right.with);
                set.without.extend_from_slice(&right.without);
                sets.push(set);
            }
        }

        Some(sets)
    }
}

/// The components a query accesses, and the filters that restrict which entities it matches.
#[derive(Debug)]
pub struct QueryAccess<'tcx> {
    /// Components read or written by this query's data.
    pub data: Vec<ComponentAccess<'tcx>>,
    /// Components read by this query's filters, such as `Changed<T>`.
    ///
    /// These are kept separate from [`Self::data`] because Bevy checks a query's filters
    /// independently of its data, so `Query<&mut T, Changed<T>>` does not conflict with itself.
    pub filter_reads: Vec<Ty<'tcx>>,
    /// Set if this query accesses every component, such as with `EntityRef` or `EntityMut`.
    pub all: Option<Access>,
    /// Every entity matched by this query satisfies at least one of these filter sets.
    ///
    /// This mirrors how Bevy represents filters: `Or<..>` creates a set for each of its
    /// branches, while every other filter is added to all sets. This is never empty.
    pub filter_sets: Vec<FilterSet<'tcx>>,
}

impl<'tcx> QueryAccess<'tcx> {
    /// Creates a [`QueryAccess`] from a `Query`, `Single`, or `Populated` type.
    ///
    /// Returns [`None`] if the type is not one of those, or if its data or filters contain a type
    /// that is not understood.
    fn from_query_ty(cx: &LateContext<'tcx>, ty: Ty<'tcx>) -> Option<Self> {
        if !QUERY_PATHS.iter().any(|query| query.matches_ty(cx, ty)) {
            return None;
        }

        let TyKind::Adt(_, args) = ty.kind() else {
            return None;
        };

        let mut types = args.types();
        let (data, filter) = (types.next()?, types.next()?);

        let mut query = Self {
            data: Vec::new(),
            filter_reads: Vec::new(),
            all: None,
            filter_sets: vec![FilterSet::default()],
        };

        let mut required = Vec::new();
        query.add_data(cx, data, &mut required)?;
        query.add_filter_sets(&[FilterSet {
            with: required,
            without: Vec::new(),
        }])?;

        let filter_sets = query.filter_sets_of(cx, filter)?;
        query.add_filter_sets(&filter_sets)?;

        // Bevy implicitly adds `Without<Disabled>` to queries that do not mention `Disabled`.
        if let Some(disabled) = disabled_ty(cx)
            && !query.mentions(disabled)
        {
            for set in &mut query.filter_sets {
                set.without.push(disabled);
            }
        }

        Some(query)
    }

    /// Adds the accesses from query data, such as `&T` or `(&T, Option<&mut U>)`.
    ///
    /// Components that every matched entity must have are pushed to `required`.
    fn add_data(
        &mut self,
        cx: &LateContext<'tcx>,
        ty: Ty<'tcx>,
        required: &mut Vec<Ty<'tcx>>,
    ) -> Option<()> {
        if let TyKind::Ref(_, component, mutability) = ty.kind() {
            self.add_component(*component, Access::from(*mutability), required);
        } else if let TyKind::Tuple(items) = ty.kind() {
            for item in *items {
                self.add_data(cx, item, required)?;
            }
        } else if let Some(inner) = option_arg_ty(cx, ty) {
            // The component is optional, so it is not required.
            self.add_data(cx, inner, &mut Vec::new())?;
        } else if crate::paths::REF.matches_ty(cx, ty) {
            self.add_component(first_type_arg(ty)?, Access::Read, required);
        } else if crate::paths::MUT.matches_ty(cx, ty) {
            self.add_component(first_type_arg(ty)?, Access::Write, required);
        } else if crate::paths::ANY_OF.matches_ty(cx, ty) {
            // `AnyOf<(A, B)>` matches entities that match `A` or `B`, much like `Or<..>`.
            let mut filter_sets = Vec::new();

            for item in tuple_items(first_type_arg(ty)?) {
                let mut item_required = Vec::new();
                self.add_data(cx, item, &mut item_required)?;
                filter_sets.push(FilterSet {
                    with: item_required,
                    without: Vec::new(),
                });
            }

            self.add_filter_sets(&filter_sets)?;
        } else if crate::paths::ENTITY_REF.matches_ty(cx, ty) {
            self.add_all(Access::Read);
        } else if crate::paths::ENTITY_MUT.matches_ty(cx, ty) {
            self.add_all(Access::Write);
        } else if crate::paths::HAS.matches_ty(cx, ty) || crate::paths::ENTITY.matches_ty(cx, ty) {
            // These do not access any component data.
        } else if let TyKind::Adt(adt, args) = ty.kind()
            && adt.is_struct()
            && implements_trait_at(cx, ty, &crate::paths::QUERY_DATA)
        {
            // This is likely a `#[derive(QueryData)]` struct, which accesses its fields.
            for field in adt.all_fields() {
                let field_ty = field.ty(cx.tcx, args).skip_normalization();
                self.add_data(cx, field_ty, required)?;
            }
        } else {
            return None;
        }

        Some(())
    }

    /// Returns the filter sets for a query filter, such as `(With<T>, Without<U>)` or
    /// `Or<(With<T>, With<U>)>`.
    ///
    /// Components read by the filter are added to [`Self::filter_reads`].
    fn filter_sets_of(
        &mut self,
        cx: &LateContext<'tcx>,
        ty: Ty<'tcx>,
    ) -> Option<Vec<FilterSet<'tcx>>> {
        if let TyKind::Tuple(items) = ty.kind() {
            let mut filter_sets = vec![FilterSet::default()];

            for item in *items {
                let item_sets = self.filter_sets_of(cx, item)?;
                filter_sets = FilterSet::and(&filter_sets, &item_sets)?;
            }

            Some(filter_sets)
        } else if crate::paths::WITH.matches_ty(cx, ty) {
            Some(vec![FilterSet {
                with: vec![first_type_arg(ty)?],
                without: Vec::new(),
            }])
        } else if crate::paths::WITHOUT.matches_ty(cx, ty) {
            Some(vec![FilterSet {
                with: Vec::new(),
                without: vec![first_type_arg(ty)?],
            }])
        } else if crate::paths::CHANGED.matches_ty(cx, ty) || crate::paths::ADDED.matches_ty(cx, ty)
        {
            // Change detection filters read the component's change ticks, and only match
            // entities with the component.
            let component = first_type_arg(ty)?;
            self.filter_reads.push(component);

            Some(vec![FilterSet {
                with: vec![component],
                without: Vec::new(),
            }])
        } else if crate::paths::OR.matches_ty(cx, ty) {
            let mut filter_sets = Vec::new();

            for item in tuple_items(first_type_arg(ty)?) {
                filter_sets.extend(self.filter_sets_of(cx, item)?);
            }

            (filter_sets.len() <= MAX_FILTER_SETS).then_some(filter_sets)
        } else {
            None
        }
    }

    /// Restricts this query to entities that also satisfy one of `filter_sets`.
    fn add_filter_sets(&mut self, filter_sets: &[FilterSet<'tcx>]) -> Option<()> {
        self.filter_sets = FilterSet::and(&self.filter_sets, filter_sets)?;
        Some(())
    }

    fn add_component(&mut self, ty: Ty<'tcx>, access: Access, required: &mut Vec<Ty<'tcx>>) {
        self.data.push(ComponentAccess { ty, access });
        required.push(ty);
    }

    fn add_all(&mut self, access: Access) {
        self.all = match self.all {
            Some(Access::Write) => Some(Access::Write),
            _ => Some(access),
        };
    }

    /// Returns true if this query accesses or filters by the component `ty`.
    pub fn mentions(&self, ty: Ty<'tcx>) -> bool {
        self.accesses().any(|component| component.ty == ty)
            || self
                .filter_sets
                .iter()
                .any(|set| set.with.contains(&ty) || set.without.contains(&ty))
    }

    /// Returns the components that every entity matched by this query must have.
    pub fn always_required(&self) -> Vec<Ty<'tcx>> {
        let (first, rest) = self
            .filter_sets
            .split_first()
            .expect("a query always has at least one filter set");

        let mut required = Vec::new();

        for &ty in &first.with {
            if rest.iter().all(|set| set.with.contains(&ty)) {
                push_unique(&mut required, ty);
            }
        }

        required
    }

    /// Returns true if no entity can match both queries, because their filters contradict each
    /// other.
    ///
    /// Like Bevy, this requires every filter set of one query to be ruled out by every filter set
    /// of the other.
    pub fn is_disjoint_with(&self, other: &Self) -> bool {
        self.filter_sets.iter().all(|ours| {
            other
                .filter_sets
                .iter()
                .all(|theirs| ours.is_ruled_out_by(theirs))
        })
    }

    /// Returns how this query conflicts with another, if they access the same component and at
    /// least one of them writes to it.
    ///
    /// This does not consider whether the queries are disjoint.
    pub fn conflict_with(&self, other: &Self) -> Option<Conflict<'tcx>> {
        if let (Some(ours), Some(theirs)) = (self.all, other.all)
            && ours.conflicts(theirs)
        {
            return Some(Conflict::AllComponents);
        }

        let mut conflicts = Vec::new();

        for ours in self.accesses() {
            for theirs in other.accesses() {
                if ours.ty == theirs.ty && ours.access.conflicts(theirs.access) {
                    push_unique(&mut conflicts, ours.ty);
                }
            }
        }

        for (all, query) in [(self.all, other), (other.all, self)] {
            let Some(all) = all else { continue };

            for component in query.accesses() {
                if all.conflicts(component.access) {
                    push_unique(&mut conflicts, component.ty);
                }
            }
        }

        (!conflicts.is_empty()).then_some(Conflict::Components(conflicts))
    }

    /// Returns true if this query may match the entity that `resource` is stored on, and accesses
    /// the resource in a way that conflicts with it.
    ///
    /// Resources are stored as components on their own entities, which are marked with the
    /// `IsResource` component. Like Bevy, a query is only considered disjoint from a resource if
    /// every filter set excludes `IsResource`; `Without<T>` is not enough.
    ///
    /// `NonSend` resources are not checked, as how Bevy stores them is less certain.
    pub fn conflicts_with_resource(
        &self,
        cx: &LateContext<'tcx>,
        resource: &ResourceAccess<'tcx>,
    ) -> bool {
        if resource.non_send {
            return false;
        }

        let excludes_resources = self.filter_sets.iter().all(|set| {
            set.without
                .iter()
                .any(|&ty| crate::paths::IS_RESOURCE.matches_ty(cx, ty))
        });

        if excludes_resources {
            return false;
        }

        self.all.is_some_and(|all| all.conflicts(resource.access))
            || self.accesses().any(|component| {
                component.ty == resource.ty && component.access.conflicts(resource.access)
            })
    }

    /// Returns every component accessed by this query's data and filters.
    fn accesses(&self) -> impl Iterator<Item = ComponentAccess<'tcx>> {
        self.data
            .iter()
            .copied()
            .chain(self.filter_reads.iter().map(|&ty| ComponentAccess {
                ty,
                access: Access::Read,
            }))
    }

    /// Returns the components this query's data accesses more than once, where at least one of
    /// those accesses is a write. Bevy rejects these queries, such as `Query<(&mut T, &T)>`.
    pub fn self_conflicts(&self) -> Vec<Ty<'tcx>> {
        let mut conflicts = Vec::new();

        for (index, ours) in self.data.iter().enumerate() {
            let conflicts_with_all = self.all.is_some_and(|all| all.conflicts(ours.access));

            let conflicts_with_data = self.data[index + 1..]
                .iter()
                .any(|theirs| ours.ty == theirs.ty && ours.access.conflicts(theirs.access));

            if conflicts_with_all || conflicts_with_data {
                push_unique(&mut conflicts, ours.ty);
            }
        }

        conflicts
    }
}

/// A resource accessed by `Res`, `ResMut`, `NonSend`, or `NonSendMut`.
#[derive(Debug)]
pub struct ResourceAccess<'tcx> {
    pub ty: Ty<'tcx>,
    pub access: Access,
    /// True for `NonSend` and `NonSendMut`, which are not compared against `Res` and `ResMut`.
    pub non_send: bool,
}

impl<'tcx> ResourceAccess<'tcx> {
    /// Creates a [`ResourceAccess`] from a `Res`, `ResMut`, `NonSend`, or `NonSendMut` type.
    fn from_resource_ty(cx: &LateContext<'tcx>, ty: Ty<'tcx>) -> Option<Self> {
        let (access, non_send) = if crate::paths::RES.matches_ty(cx, ty) {
            (Access::Read, false)
        } else if crate::paths::RES_MUT.matches_ty(cx, ty) {
            (Access::Write, false)
        } else if crate::paths::NON_SEND.matches_ty(cx, ty) {
            (Access::Read, true)
        } else if crate::paths::NON_SEND_MUT.matches_ty(cx, ty) {
            (Access::Write, true)
        } else {
            return None;
        };

        Some(Self {
            ty: first_type_arg(ty)?,
            access,
            non_send,
        })
    }

    /// Returns true if both parameters access the same resource, and at least one writes to it.
    pub fn conflicts_with(&self, other: &Self) -> bool {
        self.ty == other.ty
            && self.non_send == other.non_send
            && self.access.conflicts(other.access)
    }

    /// Returns the name of the system parameter type, such as `ResMut<T>`.
    pub fn param_ty_name(&self) -> String {
        let param = match (self.non_send, self.access) {
            (false, Access::Read) => "Res",
            (false, Access::Write) => "ResMut",
            (true, Access::Read) => "NonSend",
            (true, Access::Write) => "NonSendMut",
        };

        format!("{param}<{}>", short_ty_name(self.ty))
    }
}

/// The kind of data a system parameter accesses.
#[derive(Debug)]
pub enum ParamKind<'tcx> {
    Query(QueryAccess<'tcx>),
    Resource(ResourceAccess<'tcx>),
}

/// A system parameter, and the data it accesses.
#[derive(Debug)]
pub struct SystemParamAccess<'tcx> {
    /// The name of the parameter, as written in the function signature.
    ///
    /// For parameters nested within a tuple or `#[derive(SystemParam)]` struct, this is the path
    /// to the nested parameter, such as `params.query`. Fields of system parameters defined in
    /// other crates are private, so those are named after the outer parameter instead.
    pub name: String,
    /// False if this parameter is a field of a system parameter defined in another crate, such as
    /// the `Res<Messages<M>>` within `MessageReader<M>`, which the user cannot edit.
    pub editable: bool,
    /// The span of the entire function parameter, including its pattern and type.
    pub span: Span,
    /// The type as written in the function signature, if it is a query that is not nested within
    /// another parameter or hidden behind a type alias.
    ///
    /// This is used to suggest edits to the query, and is [`None`] when editing the type as
    /// written would not be possible.
    pub query_hir_ty: Option<&'tcx hir::Ty<'tcx>>,
    pub kind: ParamKind<'tcx>,
}

impl<'tcx> SystemParamAccess<'tcx> {
    /// Returns an edit that adds a `Without<marker>` filter to this query, as the span to replace
    /// and its replacement.
    ///
    /// Returns [`None`] if this parameter cannot be edited, see [`Self::query_hir_ty`].
    pub fn add_without_filter(
        &self,
        cx: &LateContext<'tcx>,
        marker: &str,
    ) -> Option<(Span, String)> {
        let hir_ty = self.query_hir_ty?;
        let without = format!("Without<{marker}>");

        // Generic arguments 0 and 1 are the `'w` and `'s` lifetimes, which are included even when
        // elided.
        let Some(filter) = generic_type_at(cx, hir_ty, 3) else {
            let data = generic_type_at(cx, hir_ty, 2)?;
            return Some((data.span.shrink_to_hi(), format!(", {without}")));
        };

        match filter.kind {
            hir::TyKind::Tup([]) => Some((filter.span, without)),
            hir::TyKind::Tup([.., last]) => {
                Some((last.span.shrink_to_hi(), format!(", {without}")))
            }
            _ => Some((
                filter.span,
                format!("({}, {without})", snippet(cx, filter.span, "..")),
            )),
        }
    }
}

/// Returns the system parameters of a function that are understood by this module.
///
/// Parameters that are not system parameters, or whose types are not understood, are skipped.
/// Closures are always skipped, as their parameter types are usually inferred rather than
/// written, so there would be nothing for a diagnostic to point at.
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

    // Lifetimes do not matter when comparing components, so we erase them. This also lets us
    // check whether types implement traits without worrying about bound regions.
    let fn_sig = cx.tcx.instantiate_bound_regions_with_erased(
        cx.tcx
            .fn_sig(def_id)
            .instantiate_identity()
            .skip_normalization(),
    );

    let input_tys = fn_sig.inputs();

    let fn_span = cx.tcx.def_span(def_id);

    span_assert_eq!(
        fn_span,
        input_tys.len(),
        body.params.len(),
        "there must be the same number of argument types and parameters"
    );

    span_assert_eq!(
        fn_span,
        input_tys.len(),
        decl.inputs.len(),
        "there must be the same number of argument types and HIR types"
    );

    let mut params = Vec::new();

    for ((&ty, hir_ty), param) in input_tys.iter().zip(decl.inputs).zip(body.params) {
        let name = match param.pat.kind {
            PatKind::Binding(_, _, ident, _) => ident.to_string(),
            _ => snippet(cx, param.pat.span, "_").into_owned(),
        };

        let first_new = params.len();
        add_param(cx, ty, name, true, param.span, &mut params);

        if params.len() == first_new + 1 && is_query_path(cx, hir_ty) {
            params[first_new].query_hir_ty = Some(hir_ty);
        }
    }

    params
}

/// Adds the system parameter of type `ty` to `params`, if it is understood.
///
/// Tuples, `Option<..>`, and `#[derive(SystemParam)]` structs are searched recursively for the
/// parameters they contain.
fn add_param<'tcx>(
    cx: &LateContext<'tcx>,
    ty: Ty<'tcx>,
    name: String,
    editable: bool,
    span: Span,
    params: &mut Vec<SystemParamAccess<'tcx>>,
) {
    if let Some(query) = QueryAccess::from_query_ty(cx, ty) {
        params.push(SystemParamAccess {
            name,
            editable,
            span,
            query_hir_ty: None,
            kind: ParamKind::Query(query),
        });
    } else if let Some(resource) = ResourceAccess::from_resource_ty(cx, ty) {
        params.push(SystemParamAccess {
            name,
            editable,
            span,
            query_hir_ty: None,
            kind: ParamKind::Resource(resource),
        });
    } else if let TyKind::Tuple(items) = ty.kind() {
        for (index, item) in items.iter().enumerate() {
            add_param(cx, item, format!("{name}.{index}"), editable, span, params);
        }
    } else if let Some(inner) = option_arg_ty(cx, ty) {
        add_param(cx, inner, name, editable, span, params);
    } else if let TyKind::Adt(adt, args) = ty.kind()
        && adt.is_struct()
        // `ParamSet` exists to allow conflicting parameters, so we must not look inside it.
        && !crate::paths::PARAM_SET.matches(cx, adt.did())
        && implements_trait_at(cx, ty, &crate::paths::SYSTEM_PARAM)
    {
        let is_local = adt.did().is_local();

        for field in adt.all_fields() {
            let field_ty = field.ty(cx.tcx, args).skip_normalization();

            let field_name = if is_local {
                format!("{name}.{}", field.name)
            } else {
                name.clone()
            };

            add_param(cx, field_ty, field_name, editable && is_local, span, params);
        }
    }
}

/// Returns true if `hir_ty` is written as a path directly to `Query`, `Single`, or `Populated`,
/// rather than to a type alias.
fn is_query_path(cx: &LateContext<'_>, hir_ty: &hir::Ty<'_>) -> bool {
    let hir::TyKind::Path(QPath::Resolved(None, path)) = hir_ty.kind else {
        return false;
    };

    let Res::Def(DefKind::Struct, def_id) = path.res else {
        return false;
    };

    QUERY_PATHS.iter().any(|query| query.matches(cx, def_id))
}

/// Returns true if `ty` implements the trait at `trait_path`.
fn implements_trait_at<'tcx>(
    cx: &LateContext<'tcx>,
    ty: Ty<'tcx>,
    trait_path: &PathLookup,
) -> bool {
    // A path may resolve to multiple traits if several versions of Bevy are in the dependency
    // tree.
    trait_path
        .get(cx)
        .iter()
        .any(|&trait_id| implements_trait(cx, ty, trait_id, &[]))
}

/// Returns the name of a type without its module path, such as `Transform` instead of
/// `bevy::bevy_transform::components::Transform`.
///
/// This is used in diagnostics and suggestions, where the full path is noisy and often refers to
/// private modules that users cannot write themselves.
pub fn short_ty_name(ty: Ty<'_>) -> String {
    with_forced_trimmed_paths!(ty.to_string())
}

/// Returns the type of Bevy's `Disabled` component, if it can be found.
fn disabled_ty<'tcx>(cx: &LateContext<'tcx>) -> Option<Ty<'tcx>> {
    let &def_id = crate::paths::DISABLED.get(cx).first()?;
    Some(
        cx.tcx
            .type_of(def_id)
            .instantiate_identity()
            .skip_normalization(),
    )
}

/// Returns the items of a tuple type, or the type itself if it is not a tuple.
fn tuple_items(ty: Ty<'_>) -> Vec<Ty<'_>> {
    match ty.kind() {
        TyKind::Tuple(items) => items.to_vec(),
        _ => vec![ty],
    }
}

/// Returns the first generic type argument of an ADT, such as `T` in `With<T>`.
fn first_type_arg(ty: Ty<'_>) -> Option<Ty<'_>> {
    let TyKind::Adt(_, args) = ty.kind() else {
        return None;
    };

    args.types().next()
}

/// Pushes `ty` to `tys` if it is not already present.
fn push_unique<'tcx>(tys: &mut Vec<Ty<'tcx>>, ty: Ty<'tcx>) {
    if !tys.contains(&ty) {
        tys.push(ty);
    }
}
