//! Wire contract between agents and the engine.
//!
//! A request is one line of JSON, parsed by [`Command::parse`]. A response is zero or more lines of
//! TSV followed by a blank line, written by [`Response`]'s `Display`. An empty response means the
//! command succeeded and has nothing to report. A line starting with `!` reports an error.
//!
//! The files in `tests/golden` specify both directions byte for byte.

mod command;
mod response;
mod value;

pub use command::{
    Aabb, Capture, Command, InputSpan, Near, ParseError, Playtest, Query, Ray, Simulation, Spawn,
    Variant,
};
pub use response::{Change, Event, Failure, Hit, Response, Row, Trace, TraceEvent};
pub use value::{
    ComponentValue, Components, EntityId, FieldPath, InvalidFieldPath, SnapshotId, Vec3,
};
