//! Runs of the level: one on the world of the session, or many at once on copies of it.

use std::{
    collections::BTreeSet,
    panic,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use engine_protocol::{Components, Event, Failure, InputSpan, Playtest, Trace, TraceEvent};

use crate::{
    error::EngineError,
    ports::{Frame, ScriptRuntime, SimulationRunner, Source, WorldBackend},
    state::WorldState,
    world::World,
};

/// What all the variants of a level have in common.
pub(crate) struct Setup<'a> {
    pub world: &'a WorldState,
    pub schema: &'a Components,
    pub scripts: &'a [Source],
    pub frames: u32,
}

impl Setup<'_> {
    /// Leaves `backend` as the run ended. An error means that it did not start.
    pub fn play<B: WorldBackend + SimulationRunner, S: ScriptRuntime>(
        &self,
        backend: &mut B,
        scripts: &mut S,
        seed: u64,
        inputs: &[&InputSpan],
        is_watched: impl Fn(&Event) -> bool,
    ) -> Result<Trace, EngineError> {
        scripts.begin(self.scripts, seed)?;
        backend.begin(self.world)?;
        let mut trace = Trace::default();
        for frame in 0..self.frames {
            let held = inputs
                .iter()
                .filter(|span| (span.from..span.until).contains(&frame))
                .map(|span| span.action.as_str())
                .collect();
            let step = step(backend, scripts, self.schema, frame, &held);
            let events = step.events.into_iter();
            trace
                .events
                .extend(events.filter(|it| is_watched(&it.event)));
            if step.failure.is_some() {
                trace.failure = step.failure;
                break;
            }
        }
        Ok(trace)
    }

    /// Returns the traces in the order of the variants. A script with a mistake cannot start any of
    /// them, and it is enough to say so once.
    pub fn play_all<B, S>(
        &self,
        playtest: &Playtest,
        threads: usize,
    ) -> Result<Vec<Trace>, EngineError>
    where
        B: WorldBackend + SimulationRunner + Default,
        S: ScriptRuntime + Default,
    {
        let next = AtomicUsize::new(0);
        // Backends and script runtimes cannot move between threads, so each thread makes its own. They
        // serve one variant after another, because `begin` leaves nothing of the previous run.
        let work = || {
            let (mut backend, mut scripts) = (B::default(), S::default());
            let mut traces = Vec::new();
            loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(variant) = playtest.variants.get(index) else {
                    return traces;
                };
                let inputs: Vec<_> = playtest.inputs.iter().chain(&variant.inputs).collect();
                let is_watched = |event: &Event| playtest.watch.iter().any(|it| it == event.name());
                let trace = self.play(
                    &mut backend,
                    &mut scripts,
                    variant.seed,
                    &inputs,
                    is_watched,
                );
                traces.push((index, trace));
            }
        };
        let mut traces: Vec<_> = thread::scope(|scope| {
            let workers: Vec<_> = (0..threads.clamp(1, playtest.variants.len()))
                .map(|_| scope.spawn(work))
                .collect();
            let finished = workers.into_iter().map(|worker| worker.join());
            finished
                .flat_map(|it| it.unwrap_or_else(|payload| panic::resume_unwind(payload)))
                .collect()
        });
        traces.sort_unstable_by_key(|(index, _)| *index);
        let mut problems = traces
            .iter()
            .map(|(_, trace)| trace.as_ref().err().map(ToString::to_string));
        let first = problems.next().flatten();
        if first.is_some()
            && problems.all(|it| it == first)
            && let Some((_, Err(error))) = traces.pop()
        {
            return Err(error);
        }
        let traces = traces.into_iter().map(|(_, trace)| {
            trace.unwrap_or_else(|error| Trace {
                events: Vec::new(),
                failure: Some(Failure {
                    code: error.code(),
                    message: error.to_string(),
                }),
            })
        });
        Ok(traces.collect())
    }
}

/// Plays one frame of a run and returns everything that happened in it.
pub(crate) fn step<B: WorldBackend + SimulationRunner, S: ScriptRuntime>(
    backend: &mut B,
    scripts: &mut S,
    schema: &Components,
    frame: u32,
    held: &BTreeSet<&str>,
) -> Trace {
    let mut events = Vec::new();
    let mut play = || {
        scripts.update(Frame {
            number: frame,
            world: World::new(backend, schema),
            held,
            events: &mut events,
        })?;
        let contacts = backend.step(held)?;
        events.extend_from_slice(&contacts);
        scripts.react(
            Frame {
                number: frame,
                world: World::new(backend, schema),
                held,
                events: &mut events,
            },
            &contacts,
        )?;
        Ok(())
    };
    let failure = play().err().map(|error: EngineError| Failure {
        code: error.code(),
        message: format!("frame {frame}: {error}"),
    });
    let events = events.into_iter().map(|event| TraceEvent { frame, event });
    Trace {
        events: events.collect(),
        failure,
    }
}

pub(crate) fn check_inputs(inputs: &[InputSpan], frames: u32) -> Result<(), EngineError> {
    let is_valid = |span: &&InputSpan| span.from < span.until && span.until <= frames;
    match inputs.iter().find(|span| !is_valid(span)) {
        Some(span) => Err(EngineError::InvalidInput {
            span: span.clone(),
            frames,
        }),
        None => Ok(()),
    }
}
