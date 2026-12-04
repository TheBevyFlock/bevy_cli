//! Tests the `query_conflict` lint on derived `QueryData` and `SystemParam` types.

#![feature(register_tool)]
#![register_tool(bevy)]
#![allow(dead_code)]
#![deny(bevy::query_conflict)]

use bevy::{
    ecs::{query::QueryData, system::SystemParam},
    prelude::*,
};

#[derive(Component)]
struct A;

#[derive(Component)]
struct B;

#[derive(QueryData)]
#[query_data(mutable)]
struct Mover {
    a: &'static mut A,
    b: &'static B,
}

#[derive(SystemParam)]
struct Params<'w, 's> {
    q: Query<'w, 's, &'static mut A>,
    commands: Commands<'w, 's>,
}

#[derive(SystemParam)]
struct WithParamSet<'w, 's> {
    set: ParamSet<'w, 's, (Query<'w, 's, &'static mut A>, Query<'w, 's, &'static A>)>,
}

fn main() {
    App::new()
        .add_systems(Update, (query_data, system_param, system_param_fine, param_set))
        .run();
}

fn query_data(
    _a: Query<Mover>,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_a`
    _b: Query<&A>,
) {
}

fn system_param(
    _params: Params,
    //~v ERROR: `_b` accesses `A` in a way that conflicts with `_params.q`
    _b: Query<&A>,
) {
}

fn system_param_fine(_params: Params, _b: Query<&B>) {}

fn param_set(_params: WithParamSet) {}
