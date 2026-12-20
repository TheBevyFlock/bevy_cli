//! Tests the `Without<T>` filters suggested by the `query_conflict` lint.

#![feature(register_tool)]
#![register_tool(bevy)]
#![deny(bevy::query_conflict)]

use bevy::prelude::*;

#[derive(Component)]
struct A;

#[derive(Component)]
struct B;

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Enemy;

// Suggestions are not made for aliases, as editing the alias could affect other systems.
type MutA<'w, 's> = Query<'w, 's, &'static mut A>;

fn main() {
    App::new()
        .add_systems(
            Update,
            (
                no_filter,
                single_filter,
                tuple_filter,
                queried_marker,
                earlier_param,
                no_candidate,
                alias,
                external_types,
            ),
        )
        .run();
}

fn no_filter(
    _a: Query<&mut A, With<Player>>,
    //~| HELP: add `Without<Player>` to `_b`
    //~| HELP: if both queries may access the same entity, use a `ParamSet` instead
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn single_filter(
    _a: Query<&mut A, With<Player>>,
    //~| HELP: add `Without<Player>` to `_b`
    //~| HELP: if both queries may access the same entity, use a `ParamSet` instead
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A, With<Enemy>>,
) {
}

fn tuple_filter(
    _a: Query<&mut A, With<Player>>,
    //~| HELP: add `Without<Player>` to `_b`
    //~| HELP: if both queries may access the same entity, use a `ParamSet` instead
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A, (With<Enemy>, With<B>)>,
) {
}

fn queried_marker(
    _a: Query<(&mut A, &B)>,
    //~| HELP: add `Without<B>` to `_b`
    //~| HELP: if both queries may access the same entity, use a `ParamSet` instead
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn earlier_param(
    //~v HELP: add `Without<Player>` to `_a`
    _a: Query<&mut A>,
    //~| HELP: if both queries may access the same entity, use a `ParamSet` instead
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A, With<Player>>,
) {
}

fn no_candidate(
    _a: Query<&mut A>,
    //~| HELP: use a `ParamSet`, or add a `Without<..>` filter to make the queries disjoint
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn alias(
    _a: MutA,
    //~| HELP: use a `ParamSet`, or add a `Without<..>` filter to make the queries disjoint
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A, With<Player>>,
) {
}

fn external_types(
    _a: Query<&mut Transform, With<Camera>>,
    //~| HELP: add `Without<Camera>` to `_b`
    //~| HELP: if both queries may access the same entity, use a `ParamSet` instead
    //~v ERROR: `_b` accesses `Transform` in a way that conflicts with `_a`
    _b: Query<&Transform>,
) {
}
