//! Tests the `query_conflict` lint on the wider set of query data, filters, and parameters.

#![feature(register_tool)]
#![register_tool(bevy)]
#![deny(bevy::query_conflict)]

use bevy::{ecs::component::Mutable, prelude::*};

#[derive(Component)]
struct A;

#[derive(Component)]
struct B;

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Enemy;

fn main() {
    App::new()
        .add_systems(
            Update,
            (
                (option, ref_mut, has, entity, any_of, entity_mut, entity_ref, entity_mut_ref),
                (single, populated, option_single, changed, changed_disjoint),
                (or_filter, or_changed, self_conflict, generic::<B>, generic_same::<B>),
            ),
        )
        .run();
}

fn option(
    _a: Query<Option<&mut A>>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn ref_mut(
    _a: Query<Ref<A>>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<Mut<A>>,
) {
}

fn has(_a: Query<Has<A>>, _b: Query<&mut A>) {}

fn entity(_a: Query<Entity>, _b: Query<&mut A>) {}

fn any_of(
    _a: Query<AnyOf<(&mut A, &B)>>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn entity_mut(
    _a: Query<EntityMut>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn entity_ref(_a: Query<EntityRef>, _b: Query<&A>) {}

fn entity_mut_ref(
    _a: Query<EntityMut>,
    //~v ERROR: `_b` accesses all components in a way that conflicts with `_a`
    _b: Query<EntityRef>,
) {
}

fn single(
    _a: Single<&mut A>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn populated(
    _a: Populated<&mut A>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn option_single(
    _a: Option<Single<&mut A>>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn changed(
    _a: Query<&mut A>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<Entity, Changed<A>>,
) {
}

fn changed_disjoint(_a: Query<&mut A, Changed<A>>, _b: Query<&A, Without<A>>) {}

fn or_filter(
    _a: Query<&mut A, Or<(With<Player>, With<Enemy>)>>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A, Without<Player>>,
) {
}

fn or_changed(
    _a: Query<&mut A>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<Entity, Or<(Changed<A>, Added<B>)>>,
) {
}

//~v ERROR: `_a` accesses `A` more than once, mutably
fn self_conflict(_a: Query<(&mut A, &A)>) {}

fn generic<C: Component<Mutability = Mutable>>(_a: Query<&mut C>, _b: Query<&A>) {}

fn generic_same<C: Component<Mutability = Mutable>>(
    _a: Query<&mut C>,
    //~v ERROR: `_b` accesses `C` in a way that conflicts with `_a`
    _b: Query<&C>,
) {
}
