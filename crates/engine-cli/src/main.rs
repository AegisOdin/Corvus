use std::io::{self, BufRead, Write};

use engine_bevy::BevyBackend;
use engine_core::Engine;
use engine_scripting::LuauRuntime;
use mimalloc::MiMalloc;

/// Every run builds a Bevy `App` out of thousands of small allocations. With the allocator of Windows,
/// the threads of a `playtest` spend more time waiting for each other than simulating.
#[global_allocator]
static ALLOCATOR: MiMalloc = MiMalloc;

fn main() -> io::Result<()> {
    let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        write!(output, "{}", engine.respond(&line))?;
        output.flush()?;
    }
    Ok(())
}
