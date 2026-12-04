//! Tests the `resource_conflict` lint on queries that may match the entities resources are stored
//! on.

#![feature(register_tool)]
#![register_tool(bevy)]
#![deny(bevy::resource_conflict)]

use bevy::{ecs::resource::IsResource, prelude::*};

#[derive(Resource)]
struct R;

struct N;

fn main() {
    App::new()
        .add_systems(
            Update,
            (
                entity_mut,
                entity_mut_without_is_resource,
                entity_mut_without_resource,
                entity_ref,
                entity_ref_res_mut,
                component,
                entity,
                non_send,
            ),
        )
        .run();
}

fn entity_mut(
    //~v HELP: add `Without<IsResource>` to `_a`
    _a: Query<EntityMut>,
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_a`
    _b: Res<R>,
) {
}

fn entity_mut_without_is_resource(_a: Query<EntityMut, Without<IsResource>>, _b: Res<R>) {}

fn entity_mut_without_resource(_a: Query<EntityMut, Without<R>>, _b: Res<R>) {}

fn entity_ref(_a: Query<EntityRef>, _b: Res<R>) {}

fn entity_ref_res_mut(
    //~v HELP: add `Without<IsResource>` to `_a`
    _a: Query<EntityRef>,
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_a`
    _b: ResMut<R>,
) {
}

fn component(
    _a: Res<R>,
    //~| HELP: add `Without<IsResource>` to `_b`
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_a`
    _b: Query<&mut R>,
) {
}

fn entity(_a: Query<Entity>, _b: ResMut<R>) {}

fn non_send(_a: Query<EntityMut, Without<IsResource>>, _b: NonSend<N>) {}
