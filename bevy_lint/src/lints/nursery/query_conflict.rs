//! Checks for systems with queries that access the same component in conflicting ways.
//!
//! # Motivation
//!
//! Bevy does not let systems break Rust's aliasing rules: two queries in the same system may not
//! access the same component if at least one of them accesses it mutably, unless the queries are
//! guaranteed to never match the same entity. Because Bevy checks this when the system is
//! initialized, breaking this rule compiles fine but panics at runtime with [error B0001].
//!
//! This lint catches these conflicts while writing code, before the app is run.
//!
//! [error B0001]: https://bevy.org/learn/errors/b0001
//!
//! # Known Issues
//!
//! This lint checks every function whose parameters look like system parameters, so it may also
//! lint functions that take queries by value but are never used as systems.
//!
//! Some conflicts will not be caught:
//!
//! - Parameters that contain types this lint does not understand are skipped.
//! - Closures are skipped, as their parameter types are usually inferred rather than written.
//! - Bevy adds `Without<Disabled>` to queries that do not mention `Disabled`, which this lint
//!   accounts for, but disabling components registered with `World::register_disabling_component()`
//!   are not known.
//!
//! # Example
//!
//! ```should_panic
//! # use bevy::prelude::*;
//! #
//! #[derive(Component)]
//! struct Health(f32);
//!
//! #[derive(Component)]
//! struct Player;
//!
//! #[derive(Component)]
//! struct Enemy;
//!
//! // An entity could have both `Player` and `Enemy`, so these queries conflict.
//! fn randomize_health(
//!     player_query: Query<&mut Health, With<Player>>,
//!     enemy_query: Query<&mut Health, With<Enemy>>,
//! ) {
//!     // ...
//! }
//! #
//! # bevy::ecs::system::assert_is_system(randomize_health);
//! ```
//!
//! Use instead:
//!
//! ```
//! # use bevy::prelude::*;
//! #
//! # #[derive(Component)]
//! # struct Health(f32);
//! #
//! # #[derive(Component)]
//! # struct Player;
//! #
//! # #[derive(Component)]
//! # struct Enemy;
//! #
//! // `Without<Enemy>` guarantees the queries never match the same entity.
//! fn randomize_health(
//!     player_query: Query<&mut Health, (With<Player>, Without<Enemy>)>,
//!     enemy_query: Query<&mut Health, With<Enemy>>,
//! ) {
//!     // ...
//! }
//! #
//! # bevy::ecs::system::assert_is_system(randomize_health);
//! ```
//!
//! If the queries may need to access the same entity, use a [`ParamSet`] instead.
//!
//! [`ParamSet`]: https://docs.rs/bevy/latest/bevy/ecs/system/struct.ParamSet.html

use clippy_utils::diagnostics::{span_lint_and_help, span_lint_and_then};
use rustc_errors::Applicability;
use rustc_hir::{Body, FnDecl, intravisit::FnKind};
use rustc_lint::{LateContext, LateLintPass};
use rustc_middle::ty::Ty;
use rustc_span::{Span, def_id::LocalDefId};

use crate::{
    declare_bevy_lint, declare_bevy_lint_pass,
    utils::system_access::{
        Conflict, ParamKind, QueryAccess, SystemParamAccess, collect_system_params, short_ty_name,
    },
};

declare_bevy_lint! {
    pub(crate) QUERY_CONFLICT,
    super::Nursery,
    "system parameters access the same component in conflicting ways",
}

declare_bevy_lint_pass! {
    pub(crate) QueryConflict => [QUERY_CONFLICT],
}

impl<'tcx> LateLintPass<'tcx> for QueryConflict {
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

        let queries: Vec<_> = params
            .iter()
            .filter_map(|param| match &param.kind {
                ParamKind::Query(query) => Some((param, query)),
                ParamKind::Resource(_) => None,
            })
            .collect();

        for &(param, query) in &queries {
            let conflicts = query.self_conflicts();

            if conflicts.is_empty() {
                continue;
            }

            span_lint_and_help(
                cx,
                QUERY_CONFLICT,
                param.span,
                format!(
                    "`{}` accesses {} more than once, mutably",
                    param.name,
                    format_components(&conflicts),
                ),
                None,
                "access each component at most once per query, or use a `ParamSet` of separate queries",
            );
        }

        for (index, &(later, later_query)) in queries.iter().enumerate() {
            for &(earlier, earlier_query) in &queries[..index] {
                if earlier_query.is_disjoint_with(later_query) {
                    continue;
                }

                let components = match earlier_query.conflict_with(later_query) {
                    None => continue,
                    Some(Conflict::AllComponents) => "all components".to_owned(),
                    Some(Conflict::Components(conflicts)) => format_components(&conflicts),
                };

                span_lint_and_then(
                    cx,
                    QUERY_CONFLICT,
                    later.span,
                    format!(
                        "`{}` accesses {components} in a way that conflicts with `{}`",
                        later.name, earlier.name,
                    ),
                    |diag| {
                        diag.span_label(earlier.span, format!("{components} also accessed here"));

                        // Prefer editing the later query, falling back to the earlier one.
                        let mut suggestions =
                            without_suggestions(cx, later, later_query, earlier_query);

                        if suggestions.is_empty() {
                            suggestions =
                                without_suggestions(cx, earlier, earlier_query, later_query);
                        }

                        if suggestions.is_empty() {
                            diag.help(
                                "use a `ParamSet`, or add a `Without<..>` filter to make the queries disjoint",
                            );
                            return;
                        }

                        for (message, span, replacement) in suggestions {
                            diag.span_suggestion_verbose(
                                span,
                                message,
                                replacement,
                                // Adding a filter changes which entities the query matches.
                                Applicability::MaybeIncorrect,
                            );
                        }

                        diag.help(
                            "if both queries may access the same entity, use a `ParamSet` instead",
                        );
                    },
                );
            }
        }
    }
}

/// Formats a list of components for a diagnostic, such as "`A`, `B`".
fn format_components(components: &[Ty<'_>]) -> String {
    components
        .iter()
        .map(|&ty| format!("`{}`", short_ty_name(ty)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Returns suggestions that add a `Without<T>` filter to `param`, so that it can no longer match
/// the same entities as `other`.
///
/// `T` is only suggested if `other` always requires it, and `param` does not already access or
/// filter by it. Each suggestion is a message, the span to replace, and its replacement.
fn without_suggestions<'tcx>(
    cx: &LateContext<'tcx>,
    param: &SystemParamAccess<'tcx>,
    query: &QueryAccess<'tcx>,
    other: &QueryAccess<'tcx>,
) -> Vec<(String, Span, String)> {
    let candidates: Vec<Ty<'tcx>> = other
        .always_required()
        .into_iter()
        .filter(|&ty| !query.mentions(ty))
        .collect();

    candidates
        .into_iter()
        .filter_map(|ty| {
            let name = short_ty_name(ty);
            let (span, replacement) = param.add_without_filter(cx, &name)?;
            Some((
                format!("add `Without<{name}>` to `{}`", param.name),
                span,
                replacement,
            ))
        })
        .collect()
}
