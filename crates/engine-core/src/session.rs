use std::{
    collections::{BTreeMap, BTreeSet},
    mem,
};

use engine_protocol::{Components, InputSpan, Simulation, Trace};

use crate::{
    ports::{ScriptRuntime, SimulationRunner, WorldBackend},
    run::step,
    state::WorldState,
};

/// A run that somebody plays live. Nobody knows its inputs or its length in advance, so it remembers
/// them: `simulate` then repeats it from the same world.
pub struct Session<B, S> {
    pub(crate) backend: B,
    pub(crate) scripts: S,
    pub(crate) schema: Components,
    pub(crate) recording: Simulation,
    /// The actions held in the last frame, and since which frame.
    pub(crate) held: BTreeMap<String, u32>,
}

impl<B: WorldBackend + SimulationRunner, S: ScriptRuntime> Session<B, S> {
    /// Plays the next frame. After a failure the run is over.
    pub fn step(&mut self, held: &BTreeSet<&str>) -> Trace {
        let frame = self.recording.frames;
        let last = mem::take(&mut self.held);
        for (action, from) in last {
            if held.contains(action.as_str()) {
                self.held.insert(action, from);
            } else {
                self.recording.inputs.push(InputSpan {
                    action,
                    from,
                    until: frame,
                });
            }
        }
        for &action in held {
            self.held.entry(action.to_owned()).or_insert(frame);
        }
        self.recording.frames += 1;
        let trace = step(
            &mut self.backend,
            &mut self.scripts,
            &self.schema,
            frame,
            held,
        );
        for it in &trace.events {
            let name = it.event.name();
            if !self.recording.watch.iter().any(|it| it == name) {
                self.recording.watch.push(name.to_owned());
            }
        }
        trace
    }

    pub fn state(&self) -> WorldState {
        self.backend.capture()
    }

    /// The run up to now. It watches every kind of event that happened.
    pub fn recording(&self) -> Simulation {
        let mut recording = self.recording.clone();
        let held = self.held.iter().map(|(action, &from)| InputSpan {
            action: action.clone(),
            from,
            until: recording.frames,
        });
        recording.inputs.extend(held);
        recording
    }
}
