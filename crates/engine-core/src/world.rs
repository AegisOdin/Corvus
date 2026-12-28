use std::collections::BTreeMap;

use engine_protocol::{
    ComponentValue, Components, EntityId, FieldPath, Hit, Query, Ray, Row, Spawn, Vec3,
};

use crate::{
    error::EngineError,
    ports::{RejectedValue, WorldBackend},
};

pub(crate) const MODEL: &str = "Model";

/// All ids stay below it, so the next id can reach it but not pass it. Scripts see ids as doubles,
/// which cannot tell larger integers apart.
pub(crate) const ID_LIMIT: EntityId = EntityId(1 << 53);

/// Checked access to the entities. Commands and scripts both go through it, so they obey the same
/// rules and get the same errors.
pub struct World<'a> {
    backend: &'a mut dyn WorldBackend,
    schema: &'a Components,
}

impl<'a> World<'a> {
    pub(crate) fn new(backend: &'a mut dyn WorldBackend, schema: &'a Components) -> Self {
        Self { backend, schema }
    }

    /// Returns matches ordered by id.
    pub fn query(&self, query: &Query) -> Result<Vec<Row>, EngineError> {
        for path in &query.select {
            known_field(self.schema, path)?;
        }
        for name in query.with.iter().chain(&query.without) {
            known_component(self.schema, name)?;
        }
        if let Some(near) = query.near
            && !(near.at.is_finite() && near.radius.is_finite() && near.radius >= 0.0)
        {
            return Err(EngineError::InvalidNear);
        }
        if let Some(aabb) = query.in_aabb {
            let (min, max) = (aabb.min, aabb.max);
            let ordered = min.x <= max.x && min.y <= max.y && min.z <= max.z;
            if !(min.is_finite() && max.is_finite() && ordered) {
                return Err(EngineError::InvalidAabb);
            }
        }
        let mut rows = self.backend.query(query);
        rows.sort_unstable_by_key(|row| row.id);
        Ok(rows)
    }

    pub fn raycast(&self, ray: &Ray) -> Result<Option<Hit>, EngineError> {
        let Vec3 { x, y, z } = ray.dir;
        // `is_normal` also rejects lengths that would overflow or vanish when normalized.
        let valid = ray.from.is_finite()
            && (x * x + y * y + z * z).is_normal()
            && ray.max.is_none_or(|max| max.is_finite() && max >= 0.0);
        if !valid {
            return Err(EngineError::InvalidRay);
        }
        Ok(self.backend.raycast(ray))
    }

    pub fn read(&self, id: EntityId) -> Result<Components, EngineError> {
        self.backend.read(id).ok_or(EngineError::UnknownEntity(id))
    }

    /// Returns nothing if the entity or its component does not exist.
    pub fn get(
        &self,
        id: EntityId,
        path: &FieldPath,
    ) -> Result<Option<ComponentValue>, EngineError> {
        known_field(self.schema, path)?;
        Ok(self.backend.read_field(id, path))
    }

    /// False if the entity does not exist.
    pub fn has(&self, id: EntityId, component: &str) -> Result<bool, EngineError> {
        known_component(self.schema, component)?;
        Ok(self.backend.has(id, component))
    }

    pub fn spawn(&mut self, spawn: &Spawn) -> Result<EntityId, EngineError> {
        if self.backend.next_id() >= ID_LIMIT {
            return Err(EngineError::OutOfIds);
        }
        let mut components = Components::new();
        apply(self.schema, &mut components, &spawn.add, &spawn.fields)?;
        if let Some(path) = model(&components) {
            self.check_model(path)?;
        }
        Ok(self.backend.spawn(&components)?)
    }

    pub fn set(
        &mut self,
        id: EntityId,
        add: &[String],
        remove: &[String],
        fields: &BTreeMap<FieldPath, ComponentValue>,
    ) -> Result<(), EngineError> {
        // Nearly every edit of a script is like this. It need not read the whole entity. A model takes
        // the long way, where its file is checked.
        if add.is_empty()
            && remove.is_empty()
            && fields.len() == 1
            && let Some((path, value)) = fields.first_key_value()
            && path.component != MODEL
            && self.backend.has(id, &path.component)
        {
            let value = checked(path, known_field(self.schema, path)?, value)?;
            return Ok(self.backend.write_field(id, path, &value)?);
        }
        let mut components = self.read(id)?;
        let had_model = components.contains_key(MODEL);
        apply(self.schema, &mut components, add, fields)?;
        for name in remove {
            known_component(self.schema, name)?;
            components.remove(name);
        }
        if (!had_model || fields.keys().any(|path| path.component == MODEL))
            && let Some(path) = model(&components)
        {
            self.check_model(path)?;
        }
        Ok(self.backend.write(id, &components)?)
    }

