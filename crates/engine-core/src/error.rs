use engine_protocol::{EntityId, FieldPath, InputSpan, ParseError, SnapshotId};

use crate::{
    engine::LARGEST_CAPTURE,
    ports::{AssetError, Breakdown, RejectedEntity, RejectedValue, RenderError, ScriptError},
    world::ID_LIMIT,
};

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
    #[error(
        "no ids are left below {ID_LIMIT}: save the scene, lower next-id and the ids above it, and load it"
    )]
    OutOfIds,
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
    #[error(transparent)]
    RejectedEntity(#[from] RejectedEntity),
    #[error(transparent)]
    Asset(#[from] AssetError),
    #[error("`{0}` is not a name: use letters, digits and _, starting with a letter")]
    InvalidName(String),
    #[error("{0} is built in and cannot be redefined")]
    BuiltIn(String),
    #[error(transparent)]
    Physics(#[from] Breakdown),
    #[error(transparent)]
    Script(#[from] ScriptError),
    #[error("{0}")]
    SceneSyntax(String),
    #[error("{path}:{line}: {problem}")]
    SceneLine {
        path: String,
        line: usize,
        problem: Box<EngineError>,
    },
    #[error("{path}: {reason}")]
    SceneFile { path: String, reason: String },
    #[error("near needs a finite position and a finite radius of 0 or more")]
    InvalidNear,
    #[error("in_aabb needs finite corners with min no greater than max on every axis")]
    InvalidAabb,
    #[error("raycast needs finite vectors, a dir other than zero and a max of 0 or more")]
    InvalidRay,
    #[error("input {} [{},{}) is empty or outside the {frames} frame run", .span.action, .span.from, .span.until)]
    InvalidInput { span: InputSpan, frames: u32 },
    #[error("playtest needs at least one variant")]
    NoVariants,
    #[error("variant {index}: {problem}")]
    Variant {
        index: usize,
        problem: Box<EngineError>,
    },
    #[error(
        "capture needs finite points, an at other than from, an ortho above 0 and a size from 1 to \
         {LARGEST_CAPTURE} pixels"
    )]
    InvalidView,
    #[error(transparent)]
    Render(#[from] RenderError),
}

impl EngineError {
    /// Blames a line of a scene file.
    pub(crate) fn at(self, path: &str, line: usize) -> Self {
        Self::SceneLine {
            path: path.to_owned(),
            line,
            problem: Box::new(self),
        }
    }

    /// Stable identifier that agents can branch on. The message may change; the code may not.
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadCommand(_) => "bad_command",
            Self::UnknownComponent(_) => "unknown_component",
            Self::UnknownField(_) => "unknown_field",
            Self::UnknownEntity(_) => "unknown_entity",
            Self::OutOfIds => "out_of_ids",
            Self::UnknownSnapshot(_) => "unknown_snapshot",
            Self::TypeMismatch { .. } => "type_mismatch",
            Self::NotFinite(_) | Self::Rejected(_) | Self::RejectedEntity(_) => "invalid_value",
            Self::Asset(_) | Self::Render(RenderError::Asset(_)) => "asset_error",
            Self::InvalidName(_) | Self::BuiltIn(_) => "invalid_name",
            Self::Physics(_) => "physics_error",
            Self::Script(_) => "script_error",
            Self::SceneSyntax(_) | Self::SceneLine { .. } | Self::SceneFile { .. } => "scene_error",
            Self::InvalidNear | Self::InvalidAabb | Self::InvalidRay => "invalid_query",
            Self::InvalidInput { .. } | Self::NoVariants => "invalid_input",
            Self::Variant { problem, .. } => problem.code(),
            Self::InvalidView => "invalid_view",
            Self::Render(RenderError::NoGpu(_)) => "no_gpu",
            Self::Render(RenderError::Failed(_)) => "render_error",
            Self::Render(RenderError::Unwritable { .. }) => "write_error",
        }
    }
}
