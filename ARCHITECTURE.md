# Architecture

Corvus is a hexagonal workspace. The agent protocol and the domain rules sit in the middle and know
nothing about Bevy. Everything that could be replaced plugs in from the outside.

## Crates

| Crate | Owns | Workspace dependencies |
| --- | --- | --- |
| `engine-protocol` | Commands, responses, diffs, traces, and neutral types such as `Vec3`, `EntityId` and `ComponentValue` | none |
| `engine-core` | Ports (traits) and domain rules: snapshot and rollback, gameplay components, validation, scene files | `engine-protocol` |
| `engine-bevy` | World, physics, rendering, assets and the window on Bevy and avian3d | `engine-core`, `engine-protocol` |
| `engine-scripting` | Luau runtime, sandbox and the functions scripts call | `engine-core`, `engine-protocol` |
| `engine-cli` | The `corvus` binary: stdio and MCP transports, `corvus run`, and the wiring between adapters | all of the above |

`crates/engine-cli/tests/architecture.rs` checks this table against the manifests, and checks that
only `engine-bevy` depends on Bevy, avian3d or wgpu. It reads manifests, so it cannot see a Bevy type
leaking through a public signature. Reviewers watch for that.

## Ports

The traits live in `crates/engine-core/src/ports.rs`, with their contracts in the doc comments.

| Port | Responsibility | Adapter |
| --- | --- | --- |
| `WorldBackend` | Store entities: schema, query, raycast, read, write, spawn, despawn, capture, restore | `engine-bevy` |
| `SimulationRunner` | Start a run from a `WorldState`, advance one 1/60 s step with the held actions and return its events | `engine-bevy` |
| `ScriptRuntime` | Read gameplay scripts, restart them for each run, call them around each step | `engine-scripting` |
| `Renderer` | Draw a `WorldState` to a PNG file | `engine-bevy` |
| `AssetStore` | Tell whether the files that components and scripts name can be used | `engine-bevy` |

All but `ScriptRuntime` have a second, tiny implementation in `crates/engine-core/tests/engine/memory.rs`,
which can draw nothing and says so. Read it first if you plan to write a backend. `ScriptRuntime` has one
for `()`, an engine without scripts.

Ports stay small on purpose. Defaults, type checks, snapshots, diffs, scene files, input timing and the
frame loop live in `engine-core`, so a new backend inherits them. Scripts reach entities only through
`engine-core::World`, the same checks that commands go through.

## A frame

1. Scripts run `update`, with the actions held in this frame.
2. The backend advances the physics by 1/60 s and returns the contacts that started.
3. Scripts run `on_collision` and `on_trigger` for those contacts.

## Path of a command

1. `engine-cli` takes a command from a JSONL line, or from a call of the MCP tool `run`, and hands its
   text to `engine-core::Engine`, which parses it into an `engine-protocol` command.
2. `Engine` checks it against the schema and the domain rules.
3. An adapter runs it and translates between neutral and native types.
4. `engine-protocol` formats the result as TSV or a diff, and `engine-cli` writes it out.

## Invariants

- **Entity ids belong to the protocol.** An adapter maps `EntityId` to its native handle and never
  sends the handle to an agent.
- **`WorldState` is the whole world.** Snapshots are plain `WorldState` values. Whatever an adapter
  keeps outside it, such as contact caches, is discarded when a run begins.
- **A scene file is a `WorldState`, the defined components and the script paths.** Going through text
  loses no bit, and loading replaces the three together or not at all. People edit these files, so
  `restore` checks values as strictly as `spawn`, except for those that a run may have produced.
- **A run depends only on the state, the scripts, the seed and the inputs.** That is why a playtest
  repeats exactly after a rollback. The step is fixed at 1/60 s and physics is single-threaded.
  `engine-bevy` builds a fresh Bevy `App` for every run and rollback, which takes a few milliseconds.
  Results still differ between operating systems, and between debug and release builds.
- **Runs do not share anything.** `playtest` plays its variants on several threads. Each thread makes
  its own backend and script runtime with `Default`, because neither can move between threads, and
  `begin` clears them for the next variant. All variants get the same `WorldState` and the same text
  of the scripts. The answer therefore does not depend on how many threads there are or on who plays
  what.
- **Scripts own no state.** Every run starts them in a fresh Luau VM. What must survive lives in
  components, so snapshots and rollbacks cover it.
- **Edits during a run are surgical.** `write` changes a live body in place when it can. Only a change of
  shape, size or kind rebuilds it, and then its contacts are reported again. `write_field` is a faster
  way to change one value, with the same result.
- **Snapshots nest.** `rollback` keeps its snapshot and discards later ones. `commit` discards its
  snapshot and later ones. Snapshot ids are never reused. A snapshot holds the world and the defined
  components, but not the choice of scripts, because loading those can fail and a rollback must not.
- **MCP is a transport, not a second API.** It passes on the same commands and the same text. A new
  command needs its name in `mcp.rs` and an example in the README, whose sections are what `help` shows.
  Tests notice when either is missing.
- **Rendering is optional.** Queries, transactions and simulation work without a GPU. Nothing looks for
  one before the first `capture`.
- **Rendering cannot reach the simulation.** `Renderer` gets a copy of the world. `engine-bevy` draws it
  in a second `App`, kept from one capture to the next, and the `App` that simulates has no render plugin.
- **A game in a window is a run like any other.** `engine-core::Session` plays one frame at a time with the
  same code as `simulate`, and remembers which actions were held. The window lives in `engine-bevy`, but it
  only calls a function with those actions 60 times per second and shows the world that comes back. How
  fast the machine draws decides when a step happens, never what happens in it.
- **Only assignments, `load`, pictures and windows read assets.** `World` asks `AssetStore` when a
  command or a script assigns `Model.path`, and `load` asks for every model of a scene. Whatever else
  touches the entity, a run and a rollback included, handles the path as text. A run therefore
  depends on a file only if one of its scripts assigns it, and then only on whether it is good.
- **Nothing decodes a mesh before a picture needs it.** To check a model, `engine-bevy` packs it into one
  GLB in memory with all the files it refers to, which finds what is missing or does not fit. It reads
  no more of the content than the indices of the triangles and the headers of the images. A capture does
  the same and gives Bevy those very bytes, unless they are the ones that it already decoded.

## Why Luau

Both Luau and Rhai would work behind `ScriptRuntime`. Luau won because models have seen far more Lua
than Rhai, its bytecode VM suits per-frame gameplay code, and it was designed to sandbox untrusted
scripts. The price is a C++ compiler at build time.

## Writing another backend

1. Create `crates/engine-<name>`, depending on `engine-core` and `engine-protocol`.
2. Implement `WorldBackend`, `SimulationRunner`, `Renderer` and `AssetStore`.
3. Run the determinism, rollback and end-to-end tests against it. Tests of backend behavior go
   through the ports so that a new adapter can reuse them.
4. Construct the new adapter in `engine-cli`.
5. Add the crate to `architecture.rs` and to the table above.

Nothing in `engine-protocol`, `engine-core` or `engine-scripting` should change. If it has to, a
backend detail leaked through a port, and that is the bug to fix first.

To move to another language, treat the `engine-protocol` golden files as the specification. An
implementation that reproduces them works with existing agents.
