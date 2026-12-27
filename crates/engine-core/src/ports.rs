use std::collections::BTreeSet;

use engine_protocol::{
    Capture, ComponentValue, Components, EntityId, Event, FieldPath, Hit, Query, Ray, Row,
};

use crate::{state::WorldState, world::World};

/// A value of the right type that the backend still cannot represent, such as a negative size.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {reason}")]
pub struct RejectedValue {
    pub path: FieldPath,
    pub reason: String,
}

/// The entity that keeps a whole world from being restored.
#[derive(Debug, thiserror::Error)]
#[error("entity {id}: {value}")]
pub struct RejectedEntity {
    pub id: EntityId,
    pub value: RejectedValue,
}

/// Storage for entities. Callers validate names and types against [`schema`](Self::schema) first,
/// and models with [`AssetStore`]. A method that returns an error leaves the world untouched.
pub trait WorldBackend: AssetStore {
    /// The components that the backend itself understands, with their default values. Must include
    /// `Transform.pos`, a vec3 in world space, and `Model.path`, a text that is empty by default.
    /// Any other component is gameplay data, which the backend stores and returns as given.
    fn schema(&self) -> &Components;

    /// Returns matches in any order.
    fn query(&self, query: &Query) -> Vec<Row>;

    /// Sees the world as last written, without waiting for a step.
    fn raycast(&self, ray: &Ray) -> Option<Hit>;

    fn read(&self, id: EntityId) -> Option<Components>;

    /// False if the entity does not exist.
    fn has(&self, id: EntityId, component: &str) -> bool;

    /// One value of what [`read`](Self::read) returns. Scripts do this many times per frame.
    fn read_field(&self, id: EntityId, path: &FieldPath) -> Option<ComponentValue>;

    /// The id that the next [`spawn`](Self::spawn) assigns.
    fn next_id(&self) -> EntityId;

    /// Assigns the next id in sequence, so that replays name entities identically.
    fn spawn(&mut self, components: &Components) -> Result<EntityId, RejectedValue>;

    /// Replaces the entity's components with `components` and whatever those require. Scripts call
    /// this during a run, so it must not disturb what did not change, such as ongoing contacts.
    fn write(&mut self, id: EntityId, components: &Components) -> Result<(), RejectedValue>;

    /// Must equal a [`write`](Self::write) of the current components with this one value changed, in
    /// errors too. The entity has the component. Scripts do this many times per frame.
    fn write_field(
        &mut self,
        id: EntityId,
        path: &FieldPath,
        value: &ComponentValue,
    ) -> Result<(), RejectedValue>;

    fn despawn(&mut self, id: EntityId);

    fn capture(&self) -> WorldState;

    /// Accepts whatever `capture` returned, and `capture` then returns it again. Has to reject what
    /// `spawn` and `write` would never have let in, because a person may have written the state in a
    /// scene file.
    fn restore(&mut self, state: &WorldState) -> Result<(), RejectedEntity>;
}

#[derive(Debug, thiserror::Error)]
#[error("physics broke down at entity {0}, probably because of an extreme size, speed or position")]
pub struct Breakdown(pub EntityId);

pub trait SimulationRunner {
    /// Puts the world in the state `world` and discards everything `capture` does not report, such as
    /// contact caches. The run that follows may depend only on that state and the inputs.
    fn begin(&mut self, world: &WorldState) -> Result<(), RejectedEntity>;

    /// Advances 1/60 s with the given actions held, and returns the events in a repeatable order.
    /// Fails if a number overflowed. The world is then only good for looking at and restoring.
    fn step(&mut self, held: &BTreeSet<&str>) -> Result<Vec<Event>, Breakdown>;
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("capture needs a GPU: {0}")]
    NoGpu(String),
    #[error("the GPU failed: {0}")]
    Failed(String),
    /// A model broke or vanished after somebody assigned it.
    #[error(transparent)]
    Asset(#[from] AssetError),
    #[error("{path}: {reason}")]
    Unwritable { path: String, reason: String },
}

pub trait Renderer {
    /// Draws `world` and writes the picture to the file that `capture` names, as a PNG. Callers
    /// validate the camera and the size first. Gets a copy of the world, because looking at a level
    /// must not change what happens in it. Nothing may be set up before the first call: most
    /// sessions never make one, and some run where there is no GPU.
    fn draw(&mut self, world: &WorldState, capture: &Capture) -> Result<(), RenderError>;
}

/// The message says where the problem is, as `path:line: problem`.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ScriptError(pub String);

/// The content of a script file when somebody read it.
pub struct Source {
    pub path: String,
    pub text: String,
}

/// What scripts can see and do during one frame.
pub struct Frame<'a> {
    /// Starts at 0 in every run.
    pub number: u32,
    pub world: World<'a>,
    pub held: &'a BTreeSet<&'a str>,
    /// Scripts append here, so that whatever they reported before failing is not lost.
    pub events: &'a mut Vec<Event>,
}

pub trait ScriptRuntime {
    /// Reads the files at `paths`. Apart from [`begin`](Self::begin), so that many runs can share what
    /// was read once.
    fn read(&self, paths: &[String]) -> Result<Vec<Source>, ScriptError>;

    /// Starts afresh with these scripts and no others. Nothing that a script remembered survives.
    fn begin(&mut self, scripts: &[Source], seed: u64) -> Result<(), ScriptError>;

    /// Runs before the physics step.
    fn update(&mut self, frame: Frame) -> Result<(), ScriptError>;

    /// Runs after the physics step, with the contacts that started in it.
    fn react(&mut self, frame: Frame, contacts: &[Event]) -> Result<(), ScriptError>;
}

/// An engine without scripts.
impl ScriptRuntime for () {
    fn read(&self, paths: &[String]) -> Result<Vec<Source>, ScriptError> {
        if paths.is_empty() {
            Ok(Vec::new())
        } else {
            Err(ScriptError("this engine cannot run scripts".to_owned()))
        }
    }

    fn begin(&mut self, _scripts: &[Source], _seed: u64) -> Result<(), ScriptError> {
        Ok(())
    }

    fn update(&mut self, _frame: Frame) -> Result<(), ScriptError> {
        Ok(())
    }

    fn react(&mut self, _frame: Frame, _contacts: &[Event]) -> Result<(), ScriptError> {
        Ok(())
    }
}

/// A file that is missing or broken.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {reason}")]
pub struct AssetError {
    pub path: String,
    pub reason: String,
}

/// The files that components and scripts name, relative to the directory where the engine runs.
pub trait AssetStore {
    /// Finds out whether the file at `path`, and every other file that it refers to, can be shown as
    /// a model. Called when somebody assigns `Model.path`, and at no other time: runs and rollbacks
    /// must not depend on what is on the disk. Leaves the expensive decoding to [`Renderer::draw`].
    fn check_model(&self, path: &str) -> Result<(), AssetError>;

    /// Finds out whether the file at `path` is a sound. Called whenever a script plays one, so it should
    /// look no further than it takes to recognize the format.
    fn check_sound(&self, path: &str) -> Result<(), AssetError>;
}
