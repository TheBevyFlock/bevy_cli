//! Tests the `query_conflict` lint on queries made of references, `With`, and `Without`.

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

type MutA<'w, 's> = Query<'w, 's, &'static mut A>;

fn main() {
    App::new()
        .add_systems(
            Update,
            (
                write_read,
                write_write,
                read_read,
                tuple,
                with_without,
                with_with,
                queried_disjoint,
                param_set,
                alias,
            ),
        )
        .run();
}

fn write_read(
    _a: Query<&mut A>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn write_write(
    _a: Query<&mut A>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&mut A>,
) {
}

fn read_read(_a: Query<&A>, _b: Query<&A>) {}

fn tuple(
    _a: Query<(&B, &mut A)>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn with_without(_a: Query<&mut A, With<Player>>, _b: Query<&A, Without<Player>>) {}

fn with_with(
    _a: Query<&mut A, With<Player>>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&mut A, With<Enemy>>,
) {
}

fn queried_disjoint(_a: Query<(&mut A, &B)>, _b: Query<&A, Without<B>>) {}

fn param_set(_set: ParamSet<(Query<&mut A>, Query<&A>)>) {}

fn alias(
    _a: MutA,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}
