use std::collections::BTreeSet;

use engine_protocol::{Components, EntityId, Event, FieldPath, Hit, Query, Ray, Row};

use crate::world::WorldState;

/// A value of the right type that the backend still cannot represent, such as a negative size.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {reason}")]
pub struct RejectedValue {
    pub path: FieldPath,
    pub reason: String,
}

/// Storage for entities. Callers validate names and types against [`schema`](Self::schema) first.
/// A method that returns an error leaves the world untouched.
pub trait WorldBackend {
    /// Every registered component with its default values. Must include `Transform.pos`, a vec3
    /// in world space.
    fn schema(&self) -> &Components;

    /// Returns matches in any order.
    fn query(&self, query: &Query) -> Vec<Row>;

    /// Sees the world as last written, without waiting for a step.
    fn raycast(&self, ray: &Ray) -> Option<Hit>;

    fn read(&self, id: EntityId) -> Option<Components>;

    /// Assigns the next id in sequence, so that replays name entities identically.
    fn spawn(&mut self, components: &Components) -> Result<EntityId, RejectedValue>;

    /// Replaces the entity's components with `components` and whatever those require.
    fn write(&mut self, id: EntityId, components: &Components) -> Result<(), RejectedValue>;

    fn despawn(&mut self, id: EntityId);

    fn capture(&self) -> WorldState;

    /// Afterwards, `capture` returns a value equal to `state`.
    fn restore(&mut self, state: &WorldState) -> Result<(), RejectedValue>;
}

pub trait SimulationRunner {
    /// Discards everything `capture` does not report, such as contact caches. The run that follows
    /// may depend only on the captured state, the seed and the inputs.
    fn begin(&mut self, seed: u64) -> Result<(), RejectedValue>;

    /// Advances 1/60 s with the given actions held, and returns the events in a repeatable order.
    fn step(&mut self, held: &BTreeSet<&str>) -> Vec<Event>;
}

#[derive(Debug, thiserror::Error)]
#[error("{script}: {message}")]
pub struct ScriptError {
    pub script: String,
    pub message: String,
}

pub trait ScriptRuntime {
    /// Compiles `source` and replaces the script called `name`. On error the previous version
    /// keeps running.
    fn load(&mut self, name: &str, source: &str) -> Result<(), ScriptError>;

    /// Runs every script for one frame. `events` are those of the previous step; the returned ones
    /// join the trace.
    fn update(
        &mut self,
        world: &mut dyn WorldBackend,
        held: &BTreeSet<&str>,
        events: &[Event],
    ) -> Result<Vec<Event>, ScriptError>;
}

#[derive(Debug, thiserror::Error)]
pub enum AssetError {
    #[error("{0} does not exist")]
    NotFound(String),
    #[error("{path}: {reason}")]
    Unreadable { path: String, reason: String },
}

pub trait AssetStore {
    /// Makes the file at `path`, relative to the project, available to components that name it.
    fn load(&mut self, path: &str) -> Result<(), AssetError>;
}
