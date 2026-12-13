//! Checks for systems with parameters that access the same resource in conflicting ways.
//!
//! # Motivation
//!
//! A system may not access a resource mutably more than once, or both mutably and immutably,
//! because that would break Rust's aliasing rules. Because Bevy checks this when the system is
//! initialized, breaking this rule compiles fine but panics at runtime with [error B0002].
//!
//! Resources are also stored as components on their own entities, which have the `IsResource`
//! component. This means a query that may match those entities, such as `Query<EntityMut>`, also
//! conflicts with `Res<T>` and `ResMut<T>`. Adding a `Without<IsResource>` filter to the query
//! resolves this.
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
//! Some conflicts will not be caught:
//!
//! - `NonSend<T>` and `NonSendMut<T>` are only checked against each other, not against `Res<T>`,
//!   `ResMut<T>`, or queries.
//! - Closures are skipped, as their parameter types are usually inferred rather than written.
//!
//! # Example
//!
//! ```should_panic
//! # use bevy::prelude::*;
//! #
//! #[derive(Resource)]
//! struct Score(u32);
//!
//! // `Res<Score>` and `ResMut<Score>` conflict.
//! fn update_score(score: Res<Score>, mut score_mut: ResMut<Score>) {
//!     score_mut.0 = score.0 + 1;
//! }
//! #
//! # bevy::ecs::system::assert_is_system(update_score);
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
//! #
//! # bevy::ecs::system::assert_is_system(update_score);
//! ```

use clippy_utils::diagnostics::span_lint_and_then;
use rustc_errors::Applicability;
use rustc_hir::{Body, FnDecl, intravisit::FnKind};
use rustc_lint::{LateContext, LateLintPass};
use rustc_span::{Span, def_id::LocalDefId};

use crate::{
    declare_bevy_lint, declare_bevy_lint_pass,
    utils::system_access::{
        Access, ParamKind, ResourceAccess, SystemParamAccess, collect_system_params, short_ty_name,
    },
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

        for (index, later) in params.iter().enumerate() {
            for earlier in &params[..index] {
                let (resource, help) = match (&earlier.kind, &later.kind) {
                    (
                        ParamKind::Resource(earlier_resource),
                        ParamKind::Resource(later_resource),
                    ) => {
                        if !earlier_resource.conflicts_with(later_resource) {
                            continue;
                        }

                        let help = resource_help(earlier, earlier_resource, later, later_resource);
                        (later_resource, Help::Message(help))
                    }
                    (ParamKind::Query(query), ParamKind::Resource(resource)) => {
                        if !query.conflicts_with_resource(cx, resource) {
                            continue;
                        }

                        (resource, Help::ExcludeResources(earlier))
                    }
                    (ParamKind::Resource(resource), ParamKind::Query(query)) => {
                        if !query.conflicts_with_resource(cx, resource) {
                            continue;
                        }

                        (resource, Help::ExcludeResources(later))
                    }
                    (ParamKind::Query(_), ParamKind::Query(_)) => continue,
                };

                span_lint_and_then(
                    cx,
                    RESOURCE_CONFLICT,
                    later.span,
                    format!(
                        "`{}` accesses resource `{}` in a way that conflicts with `{}`",
                        later.name,
                        short_ty_name(resource.ty),
                        earlier.name,
                    ),
                    |diag| {
                        diag.span_label(earlier.span, "resource also accessed here");

                        match help {
                            Help::Message(message) => {
                                diag.help(message);
                            }
                            Help::ExcludeResources(query) => {
                                let message =
                                    format!("add `Without<IsResource>` to `{}`", query.name);

                                if let Some((span, replacement)) =
                                    query.add_without_filter(cx, "IsResource")
                                {
                                    diag.span_suggestion_verbose(
                                        span,
                                        message,
                                        replacement,
                                        // Adding a filter changes which entities the query
                                        // matches, and `IsResource` may not be imported.
                                        Applicability::MaybeIncorrect,
                                    );
                                } else {
                                    diag.help(message);
                                }
                            }
                        }
                    },
                );
            }
        }
    }
}

/// How to resolve a conflict.
enum Help<'a, 'tcx> {
    /// Resolve a conflict between two resource parameters, as described by the message.
    Message(String),
    /// Resolve a conflict between a resource and this query by excluding resource entities from
    /// the query.
    ExcludeResources(&'a SystemParamAccess<'tcx>),
}

/// Returns help for resolving a conflict between two resource parameters.
fn resource_help(
    earlier: &SystemParamAccess<'_>,
    earlier_resource: &ResourceAccess<'_>,
    later: &SystemParamAccess<'_>,
    later_resource: &ResourceAccess<'_>,
) -> String {
    // Removing a parameter is only possible if the user wrote it, rather than it being part of
    // another crate's system parameter.
    if !earlier.editable || !later.editable {
        return "use a `ParamSet` to access these parameters one at a time".to_owned();
    }

    match (earlier_resource.access, later_resource.access) {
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
    }
}
