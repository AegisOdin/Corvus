//! `corvus run`: a person plays a level in a window.

use std::{
    cell::RefCell,
    collections::BTreeSet,
    error::Error,
    io::{self, Write},
    panic::{self, AssertUnwindSafe},
    rc::Rc,
};

use engine_bevy::{BevyBackend, Keys, show};
use engine_core::Engine;
use engine_protocol::{Command, Trace, TraceEvent};
use engine_scripting::LuauRuntime;
use serde_json::json;

/// What `corvus run` was asked for.
pub struct Options {
    scene: String,
    seed: u64,
    keys: Keys,
}

impl Options {
    /// Reads what follows `run`.
    pub fn parse(arguments: &[String]) -> Result<Self, String> {
        let mut scene = None;
        let mut seed = 0;
        let mut keys = Keys::default();
        let mut is_windowed = false;
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            let mut value = || {
                let value = arguments.next();
                value.ok_or_else(|| format!("{argument} needs a value"))
            };
            match argument.as_str() {
                "--windowed" => is_windowed = true,
                "--seed" => {
                    let value = value()?;
                    let number = value.parse();
                    seed = number.map_err(|_| format!("{value} is not a seed"))?;
                }
                "--key" => {
                    let value = value()?;
                    let (key, action) = value
                        .split_once('=')
                        .filter(|(_, action)| !action.is_empty())
                        .ok_or_else(|| format!("{value} is not like F=Fire"))?;
                    if !keys.bind(key, action) {
                        return Err(format!("there is no key {key}"));
                    }
                }
                option if option.starts_with('-') => {
                    return Err(format!("unknown option {option}"));
                }
                path if scene.is_none() => scene = Some(path.to_owned()),
                path => return Err(format!("one scene at a time, not also {path}")),
            }
        }
        if !is_windowed {
            return Err(
                "run needs --windowed, because without a window nobody can play".to_owned(),
            );
        }
        Ok(Self {
            scene: scene.ok_or("run needs the path of a scene")?,
            seed,
            keys,
        })
    }
}

/// Reports events while they happen on stderr, and at the end writes the commands that repeat the run
/// to stdout.
pub fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let Options { scene, seed, keys } = options;
    let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
    engine.execute(Command::Load {
        path: scene.clone(),
    })?;
    let session = Rc::new(RefCell::new(engine.play(seed)?));
    let failure = Rc::new(RefCell::new(None));
    let title = format!("{scene} - Corvus");
    let world = session.borrow().state();
    let play = {
        let (session, failure) = (Rc::clone(&session), Rc::clone(&failure));
        move |held: &BTreeSet<&str>| {
            let mut session = session.borrow_mut();
            let trace = session.step(held);
            report(&trace);
            let Trace {
                events,
                failure: it,
            } = trace;
            let is_over = it.is_some();
            failure.replace(it);
            let events = events.into_iter().map(|it| it.event).collect();
            (!is_over).then(|| (session.state(), events))
        }
    };
    // bevy, winit and graphics drivers panic now and then. That must not cost what somebody played.
    let shown = panic::catch_unwind(AssertUnwindSafe(|| show(&title, keys, world, play)));
    let recording = session.borrow().recording();
    if recording.frames > 0 {
        let mut output = io::stdout().lock();
        writeln!(output, "{}", json!({ "cmd": "load", "path": scene }))?;
        writeln!(output, "{recording}")?;
    }
    shown.map_err(|_| "the window crashed")??;
    match failure.take() {
        Some(failure) => Err(failure.message.into()),
        None => Ok(()),
    }
}

fn report(trace: &Trace) {
    for TraceEvent { frame, event } in &trace.events {
        // A closed terminal is no reason to stop the game.
        let _ = writeln!(io::stderr(), "{frame}\t{event}");
    }
}