    /// Reads the disk, so nobody but whoever assigns a model should have to wait for it.
    pub(crate) fn check_model(&self, path: &str) -> Result<(), EngineError> {
        if path.is_empty() {
            return Err(EngineError::Rejected(RejectedValue {
                path: FieldPath {
                    component: MODEL.to_owned(),
                    field: "path".to_owned(),
                },
                reason: "must name a .glb or .gltf file".to_owned(),
            }));
        }
        Ok(self.backend.check_model(path)?)
    }

    /// Nobody hears a headless run, so a missing sound has to be an error.
    pub fn check_sound(&self, path: &str) -> Result<(), EngineError> {
        Ok(self.backend.check_sound(path)?)
    }

    pub fn despawn(&mut self, id: EntityId) -> Result<(), EngineError> {
        self.read(id)?;
        self.backend.despawn(id);
        Ok(())
    }
}

/// The path of the file that the entity shows.
pub(crate) fn model(components: &Components) -> Option<&str> {
    match components.get(MODEL)?.get("path")? {
        ComponentValue::Text(path) => Some(path),
        _ => None,
    }
}

/// Applies a `spawn` or `set` to `components`. Components that `fields` mentions are added if
/// missing, and fields that nobody set take the schema's defaults.
pub(crate) fn apply(
    schema: &Components,
    components: &mut Components,
    add: &[String],
    fields: &BTreeMap<FieldPath, ComponentValue>,
) -> Result<(), EngineError> {
    for name in add {
        let defaults = known_component(schema, name)?;
        components
            .entry(name.clone())
            .or_insert_with(|| defaults.clone());
    }
    for (path, value) in fields {
        let defaults = known_component(schema, &path.component)?;
        let value = checked(path, known_field(schema, path)?, value)?;
        components
            .entry(path.component.clone())
            .or_insert_with(|| defaults.clone())
            .insert(path.field.clone(), value);
    }
    Ok(())
}

pub(crate) fn known_component<'a>(
    schema: &'a Components,
    name: &str,
) -> Result<&'a BTreeMap<String, ComponentValue>, EngineError> {
    schema
        .get(name)
        .ok_or_else(|| EngineError::UnknownComponent(name.to_owned()))
}

fn known_field<'a>(
    schema: &'a Components,
    path: &FieldPath,
) -> Result<&'a ComponentValue, EngineError> {
    known_component(schema, &path.component)?
        .get(&path.field)
        .ok_or_else(|| EngineError::UnknownField(path.clone()))
}

/// Whether a game may define such a component.
pub(crate) fn check_definition(
    built_in: &Components,
    component: &str,
    fields: &BTreeMap<String, ComponentValue>,
) -> Result<(), EngineError> {
    for name in fields.keys().map(String::as_str).chain([component]) {
        if !is_name(name) {
            return Err(EngineError::InvalidName(name.to_owned()));
        }
    }
    if built_in.contains_key(component) {
        return Err(EngineError::BuiltIn(component.to_owned()));
    }
    match fields.iter().find(|(_, value)| !is_finite(value)) {
        Some((field, _)) => Err(EngineError::NotFinite(FieldPath {
            component: component.to_owned(),
            field: field.clone(),
        })),
        None => Ok(()),
    }
}

fn is_name(name: &str) -> bool {
    name.starts_with(|it: char| it.is_ascii_alphabetic())
        && name
            .chars()
            .all(|it| it.is_ascii_alphanumeric() || it == '_')
}

/// Returns `value` with the type of `default`. Integers widen to floats because JSON writers drop
/// the `.0`.
fn checked(
    path: &FieldPath,
    default: &ComponentValue,
    value: &ComponentValue,
) -> Result<ComponentValue, EngineError> {
    let value = match (default, value) {
        (ComponentValue::Float(_), ComponentValue::Int(int)) => ComponentValue::Float(*int as f32),
        _ => value.clone(),
    };
    if value.kind() != default.kind() {
        return Err(EngineError::TypeMismatch {
            path: path.clone(),
            expected: default.kind(),
            actual: value.kind(),
        });
    }
    if is_finite(&value) {
        Ok(value)
    } else {
        Err(EngineError::NotFinite(path.clone()))
    }
}

pub(crate) fn is_finite(value: &ComponentValue) -> bool {
    match value {
        ComponentValue::Float(float) => float.is_finite(),
        ComponentValue::Vec3(vec3) => vec3.is_finite(),
        _ => true,
    }
}
