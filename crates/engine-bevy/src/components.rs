//! Translation between protocol components and the Bevy components that implement them.

use avian3d::dynamics::solver::islands::{BodyIslandNode, WakeIslands};
use avian3d::prelude::{
    AngularVelocity, CoefficientCombine, Collider, CollisionEventsEnabled, ContactGraph, Friction,
    LinearVelocity, LockedAxes, Position, RigidBody, Rotation, Sensor, SleepThreshold,
};
use bevy::ecs::component::Mutable;
use bevy::prelude::{
    Command, Component, Entity, EntityRef, EntityWorldMut, EulerRot, Quat, Transform, Vec3, World,
};
use engine_core::RejectedValue;
use engine_protocol::{ComponentValue, Components, EntityId, FieldPath, Vec3 as NeutralVec3};

const MODEL: &str = "Model";

const BODIES: [(&str, RigidBody); 3] = [
    ("dynamic", RigidBody::Dynamic),
    ("kinematic", RigidBody::Kinematic),
    ("static", RigidBody::Static),
];

const SHAPES: [(&str, ShapeKind); 3] = [
    ("capsule", ShapeKind::Capsule),
    ("cuboid", ShapeKind::Cuboid),
    ("sphere", ShapeKind::Sphere),
];

/// Bounds for numbers that an agent writes. Far beyond them physics overflows to NaN, and avian3d
/// answers a NaN with a panic that would end the agent's session.
const LARGEST: f32 = 100_000.0;
const SMALLEST_EXTENT: f32 = 0.001;

/// What the simulation changes by itself. A body that keeps falling leaves the bounds legitimately.
const SIMULATED: [(&str, &str); 4] = [
    ("RigidBody", "spin"),
    ("RigidBody", "vel"),
    ("Transform", "pos"),
    ("Transform", "rot"),
];

/// Lets collision events, which carry Bevy entities, be reported with protocol ids.
#[derive(Component)]
pub(crate) struct Id(pub EntityId);

/// Turns `MoveLeft`, `MoveRight`, `MoveForward`, `MoveBack` and `Jump` into velocity.
#[derive(Component, Clone, Copy)]
pub(crate) struct Controller {
    pub speed: f32,
    pub jump: f32,
}

