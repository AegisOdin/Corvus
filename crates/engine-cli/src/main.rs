use std::io::{self, BufRead, Write};

use engine_bevy::BevyBackend;
use engine_core::Engine;
use engine_scripting::LuauRuntime;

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
