//! The functions that scripts call: `world.*`, `held`, `signal` and `print`.

use std::cell::RefCell;

use engine_core::Frame;
use engine_protocol::{EntityId, Event, Query, Ray, Spawn};
use mlua::{Error, FromLuaMulti, IntoLuaMulti, Lua, MultiValue, Scope, Table, Value, Variadic};

use crate::{
    Budget,
    convert::{Fields, Id, Path, Point, Setting, message, printed},
};

const WORLD: [&str; 9] = [
    "add", "despawn", "get", "has", "query", "raycast", "remove", "set", "spawn",
];

/// Prices of what costs more than a loop iteration. They stop a runaway script after 10,000 spawns
/// or 1,000 events, before it fills the memory or an agent's context.
const SPAWN_COST: u32 = 1_000;
const EVENT_COST: u32 = 10_000;

/// Creates the table behind the globals of every script. [`with_frame`] fills it.
pub(crate) fn table(lua: &Lua) -> mlua::Result<Table> {
    let api = inheriting(lua, &lua.globals())?;
    let world = lua.create_table()?;
    let guide = lua.create_table()?;
    let missing = lua.create_function(|lua, (_, name): (Table, String)| {
        let functions = WORLD.join(", ");
        let error = if WORLD.contains(&name.as_str()) {
            outside_callback(&format!("world.{name}"))
        } else {
            format!("world.{name} does not exist, use one of {functions}")
        };
        Err::<(), _>(located(lua, &Error::runtime(error)))
    })?;
    guide.raw_set("__index", missing)?;
    world.set_metatable(Some(guide))?;
    api.raw_set("world", world)?;
    // This also hides Luau's own `print`, which would write into the middle of a response.
    for name in ["held", "print", "signal"] {
        let refuse = lua.create_function(move |lua, _: MultiValue| {
            let error = Error::runtime(outside_callback(name));
            Err::<(), _>(located(lua, &error))
        })?;
        api.raw_set(name, refuse)?;
    }
    Ok(api)
}

fn outside_callback(function: &str) -> String {
    format!("{function} only works while update, on_collision or on_trigger runs")
}

/// Creates a table that falls back to `parent` for what it does not have.
pub(crate) fn inheriting(lua: &Lua, parent: &Table) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    let metatable = lua.create_table()?;
    metatable.raw_set("__index", parent)?;
    table.set_metatable(Some(metatable))?;
    Ok(table)
}

/// Runs `body` while the functions in `api` act on `frame`.
pub(crate) fn with_frame(
    lua: &Lua,
    api: &Table,
    budget: &Budget,
    frame: Frame,
    body: impl FnOnce(),
) -> mlua::Result<()> {
    let frame = RefCell::new(frame);
    let frame = &frame;
    let world: Table = api.raw_get("world")?;
    lua.scope(|scope| {
        bind(scope, &world, "add", |_, (Id(id), name): (Id, String)| {
            let mut frame = frame.borrow_mut();
            let set = frame.world.set(id, &[name], &[], &Default::default());
            set.map_err(Error::runtime)
        })?;
        bind(scope, &world, "despawn", |_, Id(id): Id| {
            frame.borrow_mut().world.despawn(id).map_err(Error::runtime)
        })?;
        bind(
            scope,
            &world,
            "get",
            |_, (Id(id), Path(path)): (Id, Path)| {
                let value = frame.borrow().world.get(id, &path);
                Ok(value.map_err(Error::runtime)?.map(Setting))
            },
        )?;
        bind(scope, &world, "has", |_, (Id(id), name): (Id, String)| {
            let has = frame.borrow().world.has(id, &name);
            has.map_err(Error::runtime)
        })?;
        bind(scope, &world, "query", |_, with: Variadic<String>| {
            let query = Query {
                select: Vec::new(),
                with: with.to_vec(),
                without: Vec::new(),
                near: None,
                in_aabb: None,
            };
            let rows = frame.borrow().world.query(&query);
            let rows = rows.map_err(Error::runtime)?;
            Ok(rows.into_iter().map(|row| row.id.0).collect::<Vec<_>>())
        })?;
        bind(
            scope,
            &world,
            "raycast",
            |_, (Point(from), Point(dir), max, ignore): (Point, Point, Option<f32>, Option<Id>)| {
                let ray = Ray {
                    from,
                    dir,
                    max,
                    ignore: ignore.map(|Id(id)| id),
                };
                let hit = frame.borrow().world.raycast(&ray);
                let hit = hit.map_err(Error::runtime)?;
                Ok(hit.map_or((None, None, None), |hit| {
                    (Some(hit.id.0), Some(hit.distance), Some(Point(hit.point)))
                }))
            },
        )?;
        bind(
            scope,
            &world,
            "remove",
            |_, (Id(id), name): (Id, String)| {
                let mut frame = frame.borrow_mut();
                let set = frame.world.set(id, &[], &[name], &Default::default());
                set.map_err(Error::runtime)
            },
        )?;
        bind(
            scope,
            &world,
            "set",
            |_, (Id(id), Path(path), Setting(value)): (Id, Path, Setting)| {
                let mut frame = frame.borrow_mut();
                let set = frame.world.set(id, &[], &[], &[(path, value)].into());
                set.map_err(Error::runtime)
            },
        )?;
        bind(scope, &world, "spawn", |_, components: Option<Fields>| {
            budget.spend(SPAWN_COST)?;
            let Fields { add, fields } = components.unwrap_or_default();
            let id = frame.borrow_mut().world.spawn(&Spawn { add, fields });
            let EntityId(id) = id.map_err(Error::runtime)?;
            Ok(id)
        })?;
        bind(scope, api, "held", |_, action: String| {
            Ok(frame.borrow().held.contains(action.as_str()))
        })?;
        bind(
            scope,
            api,
            "signal",
            |_, (name, argument): (String, Option<String>)| {
                budget.spend(EVENT_COST)?;
                let argument = argument.unwrap_or_default();
                let event = Event::Signal { name, argument };
                frame.borrow_mut().events.push(event);
                Ok(())
            },
        )?;
        bind(scope, api, "print", |_, values: Variadic<Value>| {
            budget.spend(EVENT_COST)?;
            let values: Vec<_> = values.iter().map(printed).collect();
            let event = Event::Print(values.join(" "));
            frame.borrow_mut().events.push(event);
            Ok(())
        })?;
        body();
        Ok(())
    })
}

fn bind<'scope, 'env, A: FromLuaMulti, R: IntoLuaMulti>(
    scope: &'scope Scope<'scope, 'env>,
    table: &Table,
    name: &str,
    function: impl Fn(&Lua, A) -> mlua::Result<R> + 'scope,
) -> mlua::Result<()> {
    let function = scope.create_function(move |lua, args: MultiValue| {
        A::from_lua_multi(args, lua)
            .and_then(|args| function(lua, args))
            .map_err(|error| located(lua, &error))
    })?;
    table.raw_set(name, function)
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
