use std::collections::BTreeMap;

use engine_protocol::{ComponentValue, Components, FieldPath};

use crate::error::EngineError;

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

pub(crate) fn known_field<'a>(
    schema: &'a Components,
    path: &FieldPath,
) -> Result<&'a ComponentValue, EngineError> {
    known_component(schema, &path.component)?
        .get(&path.field)
        .ok_or_else(|| EngineError::UnknownField(path.clone()))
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
    let finite = match value {
        ComponentValue::Float(float) => float.is_finite(),
        ComponentValue::Vec3(vec3) => vec3.is_finite(),
        _ => true,
    };
    if finite {
        Ok(value)
    } else {
        Err(EngineError::NotFinite(path.clone()))
    }
}
