//! Backend-agnostic ports and domain rules. Adapters depend on this crate, never the reverse.

mod edit;
mod engine;
mod error;
mod ports;
mod world;

pub use engine::Engine;
pub use error::EngineError;
pub use ports::{
    AssetError, AssetStore, RejectedValue, ScriptError, ScriptRuntime, SimulationRunner,
    WorldBackend,
};
pub use world::{WorldState, diff};
