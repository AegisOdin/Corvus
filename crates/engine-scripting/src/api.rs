//! The functions that scripts call: `world.*`, `held`, `signal`, `sound` and `print`.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use engine_core::Frame;
use engine_protocol::{EntityId, Event, Query, Ray, Spawn};
use mlua::{Error, FromLuaMulti, Function, IntoLuaMulti, Lua, Table, Value, Variadic};

use crate::{
    Budget,
    convert::{Arg, Fields, Id, Path, Point, Setting, message, printed},
};

const WORLD: [&str; 9] = [
    "add", "despawn", "get", "has", "query", "raycast", "remove", "set", "spawn",
];

/// Prices of what costs more than a loop iteration. They stop a runaway script after 10,000 spawns
/// or 1,000 events, before it fills the memory or an agent's context.
const SPAWN_COST: u32 = 1_000;
const EVENT_COST: u32 = 10_000;

/// Lets functions that last as long as the VM act on a frame, which they cannot borrow. A function
/// made in `Lua::scope` can, but making one takes as long as ten calls. So there is only one per
/// callback round, and the others hand it their work.
#[derive(Clone, Default)]
pub(crate) struct Gate(Rc<GateState>);

#[derive(Default)]
struct GateState {
    /// Runs `work` on the frame. Absent while no callback runs.
    enter: RefCell<Option<Function>>,
    work: Cell<Option<Rc<Work>>>,
}

type Work = dyn Fn(&mut Frame);

type RayArgs = (Arg<Point>, Arg<Point>, Arg<Option<f32>>, Arg<Option<Id>>);

impl Gate {
    /// Runs `body` while the functions of [`table`] act on `frame`.
    pub fn open(&self, lua: &Lua, mut frame: Frame, body: impl FnOnce()) -> mlua::Result<()> {
        let Self(state) = self;
        lua.scope(|scope| {
            let enter = scope.create_function_mut(|_, ()| {
                if let Some(work) = state.work.take() {
                    work(&mut frame);
                }
                Ok(())
            })?;
            state.enter.replace(Some(enter));
            body();
            state.enter.take();
            Ok(())
        })
    }

    /// Does nothing while no callback runs.
    fn run(&self, work: &Rc<Work>) -> mlua::Result<()> {
        let Self(state) = self;
        match &*state.enter.borrow() {
            Some(enter) => {
                state.work.set(Some(work.clone()));
                enter.call(())
            }
            None => Ok(()),
        }
    }
}

