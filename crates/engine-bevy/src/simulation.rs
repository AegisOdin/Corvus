use std::collections::BTreeSet;

use avian3d::{
    collision::collider::contact_query,
    dynamics::{joints::JointPlugin, rigid_body::forces::ForcePlugin},
    interpolation::PhysicsInterpolationPlugin,
    physics_transform::PhysicsTransformConfig,
    prelude::{
        AngularVelocity, Collider, ColliderTransformPlugin, CollisionStart, LinearVelocity,
        PhysicsPlugins, PhysicsSystems, RigidBody, Sensor, SpatialQueryPlugin, SpeculativeCcd,
    },
};
use bevy::{
    ecs::message::message_update_system,
    prelude::{
        App, Changed, Commands, Entity, Fixed, FixedPostUpdate, Has, IntoScheduleConfigs, Messages,
        MinimalPlugins, PluginGroup, Query, Res, ResMut, Resource, Time, Transform, Vec3, Without,
        World,
    },
};
use engine_core::Breakdown;
use engine_protocol::{EntityId, Event};

use crate::components::{Controller, Id, Shape};

const STEPS_PER_SECOND: f64 = 60.0;

/// How far below a controller the ground may be for it to jump. Less than one step of a jump, so
/// that holding `Jump` does not accelerate it twice.
const GROUND_REACH: f32 = 0.05;

/// Steepest ground to jump from, as the vertical part of its normal: about 45 degrees.
const GROUND_SLOPE: f32 = 0.7;

#[derive(Resource, Default)]
struct Held(BTreeSet<String>);

/// The first body whose numbers overflowed.
#[derive(Resource, Default)]
struct Broken(Option<EntityId>);

pub(crate) fn app() -> App {
    // There are no joints and no forces but gravity, nothing is drawn between two steps, and `raycast`
    // walks the colliders itself.
    let physics = PhysicsPlugins::default()
        .build()
        .disable::<ColliderTransformPlugin>()
        .disable::<ForcePlugin>()
        .disable::<JointPlugin>()
        .disable::<PhysicsInterpolationPlugin>()
        .disable::<SpatialQueryPlugin>();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, physics))
        // Colliders have no parents. Spawns and edits already write Position and Rotation.
        .insert_resource(PhysicsTransformConfig {
            propagate_before_physics: false,
            transform_to_position: false,
            ..Default::default()
        })
        .insert_resource(Time::<Fixed>::from_hz(STEPS_PER_SECOND))
        .init_resource::<Held>()
        .init_resource::<Broken>()
        .add_systems(
            FixedPostUpdate,
            (
                (message_update_system, drive_controllers, predict_contacts)
                    .chain()
                    .before(PhysicsSystems::First),
                detect_breakdown.after(PhysicsSystems::Last),
            ),
        );
    app.finish();
    app.cleanup();
    app
}

/// Run the frame in Avian's schedule to avoid dispatching the rest of `FixedMain`.
pub(crate) fn step(app: &mut App, held: &BTreeSet<&str>) -> Result<Vec<Event>, Breakdown> {
    let world = app.world_mut();
    world.resource_mut::<Held>().0 = held.iter().map(|&it| it.to_owned()).collect();
    let mut fixed = world.resource_mut::<Time<Fixed>>();
    let timestep = fixed.timestep();
    fixed.advance_by(timestep);
    let time = fixed.as_generic();
    *world.resource_mut::<Time>() = time;
    world.run_schedule(FixedPostUpdate);
    world.clear_trackers();
    if let Some(id) = app.world().resource::<Broken>().0 {
        return Err(Breakdown(id));
    }
    let started: Vec<_> = app
        .world_mut()
        .resource_mut::<Messages<CollisionStart>>()
        .drain()
        .collect();
    let world = app.world();
    let events = started
        .iter()
        .filter_map(|it| contact_event(world, it.collider1, it.collider2));
    Ok(events.collect())
}

/// Avian sweeps only dynamic bodies. Use its default speed cutoff (half the smallest
/// half-extent per step) for moving walls, so ordinary contacts keep their timing.
fn predict_contacts(
    mut commands: Commands,
    bodies: Query<
        (Entity, &RigidBody, &LinearVelocity, Has<SpeculativeCcd>),
        Changed<LinearVelocity>,
    >,
    solids: Query<(&Shape, &Transform), Without<Sensor>>,
) {
    for (entity, body, velocity, enabled) in &bodies {
        if !body.is_kinematic() {
            continue;
        }
        let Ok((shape, transform)) = solids.get(entity) else {
            continue;
        };
        let extent = (shape.size * transform.scale).min_element();
        let fast = velocity.length() > extent * 0.25 * STEPS_PER_SECOND as f32;
        if fast && !enabled {
            commands.entity(entity).insert(SpeculativeCcd::MAX);
        } else if !fast && enabled {
            commands.entity(entity).remove::<SpeculativeCcd>();
        }
    }
}

