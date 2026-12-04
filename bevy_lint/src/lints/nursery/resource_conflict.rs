//! Checks for systems with parameters that access the same resource in conflicting ways.
//!
//! # Motivation
//!
//! A system may not access a resource mutably more than once, or both mutably and immutably,
//! because that would break Rust's aliasing rules. Because Bevy checks this when the system is
//! initialized, breaking this rule compiles fine but panics at runtime with [error B0002].
//!
//! This lint catches these conflicts while writing code, before the app is run.
//!
//! [error B0002]: https://bevy.org/learn/errors/b0002
//!
//! # Known Issues
//!
//! This lint checks every function whose parameters look like system parameters, so it may also
//! lint functions that take resources by value but are never used as systems.
//!
//! # Example
//!
//! ```
//! # use bevy::prelude::*;
//! #
//! #[derive(Resource)]
//! struct Score(u32);
//!
//! // `Res<Score>` and `ResMut<Score>` conflict.
//! fn update_score(score: Res<Score>, mut score_mut: ResMut<Score>) {
//!     score_mut.0 = score.0 + 1;
//! }
//! ```
//!
//! Use instead:
//!
//! ```
//! # use bevy::prelude::*;
//! #
//! # #[derive(Resource)]
//! # struct Score(u32);
//! #
//! // `ResMut<Score>` can also be used to read the score.
//! fn update_score(mut score: ResMut<Score>) {
//!     score.0 += 1;
//! }
//! ```

use clippy_utils::diagnostics::span_lint_and_then;
use rustc_hir::{Body, FnDecl, intravisit::FnKind};
use rustc_lint::{LateContext, LateLintPass};
use rustc_span::{Span, def_id::LocalDefId};

use crate::{
    declare_bevy_lint, declare_bevy_lint_pass,
    utils::system_access::{Access, ParamKind, collect_system_params, short_ty_name},
};

declare_bevy_lint! {
    pub(crate) RESOURCE_CONFLICT,
    super::Nursery,
    "system parameters access the same resource in conflicting ways",
}

declare_bevy_lint_pass! {
    pub(crate) ResourceConflict => [RESOURCE_CONFLICT],
}

impl<'tcx> LateLintPass<'tcx> for ResourceConflict {
    fn check_fn(
        &mut self,
        cx: &LateContext<'tcx>,
        kind: FnKind<'tcx>,
        decl: &'tcx FnDecl<'tcx>,
        body: &'tcx Body<'tcx>,
        fn_span: Span,
        def_id: LocalDefId,
    ) {
        if fn_span.in_external_macro(cx.tcx.sess.source_map()) {
            return;
        }

        let params = collect_system_params(cx, kind, decl, body, def_id);

        let resources: Vec<_> = params
            .iter()
            .filter_map(|param| match &param.kind {
                ParamKind::Resource(resource) => Some((param, resource)),
                ParamKind::Query(_) => None,
            })
            .collect();

        for (index, &(later, later_resource)) in resources.iter().enumerate() {
            for &(earlier, earlier_resource) in &resources[..index] {
                if !earlier_resource.conflicts_with(later_resource) {
                    continue;
                }

                let help = match (earlier_resource.access, later_resource.access) {
                    (Access::Read, _) => format!(
                        "remove `{}`, as `{}` can also read the resource",
                        earlier.name,
                        later_resource.param_ty_name(),
                    ),
                    (_, Access::Read) => format!(
                        "remove `{}`, as `{}` can also read the resource",
                        later.name,
                        earlier_resource.param_ty_name(),
                    ),
                    (Access::Write, Access::Write) => format!(
                        "remove one of the `{}` parameters",
                        later_resource.param_ty_name(),
                    ),
                };

                span_lint_and_then(
                    cx,
                    RESOURCE_CONFLICT,
                    later.span,
                    format!(
                        "`{}` accesses resource `{}` in a way that conflicts with `{}`",
                        later.name,
                        short_ty_name(later_resource.ty),
                        earlier.name,
                    ),
                    |diag| {
                        diag.span_label(earlier.span, "resource also accessed here");
                        diag.help(help);
                    },
                );
            }
        }
    }
}
