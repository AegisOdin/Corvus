//! Translation between protocol components and the Bevy components that implement them.

use avian3d::prelude::{
    AngularVelocity, CoefficientCombine, Collider, CollisionEventsEnabled, Friction,
    LinearVelocity, LockedAxes, Position, RigidBody, Rotation, Sensor,
};
use bevy::prelude::{Component, Entity, EntityRef, EulerRot, Quat, Transform, Vec3, World};
use engine_core::RejectedValue;
use engine_protocol::{ComponentValue, Components, EntityId, FieldPath, Vec3 as NeutralVec3};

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
#[derive(Component, Clone, Copy)]
struct Shape {
    kind: ShapeKind,
    size: Vec3,
}

#[derive(Clone, Copy, PartialEq)]
enum ShapeKind {
    Capsule,
    Cuboid,
    Sphere,
}

/// Marks the static body given to a collider without `RigidBody`. avian3d reports contacts with
/// such a collider but lets everything pass through it, which nobody who places a wall expects.
#[derive(Component)]
struct ImpliedBody;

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
        _ => false,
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
        _ => return None,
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

/// Checks what an agent wrote. States captured from a simulation skip this: a body that keeps falling
/// leaves the bounds legitimately, and a rollback must still accept it.
pub(crate) fn check_bounds(components: &Components) -> Result<(), RejectedValue> {
    for (component, values) in components {
        for (field, value) in values {
            let magnitude = match value {
                ComponentValue::Float(value) => value.abs(),
                ComponentValue::Vec3(value) => vector(*value).abs().max_element(),
                _ => 0.0,
            };
            if magnitude > LARGEST {
                let reason = format!("must be between -{LARGEST} and {LARGEST}");
                return Err(Fields { component, values }.reject(field, reason));
            }
        }
    }
    let source = Source(components);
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

/// Creates an entity, or nothing at all if any value is rejected. Adds the components that others
/// require: a body and a collider need a place, and a controller needs a body.
pub(crate) fn spawn(
    world: &mut World,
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
    if shape.is_some() || body.is_some() {
        place.get_or_insert_with(|| at_rest(Transform::IDENTITY, Vec3::ZERO));
    }

    let mut entity = world.spawn(Id(id));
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
    let [x, y, z] = degrees.map(f32::to_radians).to_array();
    let transform = Transform {
        translation: it.vec3("pos")?,
        rotation: Quat::from_euler(EulerRot::YXZ, y, x, z),
        scale,
    };
    Ok(at_rest(transform, degrees))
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
