# Architecture

Corvus is a hexagonal workspace. The agent protocol and the domain rules sit in the middle and know
nothing about Bevy. Everything that could be replaced plugs in from the outside.

## Crates

| Crate | Owns | Workspace dependencies |
| --- | --- | --- |
| `engine-protocol` | Commands, responses, diffs, traces, and neutral types such as `Vec3`, `EntityId` and `ComponentValue` | none |
| `engine-core` | Ports (traits) and domain rules: snapshot and rollback, spatial query validation | `engine-protocol` |
| `engine-bevy` | World, physics, rendering and assets on Bevy and avian3d | `engine-core`, `engine-protocol` |
| `engine-scripting` | Luau runtime and hot reload | `engine-core`, `engine-protocol` |
| `engine-cli` | The `corvus` binary: stdio and MCP transports, and the wiring between adapters | all of the above |

`crates/engine-cli/tests/architecture.rs` checks this table against the manifests, and checks that
only `engine-bevy` depends on Bevy, avian3d or wgpu. It reads manifests, so it cannot see a Bevy type
leaking through a public signature. Reviewers watch for that.

## Ports

The traits live in `crates/engine-core/src/ports.rs`, with their contracts in the doc comments.

| Port | Responsibility | Adapter |
| --- | --- | --- |
| `WorldBackend` | Store entities: schema, query, raycast, read, write, spawn, despawn, capture, restore | `engine-bevy` |
| `SimulationRunner` | Advance one 1/60 s step with the held actions and return its events | `engine-bevy` |
| `ScriptRuntime` | Load, reload and run gameplay scripts | `engine-scripting` |
| `AssetStore` | Make asset files available to components | `engine-bevy` |

`WorldBackend` and `SimulationRunner` have a second, tiny implementation in
`crates/engine-core/tests/engine/memory.rs`. Read it first if you plan to write a backend.
`ScriptRuntime` and `AssetStore` have none until phases 4 and 5, so expect their signatures to move.

Ports stay small on purpose. Defaults, type checks, snapshots, diffs, input timing and the frame loop
live in `engine-core::Engine`, so a new backend inherits them.

## Path of a command

1. `engine-cli` reads a JSONL line and parses it into an `engine-protocol` command.
2. `engine-core::Engine` checks it against the schema and the domain rules.
3. An adapter runs it and translates between neutral and native types.
4. `engine-protocol` formats the result as TSV or a diff, and `engine-cli` writes it out.

## Invariants

- **Entity ids belong to the protocol.** An adapter maps `EntityId` to its native handle and never
  sends the handle to an agent.
- **`WorldState` is the whole world.** Snapshots are plain `WorldState` values. Whatever an adapter
  keeps outside it, such as contact caches, is discarded when a run begins.
- **A run depends only on the state, the seed and the inputs.** That is why a playtest repeats exactly
  after a rollback. The step is fixed at 1/60 s and physics is single-threaded. `engine-bevy` builds a
  fresh Bevy `App` for every run and rollback, which takes a few milliseconds. Results still differ
  between operating systems, and between debug and release builds.
- **Snapshots nest.** `rollback` keeps its snapshot and discards later ones. `commit` discards its
  snapshot and later ones. Snapshot ids are never reused.
- **Rendering is optional.** Queries, transactions and simulation work without a GPU.

## Why Luau

Both Luau and Rhai would work behind `ScriptRuntime`. Luau won because models have seen far more Lua
than Rhai, its bytecode VM suits per-frame gameplay code, and it was designed to sandbox untrusted
scripts. The price is a C++ compiler at build time.

## Writing another backend

1. Create `crates/engine-<name>`, depending on `engine-core` and `engine-protocol`.
2. Implement `WorldBackend`, `SimulationRunner` and `AssetStore`.
3. Run the determinism, rollback and end-to-end tests against it. Tests of backend behavior go
   through the ports so that a new adapter can reuse them.
4. Construct the new adapter in `engine-cli`.
5. Add the crate to `architecture.rs` and to the table above.

Nothing in `engine-protocol`, `engine-core` or `engine-scripting` should change. If it has to, a
backend detail leaked through a port, and that is the bug to fix first.

To move to another language, treat the `engine-protocol` golden files as the specification. An
implementation that reproduces them works with existing agents.
