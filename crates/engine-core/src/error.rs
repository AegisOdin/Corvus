use engine_protocol::{EntityId, FieldPath, InputSpan, ParseError, SnapshotId};

use crate::ports::{Breakdown, RejectedValue, ScriptError};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    BadCommand(#[from] ParseError),
    #[error("component {0} is not in the schema")]
    UnknownComponent(String),
    #[error("field {0} is not in the schema")]
    UnknownField(FieldPath),
    #[error("entity {0} does not exist")]
    UnknownEntity(EntityId),
    #[error("snapshot {0} does not exist or was discarded")]
    UnknownSnapshot(SnapshotId),
    #[error("{path} expects {expected}, got {actual}")]
    TypeMismatch {
        path: FieldPath,
        expected: &'static str,
        actual: &'static str,
    },
    #[error("{0} must be finite")]
    NotFinite(FieldPath),
    #[error(transparent)]
    Rejected(#[from] RejectedValue),
    #[error("`{0}` is not a name: use letters, digits and _, starting with a letter")]
    InvalidName(String),
    #[error("{0} is built in and cannot be redefined")]
    BuiltIn(String),
    #[error(transparent)]
    Physics(#[from] Breakdown),
    #[error(transparent)]
    Script(#[from] ScriptError),
    #[error("near needs a finite position and a finite radius of 0 or more")]
    InvalidNear,
    #[error("in_aabb needs finite corners with min no greater than max on every axis")]
    InvalidAabb,
    #[error("raycast needs finite vectors, a dir other than zero and a max of 0 or more")]
    InvalidRay,
    #[error("input {} [{},{}) is empty or outside the {frames} frame run", .span.action, .span.from, .span.until)]
    InvalidInput { span: InputSpan, frames: u32 },
}

impl EngineError {
    /// Stable identifier that agents can branch on. The message may change; the code may not.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadCommand(_) => "bad_command",
            Self::UnknownComponent(_) => "unknown_component",
            Self::UnknownField(_) => "unknown_field",
            Self::UnknownEntity(_) => "unknown_entity",
            Self::UnknownSnapshot(_) => "unknown_snapshot",
            Self::TypeMismatch { .. } => "type_mismatch",
            Self::NotFinite(_) | Self::Rejected(_) => "invalid_value",
            Self::InvalidName(_) | Self::BuiltIn(_) => "invalid_name",
            Self::Physics(_) => "physics_error",
            Self::Script(_) => "script_error",
            Self::InvalidNear | Self::InvalidAabb | Self::InvalidRay => "invalid_query",
            Self::InvalidInput { .. } => "invalid_input",
        }
    }
}