/// The size an agent asked for. A `Collider` cannot be converted back to it.
#[derive(Component, Clone, Copy, PartialEq)]
pub(crate) struct Shape {
    pub kind: ShapeKind,
    pub size: Vec3,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ShapeKind {
    Capsule,
    Cuboid,
    Sphere,
}

/// Marks the static body given to a collider without `RigidBody`. avian3d reports contacts with
/// such a collider but lets everything pass through it, which nobody who places a wall expects.
#[derive(Component)]
struct ImpliedBody;

/// Components that the simulation only stores: those defined by the game, and `Model`. Changing them
/// must not touch the body.
#[derive(Component)]
pub(crate) struct Stored(pub Components);

/// Remembers the angles behind a rotation. Converting them to a quaternion and back loses bits,
/// and a rollback has to restore the exact values.
#[derive(Component, Clone, Copy)]
struct Euler {
    degrees: Vec3,
    rotation: Quat,
}

pub(crate) fn schema() -> Components {
    let vec3 = |x, y, z| ComponentValue::Vec3(NeutralVec3 { x, y, z });
    let text = |value: &str| ComponentValue::Text(value.to_owned());
    let component = |name: &str, fields: &[(&str, ComponentValue)]| {
        let fields = fields.iter().cloned();
        let fields = fields.map(|(field, default)| (field.to_owned(), default));
        (name.to_owned(), fields.collect())
    };
    Components::from([
        component(
            "Collider",
            &[
                ("sensor", ComponentValue::Bool(false)),
                ("shape", text("cuboid")),
                ("size", vec3(1.0, 1.0, 1.0)),
            ],
        ),
        component(
            "Controller",
            &[
                ("jump", ComponentValue::Float(6.0)),
                ("speed", ComponentValue::Float(5.0)),
            ],
        ),
        component(MODEL, &[("path", text(""))]),
        component(
            "RigidBody",
            &[
                ("kind", text("dynamic")),
                ("spin", vec3(0.0, 0.0, 0.0)),
                ("vel", vec3(0.0, 0.0, 0.0)),
            ],
        ),
        component(
            "Transform",
            &[
                ("pos", vec3(0.0, 0.0, 0.0)),
                ("rot", vec3(0.0, 0.0, 0.0)),
                ("scale", vec3(1.0, 1.0, 1.0)),
            ],
        ),
    ])
}

pub(crate) fn has(entity: EntityRef, component: &str) -> bool {
    match component {
        "Collider" => entity.contains::<Shape>(),
        "Controller" => entity.contains::<Controller>(),
        "RigidBody" => entity.contains::<RigidBody>() && !entity.contains::<ImpliedBody>(),
        "Transform" => entity.contains::<Transform>(),
        _ => entity
            .get::<Stored>()
            .is_some_and(|it| it.0.contains_key(component)),
    }
}

pub(crate) fn field(entity: EntityRef, component: &str, field: &str) -> Option<ComponentValue> {
    if !has(entity, component) {
        return None;
    }
    let vec3 = |value| ComponentValue::Vec3(neutral(value));
    let text = |value: &str| ComponentValue::Text(value.to_owned());
    Some(match (component, field) {
        ("Collider", "sensor") => ComponentValue::Bool(entity.contains::<Sensor>()),
        ("Collider", "shape") => text(name_of(&SHAPES, entity.get::<Shape>()?.kind)?),
        ("Collider", "size") => vec3(entity.get::<Shape>()?.size),
        ("Controller", "jump") => ComponentValue::Float(entity.get::<Controller>()?.jump),
        ("Controller", "speed") => ComponentValue::Float(entity.get::<Controller>()?.speed),
        ("RigidBody", "kind") => text(name_of(&BODIES, *entity.get::<RigidBody>()?)?),
        ("RigidBody", "spin") => vec3(entity.get::<AngularVelocity>()?.0),
        ("RigidBody", "vel") => vec3(entity.get::<LinearVelocity>()?.0),
        ("Transform", "pos") => vec3(entity.get::<Transform>()?.translation),
        ("Transform", "rot") => vec3(degrees(entity)?),
        ("Transform", "scale") => vec3(entity.get::<Transform>()?.scale),
        _ => entity
            .get::<Stored>()?
            .0
            .get(component)?
            .get(field)?
            .clone(),
    })
}

fn degrees(entity: EntityRef) -> Option<Vec3> {
    let rotation = entity.get::<Transform>()?.rotation;
    match entity.get::<Euler>() {
        Some(euler) if euler.rotation == rotation => Some(euler.degrees),
        _ => {
            let (y, x, z) = rotation.to_euler(EulerRot::YXZ);
            Some(Vec3::new(x, y, z).map(f32::to_degrees))
        }
    }
}

/// Checks the values of `after` that somebody wrote, which are those that differ from `before`. The
/// rest may come from the simulation. When nobody knows what came before, everything that the
/// simulation can change passes.
pub(crate) fn check_bounds(
    schema: &Components,
    before: Option<&Components>,
    after: &Components,
) -> Result<(), RejectedValue> {
    for (component, values) in after.iter().filter(|(name, _)| schema.contains_key(*name)) {
        for (field, value) in values {
            let is_old = match before {
                Some(before) => before.get(component).and_then(|it| it.get(field)) == Some(value),
                None => SIMULATED.contains(&(component, field)),
            };
            if !is_old {
                check_magnitude(component, field, value)?;
            }
        }
    }
    let source = Source(after);
    let in_bounds =
        |extent: Vec3| extent.min_element() >= SMALLEST_EXTENT && extent.max_element() <= LARGEST;
    let bounds = format!("between {SMALLEST_EXTENT} and {LARGEST} on every axis");
    let scale = source.read("Transform", |it| {
        let scale = it.vec3("scale")?;
        if in_bounds(scale) {
            Ok(scale)
        } else {
            Err(it.reject("scale", format!("must be {bounds}")))
        }
    })?;
    source.read("Collider", |it| {
        if in_bounds(it.vec3("size")? * scale.unwrap_or(Vec3::ONE)) {
            Ok(())
        } else {
            Err(it.reject("size", format!("times the scale must be {bounds}")))
        }
    })?;
    Ok(())
}

fn check_magnitude(
    component: &str,
    field: &str,
    value: &ComponentValue,
) -> Result<(), RejectedValue> {
    let magnitude = match value {
        ComponentValue::Float(value) => value.abs(),
        ComponentValue::Vec3(value) => vector(*value).abs().max_element(),
        _ => 0.0,
    };
    if magnitude > LARGEST {
        return Err(RejectedValue {
            path: FieldPath {
                component: component.to_owned(),
                field: field.to_owned(),
            },
            reason: format!("must be between -{LARGEST} and {LARGEST}"),
        });
    }
    Ok(())
}

/// Writes the changes into a live entity, or returns false if only a rebuilt one can hold them. A
/// rebuilt entity reports the contacts it already had as new ones, so it is the last resort.
pub(crate) fn update(
    entity: &mut EntityWorldMut,
    schema: &Components,
    before: &Components,
    after: &Components,
) -> bool {
    // Only `spawn` brings along what a model requires.
    if after.contains_key(MODEL) && !after.contains_key("Transform") {
        return false;
    }
    let mut changes = Vec::new();
    for component in schema.keys().filter(|it| *it != MODEL) {
        let (old, new) = match (before.get(component), after.get(component)) {
            (None, None) => continue,
            (Some(old), Some(new)) => (old, new),
            _ => return false,
        };
        for (field, value) in new.iter().filter(|(field, it)| old.get(*field) != Some(it)) {
            let Some(change) = Live::new(component, field, value) else {
                return false;
            };
            changes.push(change);
        }
    }
    for change in changes {
        change.apply(entity);
    }
    entity.insert(stored(schema, after));
    true
}

/// Does the work of [`check_bounds`] and [`update`] for a single value, or returns false if only a
/// rebuilt entity can hold it. That includes scale and size, so their bounds need no check here.
pub(crate) fn update_field(
    entity: &mut EntityWorldMut,
    FieldPath { component, field }: &FieldPath,
    value: &ComponentValue,
) -> Result<bool, RejectedValue> {
    if let Some(mut own) = entity.get_mut::<Stored>()
        && let Some(old) = own.0.get_mut(component).and_then(|it| it.get_mut(field))
    {
        old.clone_from(value);
        return Ok(true);
    }
    if self::field(entity.as_readonly(), component, field).as_ref() == Some(value) {
        return Ok(true);
    }
    check_magnitude(component, field, value)?;
    let Some(change) = Live::new(component, field, value) else {
        return Ok(false);
    };
    change.apply(entity);
    Ok(true)
}

/// avian3d wakes a sleeping body that is moved, but not the ones that were resting on it.
fn wake_neighbours(entity: &mut EntityWorldMut) {
    let id = entity.id();
    entity.world_scope(|world| {
        let contacts = world.resource::<ContactGraph>();
        let islands = contacts
            .entities_colliding_with(id)
            .filter_map(|it| Some(world.get::<BodyIslandNode>(it)?.island_id()))
            .collect();
        WakeIslands(islands).apply(world);
    });
}

/// A change that avian3d picks up by itself on the next step.
enum Live {
    Jump(f32),
    Speed(f32),
    Spin(Vec3),
    Vel(Vec3),
    Pos(Vec3),
    Rot(Vec3),
}

impl Live {
    fn new(component: &str, field: &str, value: &ComponentValue) -> Option<Self> {
        Some(match (component, field, value) {
            ("Controller", "jump", ComponentValue::Float(it)) => Self::Jump(*it),
            ("Controller", "speed", ComponentValue::Float(it)) => Self::Speed(*it),
            ("RigidBody", "spin", ComponentValue::Vec3(it)) => Self::Spin(vector(*it)),
            ("RigidBody", "vel", ComponentValue::Vec3(it)) => Self::Vel(vector(*it)),
            ("Transform", "pos", ComponentValue::Vec3(it)) => Self::Pos(vector(*it)),
            ("Transform", "rot", ComponentValue::Vec3(it)) => Self::Rot(vector(*it)),
            _ => return None,
        })
    }

