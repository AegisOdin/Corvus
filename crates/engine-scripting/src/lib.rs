//! Luau adapter for the `engine-core` scripting port.

mod api;
mod convert;

use std::{cell::Cell, fs, io, rc::Rc};

use api::Gate;
use engine_core::{Frame, ScriptError, ScriptRuntime, Source};
use engine_protocol::Event;
use mlua::{
    Error, Function, IntoLuaMulti, Lua, LuaOptions, StdLib, Table, VmState, chunk::ChunkMode,
};

const SECONDS_PER_FRAME: f64 = 1.0 / 60.0;

const CALLBACKS: [&str; 3] = ["on_collision", "on_trigger", "update"];

/// Without `os`, whose clock would make runs unrepeatable, and without anything that reaches
/// outside the script.
const LIBRARIES: [StdLib; 8] = [
    StdLib::BIT,
    StdLib::BUFFER,
    StdLib::COROUTINE,
    StdLib::MATH,
    StdLib::STRING,
    StdLib::TABLE,
    StdLib::UTF8,
    StdLib::VECTOR,
];

const MEMORY_LIMIT: usize = 256 << 20;

/// Work allowed in one callback round, in loop iterations and calls. Counted instead of timed, so
/// that a script fails on the same frame everywhere.
const BUDGET: u32 = 10_000_000;

/// Runs each file in its own environment. Scripts share data through components.
#[derive(Default)]
pub struct LuauRuntime {
    /// Absent until the first run, and in games without scripts.
    run: Option<Run>,
}

struct Run {
    lua: Lua,
    api: Table,
    gate: Gate,
    budget: Budget,
    scripts: Vec<Script>,
}

struct Script {
    path: String,
    environment: Table,
}

#[derive(Clone, Default)]
struct Budget(Rc<Cell<u32>>);

impl Budget {
    fn refill(&self) {
        self.0.set(BUDGET);
    }

    fn spend(&self, amount: u32) -> mlua::Result<()> {
        let left = self.0.get().checked_sub(amount);
        self.0.set(left.unwrap_or(0));
        left.map(drop)
            .ok_or_else(|| Error::runtime("too much work for one frame, is there an endless loop?"))
    }
}

impl ScriptRuntime for LuauRuntime {
    fn read(&self, paths: &[String]) -> Result<Vec<Source>, ScriptError> {
        let sources = paths.iter().map(|path| {
            let text = fs::read_to_string(path).map_err(|error| {
                ScriptError(match error.kind() {
                    io::ErrorKind::NotFound => format!("{path}: file not found"),
                    _ => format!("{path}: {error}"),
                })
            })?;
            let path = path.clone();
            Ok(Source { path, text })
        });
        sources.collect()
    }

    fn begin(&mut self, scripts: &[Source], seed: u64) -> Result<(), ScriptError> {
        self.run = Run::start(scripts, seed)?;
        Ok(())
    }

    fn update(&mut self, frame: Frame) -> Result<(), ScriptError> {
        let Some(run) = &self.run else {
            return Ok(());
        };
        let number = frame.number;
        run.with_frame(frame, |script| {
            script.call("update", (SECONDS_PER_FRAME, number))
        })
    }

    fn react(&mut self, frame: Frame, contacts: &[Event]) -> Result<(), ScriptError> {
        let Some(run) = self.run.as_ref().filter(|_| !contacts.is_empty()) else {
            return Ok(());
        };
        run.with_frame(frame, |script| {
            contacts.iter().try_for_each(|contact| match contact {
                Event::Collision(a, b) => script.call("on_collision", (a.0, b.0)),
                Event::Trigger(sensor, body) => script.call("on_trigger", (sensor.0, body.0)),
                Event::Signal { .. } | Event::Sound(_) | Event::Print(_) => Ok(()),
            })
        })
    }
}

impl Run {
    fn start(sources: &[Source], seed: u64) -> Result<Option<Self>, ScriptError> {
        if sources.is_empty() {
            return Ok(None);
        }
        let mut run = Self::new(seed).map_err(|error| ScriptError(convert::message(&error)))?;
        for Source { path, text } in sources {
            run.budget.refill();
            let script = run
                .execute(path, text)
                .map_err(|error| located(path, &error))?;
            run.scripts.push(script);
        }
        Ok(Some(run))
    }

    fn new(seed: u64) -> mlua::Result<Self> {
        let libraries = LIBRARIES.into_iter().fold(StdLib::NONE, |all, it| all | it);
        let lua = Lua::new_with(libraries, LuaOptions::default())?;
        lua.set_memory_limit(MEMORY_LIMIT)?;
        let globals = lua.globals();
        for escape in ["collectgarbage", "loadstring", "require"] {
            globals.raw_remove(escape)?;
        }
        // Luau seeds itself from the clock. It takes 32 bits, so fold the rest in.
        let seed = (seed ^ (seed >> 32)) as i32;
        let randomseed: Function = globals.get::<Table>("math")?.get("randomseed")?;
        randomseed.call::<()>(seed)?;
        lua.sandbox(true)?;

        let budget = Budget::default();
        let interrupts = budget.clone();
        lua.set_interrupt(move |lua| {
            interrupts
                .spend(1)
                .map(|()| VmState::Continue)
                .map_err(|error| api::located(lua, &error))
        });
        let gate = Gate::default();
        Ok(Self {
            api: api::table(&lua, &gate, &budget)?,
            gate,
            budget,
            scripts: Vec::new(),
            lua,
        })
    }

    fn execute(&self, path: &str, source: &str) -> mlua::Result<Script> {
        let environment = api::inheriting(&self.lua, &self.api)?;
        self.lua
            .load(source)
            .set_name(format!("@{path}"))
            .set_mode(ChunkMode::Text)
            .set_environment(environment.clone())
            .exec()?;
        for pair in environment.pairs::<mlua::Value, mlua::Value>() {
            // A misspelled callback would never run, and nothing else would tell the author.
            if let (mlua::Value::String(name), mlua::Value::Function(_)) = pair? {
                let name = name.to_string_lossy();
                if name.starts_with("on_") && !CALLBACKS.contains(&name.as_str()) {
                    return Err(Error::runtime(format!(
                        "nothing calls {name}, the callbacks are {}",
                        CALLBACKS.join(", ")
                    )));
                }
            }
        }
        Ok(Script {
            path: path.to_owned(),
            environment,
        })
    }

    /// Visits every script while the functions in `api` act on `frame`.
    fn with_frame(
        &self,
        frame: Frame,
        mut visit: impl FnMut(&Script) -> mlua::Result<()>,
    ) -> Result<(), ScriptError> {
        self.budget.refill();
        let mut failure = None;
        let result = self.gate.open(&self.lua, frame, || {
            for script in &self.scripts {
                if let Err(error) = visit(script) {
                    failure = Some(located(&script.path, &error));
                    break;
                }
            }
        });
        result.map_err(|error| ScriptError(convert::message(&error)))?;
        failure.map_or(Ok(()), Err)
    }
}

impl Script {
    /// Looks the callback up every time, because a script may replace it while it runs.
    fn call(&self, callback: &str, args: impl IntoLuaMulti) -> mlua::Result<()> {
        match self.environment.raw_get::<Option<Function>>(callback)? {
            Some(function) => function.call(args),
            None => Ok(()),
        }
    }
}

/// Most messages already start with the position. The others at least get the file.
fn located(path: &str, error: &Error) -> ScriptError {
    let message = convert::message(error);
    if message.starts_with(path) {
        ScriptError(message)
    } else {
        ScriptError(format!("{path}: {message}"))
    }
}
