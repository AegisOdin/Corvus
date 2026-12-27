//! Backend-agnostic ports and domain rules. Adapters depend on this crate, never the reverse.

mod engine;
mod error;
mod ports;
mod run;
mod scene;
mod session;
mod state;
mod world;

pub use engine::Engine;
pub use error::EngineError;
pub use ports::{
    AssetError, AssetStore, Breakdown, Frame, RejectedEntity, RejectedValue, RenderError, Renderer,
    ScriptError, ScriptRuntime, SimulationRunner, Source, WorldBackend,
};
pub use session::Session;
pub use state::{WorldState, diff};
pub use world::World;
