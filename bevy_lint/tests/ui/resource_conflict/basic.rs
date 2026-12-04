//! Tests the `resource_conflict` lint on `Res`, `ResMut`, `NonSend`, and `NonSendMut`.

#![feature(register_tool)]
#![register_tool(bevy)]
#![allow(dead_code)]
#![deny(bevy::resource_conflict)]

use bevy::{ecs::system::SystemParam, prelude::*};

#[derive(Resource)]
struct R;

#[derive(Resource)]
struct S;

struct N;

#[derive(Message)]
struct M;

#[derive(SystemParam)]
struct Params<'w> {
    r: ResMut<'w, R>,
}

fn main() {
    App::new()
        .add_systems(
            Update,
            (
                read_write,
                write_write,
                read_read,
                different,
                optional,
                non_send,
                non_send_read_read,
                send_and_non_send,
                system_param,
                exclusive,
                exclusive_with_local,
                external_resource,
                messages,
            ),
        )
        .run();
}

fn read_write(
    _a: Res<R>,
    //~| HELP: remove `_a`, as `ResMut<R>` can also read the resource
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_a`
    _b: ResMut<R>,
) {
}

fn write_write(
    _a: ResMut<R>,
    //~| HELP: remove one of the `ResMut<R>` parameters
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_a`
    _b: ResMut<R>,
) {
}

fn read_read(_a: Res<R>, _b: Res<R>) {}

fn different(_a: Res<R>, _b: ResMut<S>) {}

fn optional(
    _a: Option<Res<R>>,
    //~| HELP: remove `_a`, as `ResMut<R>` can also read the resource
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_a`
    _b: ResMut<R>,
) {
}

fn non_send(
    _a: NonSendMut<N>,
    //~| HELP: remove `_b`, as `NonSendMut<N>` can also read the resource
    //~v ERROR: `_b` accesses resource `N` in a way that conflicts with `_a`
    _b: NonSend<N>,
) {
}

fn non_send_read_read(_a: NonSend<N>, _b: NonSend<N>) {}

// This may conflict in Bevy, but `NonSend` is deliberately not checked against `Res` and `ResMut`.
fn send_and_non_send(_a: NonSend<R>, _b: ResMut<R>) {}

fn system_param(
    _params: Params,
    //~| HELP: remove `_b`, as `ResMut<R>` can also read the resource
    //~v ERROR: `_b` accesses resource `R` in a way that conflicts with `_params.r`
    _b: Res<R>,
) {
}

fn exclusive(_world: &mut World) {}

fn exclusive_with_local(_world: &mut World, _local: Local<u32>) {}

fn external_resource(
    _a: Res<Time>,
    //~| HELP: remove `_a`, as `ResMut<Time>` can also read the resource
    //~v ERROR: `_b` accesses resource `Time` in a way that conflicts with `_a`
    _b: ResMut<Time>,
) {
}

// Bevy's own system parameters are reported by their outer name, as their fields are private.
fn messages(
    _reader: MessageReader<M>,
    //~| HELP: use a `ParamSet` to access these parameters one at a time
    //~v ERROR: `_writer` accesses resource `Messages<M>` in a way that conflicts with `_reader`
    _writer: MessageWriter<M>,
) {
}
