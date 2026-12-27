use std::{collections::BTreeMap, fmt};

use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct EntityId(pub u64);

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub struct SnapshotId(pub u64);

impl fmt::Display for SnapshotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(from = "[f32; 3]")]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl From<[f32; 3]> for Vec3 {
    fn from([x, y, z]: [f32; 3]) -> Self {
        Self { x, y, z }
    }
}

impl Vec3 {
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }
}

/// Component name to field name to value. A component without fields is a tag.
pub type Components = BTreeMap<String, BTreeMap<String, ComponentValue>>;

// `Int` precedes `Float` because serde tries untagged variants in order and `4` parses as both.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged, expecting = "expected a bool, a number, a string or [x,y,z]")]
pub enum ComponentValue {
    Bool(bool),
    Int(i64),
    Float(f32),
    Vec3(Vec3),
    Text(String),
}

impl ComponentValue {
    /// Type name, as shown by `schema` and in errors.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Vec3(_) => "vec3",
            Self::Text(_) => "text",
        }
    }
}

impl fmt::Display for ComponentValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(value) => value.fmt(f),
            Self::Int(value) => value.fmt(f),
            Self::Float(value) => write_float(f, *value),
            Self::Vec3(Vec3 { x, y, z }) => {
                write_float(f, *x)?;
                f.write_str(",")?;
                write_float(f, *y)?;
                f.write_str(",")?;
                write_float(f, *z)
            }
            Self::Text(text) => write_escaped(f, text),
        }
    }
}

/// Rounds to two decimals and drops what carries no information: trailing zeros and the sign of
/// a negative zero.
fn write_float(f: &mut fmt::Formatter<'_>, value: f32) -> fmt::Result {
    let rounded = format!("{value:.2}");
    let shortest = if value.is_finite() {
        rounded.trim_end_matches('0').trim_end_matches('.')
    } else {
        &rounded
    };
    f.write_str(if shortest == "-0" { "0" } else { shortest })
}

/// Keeps free text inside its TSV cell.
pub(crate) fn write_escaped(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    for character in text.chars() {
        match character {
            '\\' => f.write_str("\\\\")?,
            '\t' => f.write_str("\\t")?,
            '\n' => f.write_str("\\n")?,
            '\r' => f.write_str("\\r")?,
            other => fmt::Write::write_char(f, other)?,
        }
    }
    Ok(())
}

/// Address of a field, written `Component.field`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct FieldPath {
    pub component: String,
    pub field: String,
}

#[derive(Debug, thiserror::Error)]
#[error("`{0}` is not a field path like `Transform.pos`")]
pub struct InvalidFieldPath(String);

impl TryFrom<String> for FieldPath {
    type Error = InvalidFieldPath;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        match path.split_once('.') {
            Some((component, field))
                if !component.is_empty() && !field.is_empty() && !field.contains('.') =>
            {
                Ok(Self {
                    component: component.to_owned(),
                    field: field.to_owned(),
                })
            }
            _ => Err(InvalidFieldPath(path)),
        }
    }
}

impl fmt::Display for FieldPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.component, self.field)
    }
}
