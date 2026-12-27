# Corvus

Corvus is an open source, local-first game engine that AI agents operate through a compact text
protocol. Agents build, inspect, edit and playtest a game without a window or a GPU; people open the
same game in a window and play it.

> **Status: phase 1 of 5.** The workspace, crate boundaries and CI are in place. The engine does not
> run yet, and `corvus` is an empty binary. See the [roadmap](#roadmap).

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

This is the design target, not working output. Phase 2 fixes the exact format with golden tests.

An agent moves a crate, playtests the level, sees that the player no longer reaches the goal, and
undoes the change:

```text
> {"cmd":"query","select":["Transform.pos"],"with":["Crate"]}
id	Transform.pos
7	6.00,0.50,0.00

> {"cmd":"snapshot"}
snapshot	1

> {"cmd":"set","id":7,"Transform.pos":[4,0.5,0]}
~	7	Transform.pos	4.00,0.50,0.00

> {"cmd":"simulate","frames":180,"seed":1,"inputs":[[0,"MoveRight"],[60,"Jump"]],"watch":["Collision","Reached"]}
frame	event
48	Collision(3,7)

> {"cmd":"rollback","snapshot":1}
~	7	Transform.pos	6.00,0.50,0.00
```

## Roadmap

| Phase | Scope | Status |
| --- | --- | --- |
| 1 | Workspace, crate boundaries, docs, CI | Done |
| 2 | Protocol, core traits, golden tests | Next |
| 3 | Headless deterministic simulation, physics, queries, diffs, transactions | Planned |
| 4 | Luau scripting with hot reload, end-to-end platformer test | Planned |
| 5 | PNG capture, glTF assets, audio, windowed mode | Planned |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Coding agents should start with [AGENTS.md](AGENTS.md).

## License

Licensed under either the [Apache License 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at
your option.