/// Creates the table behind the globals of every script.
pub(crate) fn table(lua: &Lua, gate: &Gate, budget: &Budget) -> mlua::Result<Table> {
    let api = inheriting(lua, &lua.globals())?;
    let world = lua.create_table()?;
    let guide = lua.create_table()?;
    let missing = lua.create_function(|lua, (_, name): (Table, String)| {
        let functions = WORLD.join(", ");
        let error = format!("world.{name} does not exist, use one of {functions}");
        Err::<(), _>(located(lua, &Error::runtime(error)))
    })?;
    guide.raw_set("__index", missing)?;
    guide.set_readonly(true);
    world.set_metatable(Some(guide))?;
    bind(
        lua,
        gate,
        &world,
        "world.add",
        |frame, (id, name): (Arg<Id>, Arg<String>)| {
            let (Id(id), name) = (id.0?, name.0?);
            let set = frame.world.set(id, &[name], &[], &Default::default());
            set.map_err(Error::runtime)
        },
    )?;
    bind(lua, gate, &world, "world.despawn", |frame, id: Arg<Id>| {
        let Id(id) = id.0?;
        frame.world.despawn(id).map_err(Error::runtime)
    })?;
    bind(
        lua,
        gate,
        &world,
        "world.get",
        |frame, (id, path): (Arg<Id>, Arg<Path>)| {
            let (Id(id), Path(path)) = (id.0?, path.0?);
            let value = frame.world.get(id, &path).map_err(Error::runtime)?;
            Ok(value.map(Setting))
        },
    )?;
    bind(
        lua,
        gate,
        &world,
        "world.has",
        |frame, (id, name): (Arg<Id>, Arg<String>)| {
            let (Id(id), name) = (id.0?, name.0?);
            frame.world.has(id, &name).map_err(Error::runtime)
        },
    )?;
    bind(
        lua,
        gate,
        &world,
        "world.query",
        |frame, with: Variadic<Arg<String>>| {
            let query = Query {
                select: Vec::new(),
                with: with
                    .into_iter()
                    .map(|it| it.0)
                    .collect::<mlua::Result<_>>()?,
                without: Vec::new(),
                near: None,
                in_aabb: None,
            };
            let rows = frame.world.query(&query).map_err(Error::runtime)?;
            Ok(rows.into_iter().map(|row| row.id.0).collect::<Vec<_>>())
        },
    )?;
    bind(
        lua,
        gate,
        &world,
        "world.raycast",
        |frame, (from, dir, max, ignore): RayArgs| {
            let ray = Ray {
                from: from.0?.0,
                dir: dir.0?.0,
                max: max.0?,
                ignore: ignore.0?.map(|Id(id)| id),
            };
            let hit = frame.world.raycast(&ray).map_err(Error::runtime)?;
            Ok(hit.map_or((None, None, None), |hit| {
                (Some(hit.id.0), Some(hit.distance), Some(Point(hit.point)))
            }))
        },
    )?;
    bind(
        lua,
        gate,
        &world,
        "world.remove",
        |frame, (id, name): (Arg<Id>, Arg<String>)| {
            let (Id(id), name) = (id.0?, name.0?);
            let set = frame.world.set(id, &[], &[name], &Default::default());
            set.map_err(Error::runtime)
        },
    )?;
    bind(
        lua,
        gate,
        &world,
        "world.set",
        |frame, (id, path, value): (Arg<Id>, Arg<Path>, Arg<Setting>)| {
            let (Id(id), Path(path), Setting(value)) = (id.0?, path.0?, value.0?);
            let set = frame.world.set(id, &[], &[], &[(path, value)].into());
            set.map_err(Error::runtime)
        },
    )?;
    let spawns = budget.clone();
    bind(
        lua,
        gate,
        &world,
        "world.spawn",
        move |frame, components: Arg<Option<Fields>>| {
            let Fields { add, fields } = components.0?.unwrap_or_default();
            spawns.spend(SPAWN_COST)?;
            let id = frame.world.spawn(&Spawn { add, fields });
            let EntityId(id) = id.map_err(Error::runtime)?;
            Ok(id)
        },
    )?;
    bind(lua, gate, &api, "held", |frame, action: Arg<String>| {
        Ok(frame.held.contains(action.0?.as_str()))
    })?;
    let signals = budget.clone();
    bind(
        lua,
        gate,
        &api,
        "signal",
        move |frame, (name, argument): (Arg<String>, Arg<Option<String>>)| {
            let (name, argument) = (name.0?, argument.0?.unwrap_or_default());
            signals.spend(EVENT_COST)?;
            if Event::RESERVED.contains(&name.as_str()) {
                return Err(Error::runtime(format!(
                    "{name} is an event of the engine, give the signal a name other than {}",
                    Event::RESERVED.join(", ")
                )));
            }
            frame.events.push(Event::Signal { name, argument });
            Ok(())
        },
    )?;
    let sounds = budget.clone();
    bind(lua, gate, &api, "sound", move |frame, path: Arg<String>| {
        let path = path.0?;
        sounds.spend(EVENT_COST)?;
        frame.world.check_sound(&path).map_err(Error::runtime)?;
        frame.events.push(Event::Sound(path));
        Ok(())
    })?;
    let prints = budget.clone();
    // This also hides Luau's own `print`, which would write into the middle of a response.
    bind(
        lua,
        gate,
        &api,
        "print",
        move |frame, values: Variadic<Value>| {
            prints.spend(EVENT_COST)?;
            let values: Vec<_> = values.iter().map(printed).collect();
            frame.events.push(Event::Print(values.join(" ")));
            Ok(())
        },
    )?;
    // All scripts share these, so none may replace a function for the others. Their metatables are
    // read-only for the same reason.
    world.set_readonly(true);
    api.raw_set("world", world)?;
    api.set_readonly(true);
    Ok(api)
}

/// Creates a table that falls back to `parent` for what it does not have.
pub(crate) fn inheriting(lua: &Lua, parent: &Table) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    metatable.raw_set("__index", parent)?;
    metatable.set_readonly(true);
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Adds a function that only works while a callback runs.
fn bind<A: FromLuaMulti + 'static, R: IntoLuaMulti + 'static>(
    lua: &Lua,
    gate: &Gate,
    table: &Table,
    name: &'static str,
    function: impl Fn(&mut Frame, A) -> mlua::Result<R> + 'static,
) -> mlua::Result<()> {
    let slots = Rc::new((Cell::new(None), Cell::new(None)));
    let work: Rc<Work> = Rc::new({
        let slots = slots.clone();
        move |frame| {
            let (args, result) = &*slots;
            result.set(args.take().map(|args| function(frame, args)));
        }
    });
    let gate = gate.clone();
    let call = lua.create_function(move |lua, values: A| {
        let (args, result) = &*slots;
        args.set(Some(values));
        let done = gate.run(&work).and_then(|()| match result.take() {
            Some(result) => result,
            None => Err(Error::runtime(format!(
                "{name} only works while update, on_collision or on_trigger runs"
            ))),
        });
        done.map_err(|error| located(lua, &error))
    })?;
    table.raw_set(name.trim_start_matches("world."), call)
}

/// Adds the line that is running, which mlua leaves out of errors raised by Rust.
pub(crate) fn located(lua: &Lua, error: &Error) -> Error {
    let position = (0..3).find_map(|level| {
        lua.inspect_stack(level, |frame| {
            let line = frame.current_line()?;
            Some(format!("{}:{line}: ", frame.source().short_src?))
        })?
    });
    Error::runtime(position.unwrap_or_default() + &message(error))
}
