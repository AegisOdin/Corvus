# Corvus

Corvus is an open source, local-first game engine that AI agents operate through a compact text
protocol. Agents build, inspect, edit and playtest a game without a window or a GPU; people open the
same game in a window and play it.

> **Status: phase 4 of 5.** Agents can already build a level from primitives, script its rules in Luau
> and playtest it with real physics over stdin and stdout, and people can play it in a window. MCP is
> still missing. See the [roadmap](#roadmap).

## Vision

- **Few tokens per step.** Queries return only the requested fields as TSV. Every action returns a
  diff, not the world.
- **Playtests in text.** Simulations run headless at a fixed 1/60 s step with a seed and scripted
  inputs, and report collisions, triggers and win or lose conditions as a trace.
- **Cheap mistakes.** An agent takes a snapshot, tries something and rolls back if it broke the game.
- **Fast iteration.** Gameplay lives in Luau scripts that reload without recompiling Rust.
- **Replaceable core.** Bevy sits behind traits, so the engine can change backend without breaking
  the protocol.

## Architecture

Arrows mean "depends on".

```mermaid
flowchart TD
    agent([AI agent]) -. "JSONL over stdio, MCP" .-> cli
    cli["engine-cli<br/>corvus binary"]
    bevy["engine-bevy<br/>Bevy, avian3d"]
    scripting["engine-scripting<br/>Luau"]
    core["engine-core<br/>traits, domain rules"]
    protocol["engine-protocol<br/>JSONL in, TSV and diffs out"]
    cli --> bevy & scripting
    bevy & scripting --> core
    core --> protocol
```

[ARCHITECTURE.md](ARCHITECTURE.md) covers the boundaries and how to write another backend.

## Quick start

You need [rustup](https://rustup.rs), which installs the pinned toolchain, and a C++ compiler for
Luau (Visual Studio Build Tools on Windows, `g++` or `clang` elsewhere). Only [`capture`](#pictures) and
the [window](#playing-in-a-window) need a GPU. From a clone, load the example level:

```sh
cat examples/platformer.jsonl | cargo run --release -p engine-cli
```

`corvus` reads one JSON command per line and answers in TSV. A blank line ends each response. An empty
response means success with nothing to report, and a line that starts with `!` is an error.

## Example session

The example level has a floor (1), a player (2), a crate (3) and a goal (4), and a
[script](examples/platformer.luau) that raises `Reached(Goal)`. The agent makes the crate taller, plays
the level, sees that the player now hits the crate and never reaches the goal, and undoes the change. Then
it compares no jump, an early one and a late one with a single command, and plays the fastest:

```text
> {"cmd":"query","select":["Collider.size","Transform.pos"],"without":["Controller"]}
id	Collider.size	Transform.pos
1	40,1,4	10,-0.5,0
3	1,1,1	6,0.5,0
4	1,2,4	12,1,0

> {"cmd":"snapshot"}
snapshot	1

> {"cmd":"set","id":3,"fields":{"Collider.size":[1,3,1],"Transform.pos":[6,1.5,0]}}
~	3	Collider.size=1,3,1	Transform.pos=6,1.5,0

> {"cmd":"simulate","frames":180,"inputs":[["MoveRight",0,180],["Jump",45,46]],"watch":["Collision","Reached"]}
0	Collision(1,2)
63	Collision(2,3)
119	Collision(1,2)

> {"cmd":"rollback","snapshot":1}
~	2	Transform.pos=0,0.9,0
~	3	Collider.size=1,1,1	Transform.pos=6,0.5,0

> {"cmd":"playtest","frames":180,"inputs":[["MoveRight",0,180]],"watch":["Reached"],"variants":[{},{"inputs":[["Jump",45,46]]},{"inputs":[["Jump",60,61]]}]}
0
1	135:Reached(Goal)
2	142:Reached(Goal)

> {"cmd":"simulate","frames":180,"inputs":[["MoveRight",0,180],["Jump",45,46]],"watch":["Collision","Reached"]}
0	Collision(1,2)
119	Collision(1,2)
135	Reached(Goal)
```

A test replays this session against the real binary, so it always matches the code. The complete format
is in the golden files of [`engine-protocol`](crates/engine-protocol/tests/golden) and
[`engine-core`](crates/engine-core/tests/golden).

## Many playtests at once

`playtest` plays the level once per variant, on all the cores of the machine. Each variant has its own
`seed` and `inputs`, both optional, and also holds the `inputs` that are given once for all of them. Every
run starts from the current world, which stays as it is.

The answer has one line per variant: its index, from 0, and then the watched events as `frame:Event`. Each
line says exactly what `simulate` would report for that variant alone. That includes what scripts print,
watched or not, so take a `print` out of a script before hundreds of runs repeat it. A run that fails ends
its line with `!`, the code and the message, and the others go on. If no run can start, all for the same
reason, such as a mistake in a script, the answer is that one error.

## Built-in components

| Component | Fields |
| --- | --- |
| `Transform` | `pos`; `rot` in degrees, applied as yaw (y), pitch (x), roll (z); `scale` |
| `RigidBody` | `kind`: `dynamic`, `static` or `kinematic`; `vel` in m/s; `spin` in rad/s |
| `Collider` | `shape`: `cuboid`, `sphere` or `capsule`; `size` of its bounding box; `sensor` |
| `Controller` | `speed` and `jump` in m/s. Obeys `MoveLeft`, `MoveRight`, `MoveForward`, `MoveBack`, `Jump` |
| `Model` | `path` of the [glTF file](#models) that pictures show in place of the collider |

A collider without a `RigidBody` is a static obstacle. A sensor lets bodies through and reports
`Trigger(sensor,body)`.

Games add their own with `define`. Fields are typed by their defaults, and a component without fields is
a tag:

```json
{"cmd":"define","component":"Enemy","fields":{"hp":3,"speed":1.5}}
{"cmd":"define","component":"Goal"}
```

## Scripts

`{"cmd":"scripts","paths":["rules.luau"]}` selects the Luau files that hold the rules of the game. Paths
are relative to the directory where `corvus` runs. Every `simulate` and `playtest` reads them again, so an
edit takes effect on the next run without a restart.

```lua
function update(dt, frame)            -- before each physics step; frame starts at 0 in every run
	for _, id in world.query("Enemy", "RigidBody") do
		world.set(id, "RigidBody.vel", vector.create(world.get(id, "Enemy.speed"), 0, 0))
	end
end

function on_collision(a, b) end       -- two solid bodies started touching
function on_trigger(sensor, body) end -- a body entered a sensor
```

| Function | Result |
| --- | --- |
| `world.query(component, ...)` | Ids of the entities that have every component, in order |
| `world.get(id, "Enemy.hp")` | The value, or `nil` if the entity or the component is missing |
| `world.set(id, "Enemy.hp", 2)` | Adds the component if it is missing |
| `world.has(id, component)`, `world.add(id, component)`, `world.remove(id, component)` | |
| `world.spawn({ Transform = { pos = vector.create(0, 5, 0) }, Enemy = {} })` | The new id |
| `world.despawn(id)` | |
| `world.raycast(from, dir, max, ignore)` | Id, distance and point of the nearest solid, or `nil`. The last two are optional: how far to look, and the id of an entity that the ray passes through |
| `held("Jump")` | Whether the input is held in this frame |
| `signal("Reached", "Goal")` | Adds `Reached(Goal)` to the trace of whoever watches `Reached`. Fails with the names of the engine's own events: `Collision`, `Trigger`, `Sound` and `print` |
| `sound("sounds/win.ogg")` | Plays a WAV or Ogg Vorbis file, and adds `Sound(sounds/win.ogg)` to the trace of whoever watches `Sound` |
| `print(...)` | Always added to the trace |

Scripts keep nothing between runs. State that must last, or that another script needs, belongs in a
component, where `query`, `diff` and `rollback` see it too. `math.random` follows the seed of the run.
There is no access to files, the network or the clock, except that setting `Model.path` and calling `sound`
fail if the file is missing or of another kind. A script that fails stops the run on that frame and leaves
the world as it was then.

Only the [window](#playing-in-a-window) makes noise. Watch `Sound` to test that a sound would play, and on
which frame.

Runs repeat exactly as long as scripts avoid memory addresses: do not call `tostring` on a table, and do
not loop with `pairs` over a table that has tables or functions as keys.

## Scenes

`{"cmd":"save","path":"level.scene"}` writes the entities, the defined components and the choice of
scripts to a text file. `{"cmd":"load","path":"level.scene"}` replaces all three with what the file says
and answers with the diff, like `rollback`. Nothing is rounded: a loaded level equals the saved one bit
for bit. This is the example level:

```text
corvus scene 1

script "examples/platformer.luau"

define Goal
define Player

next-id 5

entity 1
  Collider sensor=false shape="cuboid" size=40,1,4
  Transform pos=10,-0.5,0 rot=0,0,0 scale=1,1,1

entity 2
  Collider sensor=false shape="capsule" size=0.6,1.8,0.6
  Controller jump=6.0 speed=5.0
  Player
  RigidBody kind="dynamic" spin=0,0,0 vel=0,0,0
  Transform pos=0,0.9,0 rot=0,0,0 scale=1,1,1

entity 3
  Collider sensor=false shape="cuboid" size=1,1,1
  Transform pos=6,0.5,0 rot=0,0,0 scale=1,1,1

entity 4
  Collider sensor=true shape="cuboid" size=1,2,4
  Goal
  Transform pos=12,1,0 rot=0,0,0 scale=1,1,1
```

The format is made to be read, compared in git and edited by hand:

- Every component has its own line, so a small change gives a small diff. `save` writes all the fields,
  because a default may change later. A field that you leave out takes its default.
- `3` is an int and `3.0` is a float, which matters in `define`. Text goes between double quotes, where
  `\"`, `\\`, `\n`, `\r`, `\t` and `\u0000` stand for what they mean in JSON.
- `next-id` is the id of the next entity to spawn. Raise it when you add entities by hand.
- Blank lines and indentation mean nothing, and `#` starts a comment. The next `save` drops comments.

A file with a mistake is rejected as `path:line: problem`, and everything stays as it was. `save` only
replaces files whose first line is `corvus scene 1`, even if the rest is broken, and a `save` that fails
leaves the previous scene whole.

Snapshots survive a `load`, so a `rollback` brings back the previous entities and defined components. It
never changes the choice of scripts, so select the previous ones again with `scripts`.

## Pictures

`capture` draws the level to a PNG file, as a camera at `from` that looks towards `at` sees it:

```json
{"cmd":"capture","path":"shot.png","from":[6,6,18],"at":[6,1,0]}
{"cmd":"capture","path":"plan.png","from":[6,20,0],"at":[6,0,0],"ortho":12,"size":[960,540]}
```

The answer is one line with the path, the width and the height. The view is in perspective, 45 degrees
high, unless `ortho` asks for an orthographic one of that many meters. `size` is in pixels, up to 4096 a
side, and 640 by 360 by default. The path is relative to the directory where `corvus` runs, and a file
that is already there is replaced. A view from straight above has x to the right and -z at the top.

Every entity with a `Collider` shows as its shape, unless it has a [`Model`](#models). Dynamic and
kinematic bodies have vivid colors, the scenery has dull ones, and sensors are translucent. The color
depends only on the id, so an entity keeps it from one picture to the next.

The first capture of a session starts the GPU, which takes from half a second to several seconds; later
ones take milliseconds. A software driver such as `mesa-vulkan-drivers` on Ubuntu is enough. Without any,
`capture` answers `no_gpu` and everything else works. Captures never change a simulation.

Two pictures of the same world are equal, except where bodies overlap exactly. Which of two sensors with
the same center, or of two surfaces in the same plane, is in front can change after an edit.

## Models

An entity with a `Model` shows a glTF file, with or without a `Collider`:

```json
{"cmd":"set","id":4,"fields":{"Model.path":"models/goal.glb"}}
```

The path is relative to the directory where `corvus` runs. The origin of the file goes to `Transform.pos`,
one unit is one meter and +y is up. Models mean nothing to physics: a tree without a `Collider` stops
nobody, and a model does not take the size of the collider.

Both `.glb` and `.gltf` work, with PNG or JPEG textures of up to 8192 pixels a side. Compressed meshes are
rejected, and the cameras, lights and animations of a file are ignored.

A file that is missing or broken, or that needs another one that is, answers `asset_error` with its path
and the reason, and changes nothing:

```text
> {"cmd":"set","id":4,"fields":{"Model.path":"models/gaol.glb"}}
!	asset_error	models/gaol.glb: does not exist
```

Files are read when a model is assigned, when a scene that shows it is loaded and when a picture is taken,
and at no other time. An edited file shows in the next picture. If it broke in the meantime, or if it has
damage that only drawing it reveals, `capture` answers with the same kind of error.

## Playing in a window

```sh
cargo run --release -p engine-cli -- run --windowed examples/platformer.scene
```

This opens a saved [scene](#scenes) for a person to play, with the same scripts and the same steps of
1/60 s as a headless run. The camera follows the first entity that has a `Controller`.

| Keys | Action |
| --- | --- |
| Left and right arrows, `A` and `D` | `MoveLeft`, `MoveRight` |
| Up and down arrows, `W` and `S` | `MoveForward`, `MoveBack` |
| Space | `Jump` |

`--key F=Fire` gives a key another action, which scripts see with `held("Fire")`. It may appear many times.
Letters and digits stand for themselves, and other keys have the names that browsers use in
[`KeyboardEvent.code`](https://developer.mozilla.org/en-US/docs/Web/API/UI_Events/Keyboard_event_code_values),
such as `Enter` or `ShiftLeft`. `--seed 7` changes the seed, which is 0 otherwise.

Events appear in the terminal as they happen, on stderr. When the game ends, `corvus` writes the commands
that repeat it to stdout, so an agent can study what a person did:

```text
{"cmd":"load","path":"examples/platformer.scene"}
{"cmd":"simulate","frames":259,"seed":0,"inputs":[["Jump",33,40],["MoveRight",4,169]],"watch":["Collision","Trigger","Reached"]}
```

The same build answers them with the same trace, as long as nobody edits the files of the level. A script
that fails ends the game, as it ends a run. So does a sound that cannot be decoded, because it is damaged
or because it is a WAV with a rare codec. A headless run does not notice that.

On Linux the window needs X11 or XWayland, and it is silent unless you install the headers of ALSA
(`libasound2-dev` and `pkg-config` on Debian and Ubuntu) and add `--features alsa` after `engine-cli`.

## Roadmap

| Phase | Scope | Status |
| --- | --- | --- |
| 1 | Workspace, crate boundaries, docs, CI | Done |
| 2 | Protocol, core traits, golden tests | Done |
| 3 | Headless deterministic simulation, physics, queries, diffs, transactions, stdio | Done |
| 4 | Luau scripting with hot reload, custom components, end-to-end platformer test | Done |
| 5 | PNG capture, glTF assets, audio, windowed mode, scene files, MCP server | Next |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Coding agents should start with [AGENTS.md](AGENTS.md).

## License

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at
your option.