    fn apply(self, entity: &mut EntityWorldMut) {
        match self {
            Self::Jump(jump) => modify(entity, |it: &mut Controller| it.jump = jump),
            Self::Speed(speed) => modify(entity, |it: &mut Controller| it.speed = speed),
            Self::Spin(spin) => modify(entity, |it: &mut AngularVelocity| it.0 = spin),
            Self::Vel(vel) => modify(entity, |it: &mut LinearVelocity| it.0 = vel),
            Self::Pos(pos) => {
                modify(entity, |it: &mut Transform| it.translation = pos);
                modify(entity, |it: &mut Position| it.0 = pos);
                wake_neighbours(entity);
            }
            Self::Rot(degrees) => {
                let rotation = quaternion(degrees);
                modify(entity, |it: &mut Transform| it.rotation = rotation);
                modify(entity, |it: &mut Rotation| it.0 = rotation);
                entity.insert(Euler { degrees, rotation });
                wake_neighbours(entity);
            }
        }
    }
}

fn modify<T: Component<Mutability = Mutable>>(
    entity: &mut EntityWorldMut,
    change: impl FnOnce(&mut T),
) {
    if let Some(mut component) = entity.get_mut::<T>() {
        change(&mut component);
    }
}

fn is_stored(schema: &Components, component: &str) -> bool {
    component == MODEL || !schema.contains_key(component)
}

fn stored(schema: &Components, components: &Components) -> Stored {
    let stored = components
        .iter()
        .filter(|(name, _)| is_stored(schema, name));
    Stored(
        stored
            .map(|(name, it)| (name.clone(), it.clone()))
            .collect(),
    )
}

/// Creates an entity, or nothing at all if any value is rejected. Adds the components that others
/// require: a body, a collider and a model need a place, and a controller needs a body.
pub(crate) fn spawn(
    world: &mut World,
    schema: &Components,
    id: EntityId,
    components: &Components,
) -> Result<Entity, RejectedValue> {
    let source = Source(components);
    let shape = source.read("Collider", shape)?;
    let controller = source.read("Controller", |it| {
        Ok(Controller {
            speed: it.float("speed")?,
            jump: it.float("jump")?,
        })
    })?;
    let mut body = source.read("RigidBody", |it| {
        let kind = it.one_of("kind", &BODIES)?;
        let spin = AngularVelocity(it.vec3("spin")?);
        Ok((kind, LinearVelocity(it.vec3("vel")?), spin))
    })?;
    if controller.is_some() {
        body.get_or_insert_default();
    }
    let mut place = source.read("Transform", transform)?;
    if shape.is_some() || body.is_some() || components.contains_key(MODEL) {
        place.get_or_insert_with(|| at_rest(Transform::IDENTITY, Vec3::ZERO));
    }

    let mut entity = world.spawn((Id(id), stored(schema, components)));
    if let Some((transform, euler)) = place {
        entity.insert((transform, euler));
        if shape.is_some() || body.is_some() {
            // Left to itself, avian3d derives these from a matrix and writes the rounded rotation
            // back to `Transform`, which breaks exact rollbacks.
            entity.insert((
                Position(transform.translation),
                Rotation(transform.rotation),
            ));
        }
    }
    if let Some((shape, sensor)) = shape {
        entity.insert((shape, collider(shape), CollisionEventsEnabled));
        if sensor {
            entity.insert(Sensor);
        }
    }
    if let Some(body) = body {
        entity.insert(body);
        if body.0.is_kinematic() {
            // Only rest may put a driven body to sleep. Avian compares squared speeds with strict <.
            entity.insert(SleepThreshold {
                linear: f32::MIN_POSITIVE.sqrt(),
                angular: f32::MIN_POSITIVE.sqrt(),
            });
        }
    } else if shape.is_some() {
        entity.insert((RigidBody::Static, ImpliedBody));
    }
    if let Some(controller) = controller {
        // The controller sets the velocity itself. Friction would only make it stick to walls.
        let slippery = Friction::ZERO.with_combine_rule(CoefficientCombine::Min);
        entity.insert((controller, LockedAxes::ROTATION_LOCKED, slippery));
    }
    Ok(entity.id())
}

fn transform(it: Fields) -> Result<(Transform, Euler), RejectedValue> {
    let scale = it.vec3("scale")?;
    let degrees = it.vec3("rot")?;
    let transform = Transform {
        translation: it.vec3("pos")?,
        rotation: quaternion(degrees),
        scale,
    };
    Ok(at_rest(transform, degrees))
}

fn quaternion(degrees: Vec3) -> Quat {
    let [x, y, z] = degrees.map(f32::to_radians).to_array();
    Quat::from_euler(EulerRot::YXZ, y, x, z)
}

fn at_rest(transform: Transform, degrees: Vec3) -> (Transform, Euler) {
    let rotation = transform.rotation;
    (transform, Euler { degrees, rotation })
}

fn shape(it: Fields) -> Result<(Shape, bool), RejectedValue> {
    let kind = it.one_of("shape", &SHAPES)?;
    let size = it.vec3("size")?;
    let problem = if kind == ShapeKind::Sphere && (size.x != size.y || size.x != size.z) {
        Some("must be equal on every axis for a sphere")
    } else if kind == ShapeKind::Capsule && (size.x != size.z || size.y < size.x) {
        Some("needs x equal to z and y no less than x for a capsule")
    } else {
        None
    };
    match problem {
        Some(reason) => Err(it.reject("size", reason)),
        None => Ok((Shape { kind, size }, it.bool("sensor")?)),
    }
}

/// What a picture shows of an entity.
pub(crate) enum Look<'a> {
    /// The path of a file.
    Model(&'a str),
    Graybox(Graybox),
}

/// A collider without a model.
#[derive(PartialEq)]
pub(crate) struct Graybox {
    pub shape: Shape,
    pub sensor: bool,
    pub moves: bool,
}

/// Nothing for an entity with neither a model nor a collider, or one that physics threw out of the
/// numbers.
pub(crate) fn look(components: &Components) -> Option<(Transform, Look<'_>)> {
    let source = Source(components);
    let (place, _) = source.read("Transform", transform).ok()??;
    if !place.is_finite() {
        return None;
    }
    let model = components.get(MODEL).and_then(|it| it.get("path"));
    if let Some(ComponentValue::Text(path)) = model {
        return Some((place, Look::Model(path)));
    }
    let (shape, sensor) = source.read("Collider", shape).ok()??;
    let body = source
        .read("RigidBody", |it| it.one_of("kind", &BODIES))
        .ok()?;
    let moves = body.is_some_and(|it| !it.is_static());
    let graybox = Graybox {
        shape,
        sensor,
        moves,
    };
    Some((place, Look::Graybox(graybox)))
}

fn collider(Shape { kind, size }: Shape) -> Collider {
    match kind {
        ShapeKind::Capsule => Collider::capsule(size.x / 2.0, size.y - size.x),
        ShapeKind::Cuboid => Collider::cuboid(size.x, size.y, size.z),
        ShapeKind::Sphere => Collider::sphere(size.x / 2.0),
    }
}

pub(crate) fn neutral(value: Vec3) -> NeutralVec3 {
    NeutralVec3::from(value.to_array())
}

pub(crate) fn vector(NeutralVec3 { x, y, z }: NeutralVec3) -> Vec3 {
    Vec3::new(x, y, z)
}

fn name_of<T: Copy + PartialEq>(names: &[(&'static str, T)], value: T) -> Option<&'static str> {
    names
        .iter()
        .find(|(_, candidate)| *candidate == value)
        .map(|(name, _)| *name)
}

struct Source<'a>(&'a Components);

impl<'a> Source<'a> {
    fn read<T>(
        &self,
        component: &'a str,
        parse: impl FnOnce(Fields<'a>) -> Result<T, RejectedValue>,
    ) -> Result<Option<T>, RejectedValue> {
        let fields = self.0.get(component);
        fields
            .map(|values| parse(Fields { component, values }))
            .transpose()
    }
}

/// Typed access to one component. The engine has already checked the types, so an error here
/// means that a caller skipped it.
#[derive(Clone, Copy)]
struct Fields<'a> {
    component: &'a str,
    values: &'a std::collections::BTreeMap<String, ComponentValue>,
}

impl Fields<'_> {
    fn reject(&self, field: &str, reason: impl Into<String>) -> RejectedValue {
        RejectedValue {
            path: FieldPath {
                component: self.component.to_owned(),
                field: field.to_owned(),
            },
            reason: reason.into(),
        }
    }

    fn bool(&self, field: &str) -> Result<bool, RejectedValue> {
        match self.values.get(field) {
            Some(ComponentValue::Bool(value)) => Ok(*value),
            _ => Err(self.reject(field, "must be a bool")),
        }
    }

    fn float(&self, field: &str) -> Result<f32, RejectedValue> {
        match self.values.get(field) {
            Some(ComponentValue::Float(value)) => Ok(*value),
            _ => Err(self.reject(field, "must be a float")),
        }
    }

    fn vec3(&self, field: &str) -> Result<Vec3, RejectedValue> {
        match self.values.get(field) {
            Some(ComponentValue::Vec3(value)) => Ok(vector(*value)),
            _ => Err(self.reject(field, "must be a vec3")),
        }
    }

    fn one_of<T: Copy>(&self, field: &str, names: &[(&str, T)]) -> Result<T, RejectedValue> {
        let found = match self.values.get(field) {
            Some(ComponentValue::Text(text)) => names.iter().find(|(name, _)| name == text),
            _ => None,
        };
        found.map(|(_, value)| *value).ok_or_else(|| {
            let options: Vec<_> = names.iter().map(|(name, _)| *name).collect();
            self.reject(field, format!("must be one of {}", options.join(", ")))
        })
    }
}
