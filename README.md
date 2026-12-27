# Corvus

Corvus is an open source, local-first game engine that AI agents operate through a compact text
protocol. Agents build, inspect, edit and playtest a game without a window or a GPU; people open the
same game in a window and play it.

> **Status: phase 2 of 5.** The protocol and the domain rules work and are tested against an
> in-memory world. The Bevy backend does not exist yet, so `corvus` is still an empty binary. See the
> [roadmap](#roadmap).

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
Luau (Visual Studio Build Tools on Windows, `g++` or `clang` elsewhere). From a clone:

```sh
cargo test --workspace
```

## Example session

A level has a player (1), a crate at x = 6 (2) and a goal at x = 10 (3). The agent moves the crate,
plays the level, sees that the scripted jump now ends in a collision, and undoes the change:

```text
> {"cmd":"query","select":["Transform.pos"],"with":["Crate"]}
id	Transform.pos
2	6,0,0

> {"cmd":"snapshot"}
snapshot	1

> {"cmd":"set","id":2,"fields":{"Transform.pos":[8,0,0]}}
~	2	Transform.pos=8,0,0

> {"cmd":"simulate","frames":180,"inputs":[["MoveRight",0,180],["Jump",40,41]],"watch":["Collision","Reached"]}
75	Collision(1,2)

> {"cmd":"rollback","snapshot":1}
~	1	Transform.pos=0,0,0
~	2	Transform.pos=6,0,0

> {"cmd":"simulate","frames":180,"inputs":[["MoveRight",0,180],["Jump",40,41]],"watch":["Collision","Reached"]}
99	Reached(Goal)
```

A test replays this session against the in-memory world, so it always matches the code. A blank line
ends each response, and an empty response means success with nothing to report. The complete format is
in the golden files of [`engine-protocol`](crates/engine-protocol/tests/golden) and
[`engine-core`](crates/engine-core/tests/golden).

## Roadmap

| Phase | Scope | Status |
| --- | --- | --- |
| 1 | Workspace, crate boundaries, docs, CI | Done |
| 2 | Protocol, core traits, golden tests | Done |
| 3 | Headless deterministic simulation, physics, queries, diffs, transactions | Next |
| 4 | Luau scripting with hot reload, end-to-end platformer test | Planned |
| 5 | PNG capture, glTF assets, audio, windowed mode | Planned |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Coding agents should start with [AGENTS.md](AGENTS.md).

## License

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at
your option.
