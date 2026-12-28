//! Conversions between Luau and protocol values, with messages meant for the script's author.

use std::collections::BTreeMap;

use engine_protocol::{ComponentValue, EntityId, FieldPath, Vec3};
use mlua::{Error, FromLua, IntoLua, Lua, Table, Value, Vector};

/// An argument whose error is still to be raised. mlua would do that before the function runs, and
/// then nothing adds the line of the call.
pub(crate) struct Arg<T>(pub mlua::Result<T>);
pub(crate) struct Id(pub EntityId);
pub(crate) struct Path(pub FieldPath);
pub(crate) struct Point(pub Vec3);
pub(crate) struct Setting(pub ComponentValue);

/// `{ Transform = { pos = vector.create(0, 1, 0) }, Player = {} }`
#[derive(Default)]
pub(crate) struct Fields {
    pub add: Vec<String>,
    pub fields: BTreeMap<FieldPath, ComponentValue>,
}

impl<T: FromLua> FromLua for Arg<T> {
    fn from_lua(value: Value, lua: &Lua) -> mlua::Result<Self> {
        Ok(Self(T::from_lua(value, lua)))
    }
}

impl FromLua for Id {
    fn from_lua(value: Value, _: &Lua) -> mlua::Result<Self> {
        match value {
            Value::Integer(id) if id >= 0 => Ok(Self(EntityId(id as u64))),
            _ => Err(expected("an entity id", &value)),
        }
    }
}

impl FromLua for Path {
    fn from_lua(value: Value, lua: &Lua) -> mlua::Result<Self> {
        if !value.is_string() {
            return Err(expected("a path such as \"Transform.pos\"", &value));
        }
        let path = String::from_lua(value, lua)?;
        FieldPath::try_from(path).map(Self).map_err(Error::runtime)
    }
}

impl FromLua for Point {
    fn from_lua(value: Value, lua: &Lua) -> mlua::Result<Self> {
        match Setting::from_lua(value.clone(), lua) {
            Ok(Setting(ComponentValue::Vec3(point))) => Ok(Self(point)),
            _ => Err(expected("a vector", &value)),
        }
    }
}

impl IntoLua for Point {
    fn into_lua(self, lua: &Lua) -> mlua::Result<Value> {
        let Vec3 { x, y, z } = self.0;
        Vector::new(x, y, z).into_lua(lua)
    }
}

impl FromLua for Setting {
    fn from_lua(value: Value, lua: &Lua) -> mlua::Result<Self> {
        const WANTED: &str = "a boolean, a number, a string or a vector";
        Ok(Self(match value {
            Value::Boolean(it) => ComponentValue::Bool(it),
            Value::Integer(it) => ComponentValue::Int(it),
            // Luau has one number type, and `0 * -1` is a negative zero there.
            Value::Number(0.0) => ComponentValue::Int(0),
            Value::Number(it) => ComponentValue::Float(it as f32),
            Value::String(_) => ComponentValue::Text(String::from_lua(value, lua)?),
            Value::Vector(it) => ComponentValue::Vec3([it.x(), it.y(), it.z()].into()),
            Value::Table(ref it) => {
                let numbers: Vec<f32> = it
                    .sequence_values()
                    .collect::<mlua::Result<_>>()
                    .map_err(|_| expected(WANTED, &value))?;
                let vector = <[f32; 3]>::try_from(numbers);
                ComponentValue::Vec3(vector.map_err(|_| expected(WANTED, &value))?.into())
            }
            _ => return Err(expected(WANTED, &value)),
        }))
    }
}

impl IntoLua for Setting {
    fn into_lua(self, lua: &Lua) -> mlua::Result<Value> {
        match self.0 {
            ComponentValue::Bool(it) => it.into_lua(lua),
            ComponentValue::Int(it) => it.into_lua(lua),
            ComponentValue::Float(it) => it.into_lua(lua),
            ComponentValue::Vec3(it) => Point(it).into_lua(lua),
            ComponentValue::Text(it) => it.into_lua(lua),
        }
    }
}

impl FromLua for Fields {
    fn from_lua(value: Value, lua: &Lua) -> mlua::Result<Self> {
        const WANTED: &str = "components such as { Transform = { pos = vector.zero } }";
        let Value::Table(components) = value else {
            return Err(expected(WANTED, &value));
        };
        let mut result = Self::default();
        for pair in components.pairs::<Value, Value>() {
            let (Value::String(component), Value::Table(values)) = pair? else {
                return Err(expected(WANTED, &Value::Table(components)));
            };
            let component = component.to_str()?.to_owned();
            add_fields(lua, &mut result.fields, &component, &values)?;
            result.add.push(component);
        }
        Ok(result)
    }
}

fn add_fields(
    lua: &Lua,
    fields: &mut BTreeMap<FieldPath, ComponentValue>,
    component: &str,
    values: &Table,
) -> mlua::Result<()> {
    for pair in values.pairs::<String, Value>() {
        let (field, value) = pair?;
        let path = FieldPath {
            component: component.to_owned(),
            field,
        };
        let Setting(value) = Setting::from_lua(value, lua)
            .map_err(|error| Error::runtime(format!("{path}: {}", message(&error))))?;
        fields.insert(path, value);
    }
    Ok(())
}

fn expected(wanted: &str, value: &Value) -> Error {
    Error::runtime(format!("expected {wanted}, got {}", printed(value)))
}

/// Text for `print`. Numbers are rounded like everywhere else in the protocol, and tables print
/// without the address that would make two equal runs differ.
pub(crate) fn printed(value: &Value) -> String {
    match value {
        Value::Nil => "nil".to_owned(),
        Value::Boolean(it) => it.to_string(),
        Value::Integer(it) => it.to_string(),
        Value::Number(it) => ComponentValue::Float(*it as f32).to_string(),
        Value::String(it) => it.to_string_lossy(),
        Value::Vector(it) => ComponentValue::Vec3([it.x(), it.y(), it.z()].into()).to_string(),
        Value::Error(it) => message(it),
        other => other.type_name().to_owned(),
    }
}

/// The message as the script's author should see it, without mlua's prefixes and stack traces.
pub(crate) fn message(error: &Error) -> String {
    let text = match error {
        Error::CallbackError { cause, .. } => return message(cause),
        Error::RuntimeError(text) | Error::SyntaxError { message: text, .. } => text.clone(),
        other => other.to_string(),
    };
    match text.split_once("\nstack traceback:") {
        Some((text, _)) => text.to_owned(),
        None => text,
    }
}
