# Agent guide

Game engine operated by AI agents. Hexagonal Rust workspace; read `ARCHITECTURE.md` before moving
code between crates. The current phase is in the `README.md` roadmap.

## Verify

A task is done only when all three pass:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

A claim about speed needs `cargo bench --bench speed` before and after. See `CONTRIBUTING.md`.

## Architecture rules

- Only `engine-bevy` depends on `bevy*`, `avian3d` or `wgpu`.
- `engine-bevy` exposes no Bevy type in its public API, re-exports included. No test catches this.
- `engine-bevy` and `engine-scripting` never depend on each other. `engine-cli` wires them together.
- To change a crate edge, update `crates/engine-cli/tests/architecture.rs` and `ARCHITECTURE.md` in
  the same change.

## Code rules

- No trait, factory or wrapper without two real implementations. The `engine-core` ports are the
  only exception.
- No `unwrap` or `expect` outside tests. Libraries return typed errors built with `thiserror`.
- Comments explain a non-obvious why. Never restate the code.
- No dead code, empty `TODO`s or dependencies added ahead of use.
- One vertical slice per change, with its test.

## Known traps

- Keep `default-features = false` on `bevy` and `avian3d`. The avian3d defaults enable the renderer
  and parallel solving.
- Pictures need no bevy features but `bevy_pbr`, `bevy_gltf`, `jpeg` and `png`. Others add shaders, and the
  first capture waits for all of them. Never add `multi_threaded`: it would reach the simulation too.
- Bevy can only spawn a glTF scene with `serialize` and `reflect_auto_register`, which slow down every
  `App`, and there is a new one for each run. `stage.rs` copies the nodes by itself.
- The `gltf` crate and `bevy_gltf` panic on some broken files. `models.rs` must reject those it can before
  anything asks for them; bevy catches what is left while it loads. Nothing catches a stack overflow or
  an allocation that fails, so `models.rs` also limits the depth of the nodes and the size of accessors.
- Render plugins belong in the `App` of `stage.rs`, never in the one that simulates. Windows add
  `bevy_winit` and `x11` to the features, and no cost to a run.
- bevy panics when it finds no GPU, so `stage.rs` looks for one first. To test without a GPU, run
  `corvus` with `WGPU_BACKEND=gl`, which is not compiled in.
- Turning off bevy's GPU preprocessing by halves, such as with `use_gpu_instance_buffer_builder: false`,
  makes opaque bodies vanish without an error. Look at a picture after you touch the render setup.
- `bevy_audio` panics on a sound that it cannot decode, so `speakers.rs` uses rodio directly. Its decoder,
  symphonia, still panics on some damaged files. Decode under `catch_unwind`, never in the audio thread.
- On Linux rodio links ALSA, and a binary that links it does not start on a server without it. Hence the
  feature `alsa`, and `silence.rs` without it. Only CI builds both, so look at its lint job.
- Pixels differ between GPUs. Tests compare pixels of one run, never with a committed picture.
- Simulations repeat bit for bit within one build. The same avian3d run differs between Windows and
  Linux, and between debug and release, even with `enhanced-determinism`. Compare two runs in one
  test; never commit golden positions.
- Euler angles do not survive a trip through a quaternion. Anything that writes `Transform.rotation`
  in `engine-bevy` must keep the `Euler` cache right, or rollbacks stop being exact.
- `simulation::step` runs only `FixedPostUpdate` and Avian's schedules inside it. Simulation entities
  have no parents and `GlobalTransform` is not kept up to date. Spawns and edits must write `Position`
  and `Rotation` alongside `Transform`.
- avian3d search trees and contacts only catch up during a step. Code that runs before the first one,
  such as `raycast`, must work from `Transform` and `Collider` directly.
- Extreme bodies can overflow avian3d even when each value is within bounds. `simulation::step` turns
  that into a `physics_error`. Dependencies run without debug assertions, which would panic first.
- `restore` gets worlds from scene files, which nobody checked against the backend. It must reject sizes
  out of bounds, because they make avian3d panic, yet accept a body that fell out of bounds in a run.
- `simulation::app` leaves out avian3d plugins, and their components do nothing without an error. A
  `ConstantForce` or a joint needs its plugin back.
- Keep avian3d's six substeps. Four take a quarter off the time of a pile, but big crates on small
  ones fall over, and so do most tall brick walls, which even six do not always hold. A shorter
  `TimeToSleep` or a higher `SleepThreshold` freezes more bodies that should still tip, slide or
  ride a slow platform, and saves only a few percent.
- avian3d wakes a sleeping body when that body is edited, not when the ground below it is. Edits of a
  live body go through `components::Live`, which wakes the neighbors.
- `World::set` has two paths, `write` and the faster `write_field`. A rule added to one belongs in both.
- `corvus` uses mimalloc, because the threads of a `playtest` queue up in the allocator of Windows. Its C
  code does not build from Git Bash if the variable `CL` holds a flag like `/utf-8`, which Git Bash turns
  into a path. `export MSYS2_ENV_CONV_EXCL=CL` prevents that.
- Luau must stay repeatable: no clock, no addresses in output, and work counted instead of timed.
- Nothing may reach stdout except responses. Luau's own `print` writes there, so `api.rs` hides it.
- `serde_json::Value` keeps the last of two fields with the same name, and rejects or changes some numbers.
  So `mcp.rs` hands over each command as the client wrote it, and `Command::parse` is the only one to
  judge it.
- The MCP tool `help` shows sections of `README.md`, which `mcp.rs` finds by their headings. Whoever
  reads them there has no repository, so say in the text what a command or a function needs.
- Making a function in `Lua::scope` takes over half a microsecond, and it dies with the scope. So the
  functions that scripts call last as long as the VM, and reach the frame through `Gate` in `api.rs`.
- Golden files are the protocol's specification. When output changes, read the new output before you
  update a golden file, and say in the change why the contract moved.
- `diff` skips values that print the same, so an empty diff does not prove two worlds are equal.
  Compare `WorldState` values for that.
- serde ignores `deny_unknown_fields` on unit variants. A command without fields is `Name {}`.
- `allow-unwrap-in-tests` covers `#[test]` functions and `#[cfg(test)]` modules only. Files in
  `tests/` that have helper functions need `#![allow(clippy::unwrap_used)]`.
