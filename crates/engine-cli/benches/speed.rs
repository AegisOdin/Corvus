//! Measures how fast levels simulate, through the same commands that an agent sends.
//!
//! `cargo bench --bench speed` prints the table. Add `-- crates` to run only the levels whose name
//! contains `crates`. `cargo test` runs a few frames of every level, makes sure that a failed run is
//! noticed, and measures nothing.

#![allow(clippy::unwrap_used)]

use std::{
    env,
    process::{Command, Stdio},
    time::Instant,
};

use engine_bevy::BevyBackend;
use engine_protocol::Response;
use engine_scripting::LuauRuntime;
use mimalloc::MiMalloc;

/// The same as in `corvus`.
#[global_allocator]
static ALLOCATOR: MiMalloc = MiMalloc;

type Engine = engine_core::Engine<BevyBackend, LuauRuntime>;

/// Odd, so that the median is one of the samples.
const ROUNDS: usize = 25;

/// Tells this program to print one sample per level.
const ONE_ROUND: &str = "--one-round";

const GROUND: &str =
    r#"{"cmd":"spawn","fields":{"Collider.size":[60,1,60],"Transform.pos":[0,-0.5,0]}}"#;

struct Level {
    name: &'static str,
    /// Frames per sample.
    frames: u32,
    /// How many copies `playtest` plays at once. Zero for a level that `simulate` plays.
    variants: u32,
    engine: Engine,
}

