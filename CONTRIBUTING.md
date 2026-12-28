# Contributing

Bug reports, fixes and focused features are welcome. Open an issue before starting anything that
adds a crate, a port or a protocol command, so that we agree on the design first.

## Setup

Follow the [quick start](README.md#quick-start). CI runs these commands on every pull request, so run
them before you push:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Speed

```sh
cargo bench --bench speed
```

This prints the µs per frame and the multiple of real time for five fixed levels. Add `-- crates` to run
only the levels whose name contains `crates`. The numbers depend on the machine and on what else it is
doing, so compare two builds on the same idle machine, alternate between them, and quote the range along
with the median. CI only checks that the levels still run.

## Pull requests

- **Keep them small.** One pull request delivers one working behavior from end to end, with the test
  that proves it. Split refactors from behavior changes.
- **Explain why.** Describe the problem and how you checked the result. The diff shows the rest.
- **Treat protocol output as public API.** If a golden test changes, say why and what happens to
  existing agents.
- **Respect the crate boundaries** in [ARCHITECTURE.md](ARCHITECTURE.md).

## Code standards

These apply equally to code written by people and by AI. You are responsible for everything you
submit, including what a tool wrote for you.

- **No speculative abstraction.** Add a trait or a generic layer when a second real implementation
  exists. The ports in `engine-core` are the only exception.
- **No dead code.** Leave out unused functions, empty `TODO`s and dependencies nothing uses yet.
- **Comments say why.** Keep them for invariants and surprising decisions.
- **No panics as error handling.** `unwrap` and `expect` are for tests. Libraries return typed errors
  built with `thiserror`.

If you find a trap that would catch the next person, add a line to [AGENTS.md](AGENTS.md).

## License

Unless you state otherwise, any contribution you intentionally submit for inclusion in this project,
as defined in the Apache-2.0 license, is dual licensed as MIT or Apache-2.0, without any additional
terms or conditions.
