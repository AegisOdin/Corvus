mod mcp;
mod play;

use std::{
    env,
    error::Error,
    io::{self, BufRead, Write},
    process::ExitCode,
};

use engine_bevy::BevyBackend;
use engine_core::Engine;
use engine_protocol::{Failure, Response};
use engine_scripting::LuauRuntime;
use mimalloc::MiMalloc;

/// Every run builds a Bevy `App` out of thousands of small allocations. With the allocator of Windows,
/// the threads of a `playtest` spend more time waiting for each other than simulating.
#[global_allocator]
static ALLOCATOR: MiMalloc = MiMalloc;

const USAGE: &str = "\
usage: corvus
           answers the commands that come in through stdin
       corvus mcp
           serves the same commands to an MCP client over stdin and stdout
       corvus run --windowed [--seed NUMBER] [--key KEY=ACTION]... SCENE
           opens a saved level in a window";

type Corvus = Engine<BevyBackend, LuauRuntime>;

fn main() -> ExitCode {
    // `args` would panic on one that is not Unicode.
    let arguments = env::args_os().skip(1);
    let arguments: Vec<_> = arguments
        .map(|it| it.to_string_lossy().into_owned())
        .collect();
    let result: Result<(), Box<dyn Error>> = match &arguments[..] {
        [] => talk(corvus()).map_err(Into::into),
        [command] if command == "mcp" => mcp::serve(corvus()).map_err(Into::into),
        [command, options @ ..] if command == "run" => match play::Options::parse(options) {
            Ok(options) => play::run(options),
            Err(problem) => return misused(&problem),
        },
        _ => return misused(&format!("unknown arguments: {}", arguments.join(" "))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn misused(problem: &str) -> ExitCode {
    eprintln!("{problem}\n{USAGE}");
    ExitCode::from(2)
}

fn corvus() -> Corvus {
    Engine::new(BevyBackend::default(), LuauRuntime::default())
}

fn talk(mut corvus: Corvus) -> io::Result<()> {
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().split(b'\n') {
        let response = match str::from_utf8(&line?) {
            Ok(line) if line.trim().is_empty() => continue,
            Ok(line) => corvus.respond(line),
            Err(_) => Response::Error(Failure {
                code: "bad_command",
                message: "expected UTF-8".into(),
            }),
        };
        write!(output, "{response}")?;
        output.flush()?;
    }
    Ok(())
}