impl Level {
    fn new(name: &'static str, frames: u32, commands: impl IntoIterator<Item = String>) -> Self {
        let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
        for command in commands {
            run(&mut engine, &command);
        }
        run(&mut engine, r#"{"cmd":"snapshot"}"#);
        Self {
            name,
            frames,
            variants: 0,
            engine,
        }
    }

    /// Microseconds per frame. For a single run, without what it does only once: loading the scripts and
    /// building a Bevy `App`, which the first frame completes. A batch exists to play many short runs, so
    /// its time includes all that, shared out over the frames of all variants.
    fn sample(&mut self, frames: u32) -> f64 {
        if self.variants > 0 {
            let variants = vec!["{}"; self.variants as usize].join(",");
            let playtest = format!(
                r#"{{"cmd":"playtest","frames":{frames},"inputs":[["MoveRight",0,{frames}]],"watch":["Reached"],"variants":[{variants}]}}"#
            );
            let start = Instant::now();
            run(&mut self.engine, &playtest);
            let time = start.elapsed().as_secs_f64() * 1e6;
            return time / f64::from(frames * self.variants);
        }
        let once = self.time(1);
        (self.time(1 + frames) - once) / f64::from(frames)
    }

    fn time(&mut self, frames: u32) -> f64 {
        run(&mut self.engine, r#"{"cmd":"rollback","snapshot":1}"#);
        // Only the platformer has a player. He walks off the edge and starts over, so he never rests.
        let simulate = format!(
            r#"{{"cmd":"simulate","frames":{frames},"inputs":[["MoveLeft",0,{frames}]],"watch":[]}}"#
        );
        let start = Instant::now();
        run(&mut self.engine, &simulate);
        start.elapsed().as_secs_f64() * 1e6
    }
}

fn run(engine: &mut Engine, command: &str) {
    let response = engine.respond(command);
    assert!(!is_failure(&response), "{command}\n{response}");
}

/// A run that fails stops early, and would pass for a fast one.
fn is_failure(response: &Response) -> bool {
    match response {
        Response::Error(_) => true,
        Response::Trace(trace) => trace.failure.is_some(),
        Response::Traces(traces) => traces.iter().any(|it| it.failure.is_some()),
        _ => false,
    }
}

fn check_that_failures_are_noticed() {
    let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
    run(
        &mut engine,
        r#"{"cmd":"scripts","paths":["crates/engine-cli/benches/broken.luau"]}"#,
    );
    for command in [
        r#"{"cmd":"rollback","snapshot":1}"#,
        r#"{"cmd":"simulate","frames":2,"inputs":[["Fail",0,1]],"watch":[]}"#,
        r#"{"cmd":"playtest","frames":2,"watch":[],"variants":[{},{"inputs":[["Fail",0,1]]},{}]}"#,
    ] {
        let response = engine.respond(command);
        assert!(is_failure(&response), "{command}\n{response}");
    }
}

fn main() {
    // Levels name their scripts relative to the root of the repository.
    env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).unwrap();
    let has = |flag| env::args().any(|it| it == flag);
    let filter = env::args().skip(1).find(|it| !it.starts_with('-'));
    let filter = filter.unwrap_or_default();
    // Only `cargo bench` passes this flag.
    if has("--bench") {
        return print_table(&filter);
    }
    if !has(ONE_ROUND) {
        check_that_failures_are_noticed();
    }
    for mut level in levels() {
        if !level.name.contains(&filter) {
            continue;
        }
        if has(ONE_ROUND) {
            let sample = level.sample(level.frames);
            println!("{}\t{sample}", level.name);
        } else {
            level.sample(2);
        }
    }
}

/// Levels take turns, because a busy moment of the machine would otherwise fall on a single one.
fn print_table(filter: &str) {
    let mut table: Vec<(String, Vec<f64>)> = Vec::new();
    for _ in 0..ROUNDS {
        // Windows moves a process without a window to the slow cores after about three seconds, which
        // doubles whatever it measures from then on. A new process starts on the fast ones.
        let round = Command::new(env::current_exe().unwrap())
            .args([ONE_ROUND, filter])
            .stderr(Stdio::inherit())
            .output()
            .unwrap();
        assert!(round.status.success());
        let samples = String::from_utf8(round.stdout).unwrap();
        for (i, line) in samples.lines().enumerate() {
            let (name, sample) = line.split_once('\t').unwrap();
            if i == table.len() {
                table.push((name.to_owned(), Vec::new()));
            }
            table[i].1.push(sample.parse().unwrap());
        }
    }
    println!(
        "{:<22}{:>8}{:>18}{:>11}",
        "level", "µs/frame", "range", "real time"
    );
    for (name, mut samples) in table {
        samples.sort_unstable_by(f64::total_cmp);
        let median = samples[ROUNDS / 2];
        let range = format!("{:.1} to {:.1}", samples[0], samples[ROUNDS - 1]);
        let real_time = 1e6 / 60.0 / median;
        println!("{name:<22}{median:>8.1}{range:>18}{real_time:>10.0}x");
    }
}

fn levels() -> Vec<Level> {
    // These fall asleep within a second, so this is the cost of bodies at rest.
    let resting = grid(20, 5, 4).map(|[x, _, z]| crate_at([x * 2.0, 0.5, z * 2.0]));
    // A tower of ten layers that topples. Its crates would cost almost nothing once they sleep, which
    // the first one does after more than 200 frames.
    let falling =
        grid(60, 2, 3).map(|[x, y, z]| crate_at([x * 1.1 + y * 0.2, 1.0 + y * 1.5, z * 1.1]));
    let example = include_str!("../../../examples/platformer.jsonl").lines();
    let enemies = grid(100, 10, 10).map(|[x, _, z]| {
        let (x, z) = (x * 3.0 - 15.0, z * 3.0 - 15.0);
        format!(
            r#"{{"cmd":"spawn","add":["RigidBody","Collider","Enemy"],"fields":{{"Transform.pos":[{x},0.5,{z}]}}}}"#
        )
    });
    let patrol = [
        r#"{"cmd":"define","component":"Enemy","fields":{"speed":1.5}}"#,
        r#"{"cmd":"scripts","paths":["crates/engine-cli/benches/patrol.luau"]}"#,
        GROUND,
    ];
    let ground = || [GROUND.to_owned()].into_iter();
    vec![
        Level::new("empty", 6_000, []),
        Level::new("20 resting crates", 6_000, ground().chain(resting)),
        Level::new("60 falling crates", 180, ground().chain(falling)),
        Level::new("platformer", 3_600, example.clone().map(str::to_owned)),
        Level {
            variants: 200,
            ..Level::new("platformer, 200 runs", 180, example.map(str::to_owned))
        },
        Level::new(
            "100 scripted enemies",
            180,
            patrol.map(str::to_owned).into_iter().chain(enemies),
        ),
    ]
}

/// Places in layers of `width` times `depth`.
fn grid(count: u8, width: u8, depth: u8) -> impl Iterator<Item = [f32; 3]> {
    (0..count).map(move |i| [i % width, i / width / depth, i / width % depth].map(f32::from))
}

fn crate_at([x, y, z]: [f32; 3]) -> String {
    format!(
        r#"{{"cmd":"spawn","add":["RigidBody","Collider"],"fields":{{"Transform.pos":[{x},{y},{z}]}}}}"#
    )
}