/// No limit on single values can prevent every overflow, because it takes several bodies to cause
/// one. avian3d would carry on with NaN and spread it.
fn detect_breakdown(
    bodies: Query<(&Id, &Transform, &LinearVelocity, &AngularVelocity)>,
    mut broken: ResMut<Broken>,
) {
    let not_finite = bodies.iter().filter(|(_, transform, linear, angular)| {
        !(transform.is_finite() && linear.is_finite() && angular.is_finite())
    });
    broken.0 = not_finite.map(|(id, ..)| id.0).min();
}

fn contact_event(world: &World, a: Entity, b: Entity) -> Option<Event> {
    // avian3d also reports a sensor that merely sits on the ground. Nothing entered it.
    let moves = |entity| {
        world
            .get::<RigidBody>(entity)
            .is_some_and(|body| !body.is_static())
    };
    if !moves(a) && !moves(b) {
        return None;
    }
    let describe = |entity| -> Option<(EntityId, bool)> {
        let id = world.get::<Id>(entity)?.0;
        Some((id, world.get::<Sensor>(entity).is_some()))
    };
    let (a, a_is_sensor) = describe(a)?;
    let (b, b_is_sensor) = describe(b)?;
    Some(match (a_is_sensor, b_is_sensor) {
        (false, false) => Event::Collision(a.min(b), a.max(b)),
        (true, false) => Event::Trigger(a, b),
        (false, true) => Event::Trigger(b, a),
        (true, true) => Event::Trigger(a.min(b), a.max(b)),
    })
}

fn drive_controllers(
    held: Res<Held>,
    mut controllers: Query<(
        Entity,
        &Controller,
        &Transform,
        &Collider,
        &mut LinearVelocity,
    )>,
    solids: Query<(Entity, &Transform, &Collider), Without<Sensor>>,
) {
    let axis = |negative, positive| {
        f32::from(held.0.contains(positive)) - f32::from(held.0.contains(negative))
    };
    let direction = Vec3::new(
        axis("MoveLeft", "MoveRight"),
        0.0,
        axis("MoveForward", "MoveBack"),
    )
    .normalize_or_zero();
    for (entity, controller, transform, collider, mut velocity) in &mut controllers {
        velocity.x = direction.x * controller.speed;
        velocity.z = direction.z * controller.speed;
        if held.0.contains("Jump")
            && solids.iter().any(|(other, at, solid)| {
                other != entity && rests_on(collider, transform, solid, at)
            })
        {
            velocity.y = controller.jump;
        }
    }
}

/// Measures the distance directly instead of reading avian's contacts, which do not exist yet on
/// the first frame of a run.
fn rests_on(collider: &Collider, at: &Transform, ground: &Collider, ground_at: &Transform) -> bool {
    let contact = contact_query::contact(
        collider,
        at.translation,
        at.rotation,
        ground,
        ground_at.translation,
        ground_at.rotation,
        GROUND_REACH,
    );
    matches!(contact, Ok(Some(contact)) if contact.global_normal2(ground_at.rotation).y > GROUND_SLOPE)
}

#[cfg(test)]
mod tests {
    use avian3d::prelude::{CollisionEnd, CollisionEventsEnabled, Position};

    use super::*;

    #[test]
    fn a_long_run_keeps_no_old_messages_or_removals() {
        let mut app = app();
        let crate_at = |y, body: RigidBody| {
            let place = Position(Vec3::new(0.0, y, 0.0));
            let shape = Collider::cuboid(1.0, 1.0, 1.0);
            (body, shape, CollisionEventsEnabled, place)
        };
        app.world_mut().spawn(crate_at(0.0, RigidBody::Static));
        for _ in 0..20 {
            let other = app
                .world_mut()
                .spawn(crate_at(0.9, RigidBody::Dynamic))
                .id();
            step(&mut app, &BTreeSet::new()).unwrap();
            app.world_mut().despawn(other);
        }
        // Those of the last despawn, and the message of the one before, which Bevy keeps for a frame.
        assert_eq!(app.world().removed::<Collider>().count(), 1);
        assert_eq!(app.world().resource::<Messages<CollisionEnd>>().len(), 2);
    }
}
