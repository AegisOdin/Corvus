use std::{collections::BTreeMap, fmt};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::value::{ComponentValue, EntityId, FieldPath, SnapshotId, Vec3};

// `Schema` has braces because serde ignores `deny_unknown_fields` on unit variants.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Schema {},
    Query(Query),
    Raycast(Ray),
    /// Registers a gameplay component with its default values, or changes one. Without fields it is
    /// a tag.
    Define {
        component: String,
        #[serde(default)]
        fields: BTreeMap<String, ComponentValue>,
    },
    Spawn(Spawn),
    Set {
        id: EntityId,
        #[serde(default)]
        add: Vec<String>,
        #[serde(default)]
        remove: Vec<String>,
        #[serde(default)]
        fields: BTreeMap<FieldPath, ComponentValue>,
    },
    Despawn {
        id: EntityId,
    },
    /// Reports what changed between a snapshot and now.
    Diff {
        since: SnapshotId,
    },
    Snapshot {},
    Commit {
        snapshot: SnapshotId,
    },
    Rollback {
        snapshot: SnapshotId,
    },
    /// Replaces the active scripts. They run in this order.
    Scripts {
        paths: Vec<String>,
    },
    /// Writes the entities, the defined components and the choice of scripts to a file.
    Save {
        path: String,
    },
    /// Replaces all that with the content of a file.
    Load {
        path: String,
    },
    Simulate(Simulation),
    Playtest(Playtest),
    Capture(Capture),
}

/// Describes a new entity. Components named by `fields` need not be repeated in `add`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spawn {
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<FieldPath, ComponentValue>,
}

/// Matches entities that have every selected field and pass every filter. The spatial filters test
/// `Transform.pos`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    #[serde(default)]
    pub select: Vec<FieldPath>,
    #[serde(default)]
    pub with: Vec<String>,
    #[serde(default)]
    pub without: Vec<String>,
    pub near: Option<Near>,
    pub in_aabb: Option<Aabb>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Near {
    pub at: Vec3,
    pub radius: f32,
}

impl Near {
    pub fn contains(&self, point: Vec3) -> bool {
        let (x, y, z) = (
            point.x - self.at.x,
            point.y - self.at.y,
            point.z - self.at.z,
        );
        x * x + y * y + z * z <= self.radius * self.radius
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn contains(&self, point: Vec3) -> bool {
        (self.min.x..=self.max.x).contains(&point.x)
            && (self.min.y..=self.max.y).contains(&point.y)
            && (self.min.z..=self.max.z).contains(&point.z)
    }
}

/// Finds the nearest solid collider. Sensors do not block rays.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ray {
    pub from: Vec3,
    /// Any length other than zero.
    pub dir: Vec3,
    /// Unlimited when absent.
    pub max: Option<f32>,
    /// The ray passes through this entity, usually the one that casts it. An id that no longer
    /// exists is not an error, because nothing can hit it.
    pub ignore: Option<EntityId>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Simulation {
    pub frames: u32,
    #[serde(default)]
    pub seed: u64,
    #[serde(default)]
    pub inputs: Vec<InputSpan>,
    /// Names of the events to report. Required, so that nobody mistakes an unwatched run for an
    /// uneventful one. An unknown name matches nothing: scripts invent signal names as they run.
    pub watch: Vec<String>,
}

/// The line of JSONL that asks for this run.
impl fmt::Display for Simulation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inputs = self.inputs.iter();
        let inputs = inputs.map(|it| json!([it.action, it.from, it.until]));
        write!(
            f,
            r#"{{"cmd":"simulate","frames":{},"seed":{},"inputs":{},"watch":{}}}"#,
            self.frames,
            self.seed,
            Value::from_iter(inputs),
            json!(self.watch)
        )
    }
}

/// Plays the level once per variant, each time from the current world, and leaves the world as it is.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Playtest {
    pub frames: u32,
    /// What every variant holds, besides its own inputs.
    #[serde(default)]
    pub inputs: Vec<InputSpan>,
    /// As in [`Simulation`], except that the output of `print` also has to be asked for. Hundreds of
    /// runs would repeat it.
    pub watch: Vec<String>,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    #[serde(default)]
    pub seed: u64,
    #[serde(default)]
    pub inputs: Vec<InputSpan>,
}

/// Holds an action from frame `from` up to, but not including, frame `until`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(from = "(String, u32, u32)")]
pub struct InputSpan {
    pub action: String,
    pub from: u32,
    pub until: u32,
}

impl From<(String, u32, u32)> for InputSpan {
    fn from((action, from, until): (String, u32, u32)) -> Self {
        Self {
            action,
            from,
            until,
        }
    }
}

/// Draws the world to a PNG file, as a camera at `from` that looks towards `at` sees it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub path: String,
    pub from: Vec3,
    pub at: Vec3,
    /// Makes the view orthographic, with this height in meters. Perspective when absent.
    pub ortho: Option<f32>,
    /// Width and height in pixels.
    #[serde(default = "default_size")]
    pub size: [u32; 2],
}

/// Large enough to read a level at a glance, and cheap for a model that pays by the pixel.
fn default_size() -> [u32; 2] {
    [640, 360]
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ParseError(String);

impl Command {
    pub fn parse(line: &str) -> Result<Self, ParseError> {
        serde_json::from_str(line).map_err(|error| {
            // Every command is a single line, so serde_json's " at line 1 column N" suffix wastes
            // tokens. The column only helps when the JSON itself is malformed.
            let text = error.to_string();
            let message = text.split(" at line ").next().unwrap_or(&text);
            ParseError(if error.is_data() {
                message.to_owned()
            } else {
                format!("{message} at column {}", error.column())
            })
        })
    }
}
