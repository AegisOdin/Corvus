//! What a person plays in a window, without the window.

#![allow(clippy::unwrap_used)]

use std::{
    collections::BTreeSet,
    fs,
    process::{Command, Output},
};

use engine_bevy::BevyBackend;
use engine_core::Engine;
use engine_protocol::{Response, Trace};
use engine_scripting::LuauRuntime;

/// Reacts to the keys and to chance, and breaks on frame 250 if `Break` was held.
const SCRIPT: &str = r#"
local shots, broken = 0, false

function update(dt, frame)
    broken = broken or held("Break")
    if held("Fire") and math.random() < 0.1 then
        shots += 1
        signal('Shot "', tostring(shots))
        local pos = vector.create(math.random() * 8, 3, 0)
        world.spawn({ RigidBody = {}, Collider = { size = vector.one / 4 }, Transform = { pos = pos } })
    end
    if broken and frame == 250 then error("broken") end
end
"#;

fn level() -> Engine<BevyBackend, LuauRuntime> {
    let path = format!("{}/play.luau", env!("CARGO_TARGET_TMPDIR")).replace('\\', "/");
    fs::write(&path, SCRIPT).unwrap();
    let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
    let platformer = include_str!("../../../examples/platformer.jsonl").lines();
    for command in platformer.filter(|it| !it.contains(r#""scripts""#)) {
        engine.respond(command);
    }
    let example = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/platformer.luau"
    );
    let example = example.replace('\\', "/");
    let response = engine.respond(&format!(
        r#"{{"cmd":"scripts","paths":["{example}","{path}"]}}"#
    ));
    assert_eq!(response.to_string(), "\n");
    engine
}

#[test]
fn the_inputs_of_a_live_run_repeat_it_headless() {
    let actions = ["MoveLeft", "MoveRight", "Jump", "Fire", "Break"];
    for (seed, breaks) in [(0, false), (7, false), (u64::MAX, true)] {
        let mut session = level().play(seed).unwrap();
        let mut live = Trace::default();
        // Presses and releases keys at random, sometimes several on one frame.
        let mut keys = 0x9e37_79b9_u32;
        for _ in 0..300 {
            keys = keys.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let slow = keys >> 27;
            let held: BTreeSet<_> = actions
                .into_iter()
                .enumerate()
                .filter(|&(index, action)| slow >> index & 1 == 1 && (breaks || action != "Break"))
                .map(|(_, action)| action)
                .collect();
            let trace = session.step(&held);
            live.events.extend(trace.events);
            live.failure = trace.failure;
            if live.failure.is_some() {
                break;
            }
        }
        assert_eq!(live.failure.is_some(), breaks);
        let names: BTreeSet<_> = live.events.iter().map(|it| it.event.name()).collect();
        assert!(names.contains("Collision") && names.contains("Shot \""));

        let mut engine = level();
        let replay = engine.respond(&session.recording().to_string());
        assert_eq!(replay, Response::Trace(live));
        assert_eq!(engine.state(), session.state());
    }
}

fn corvus(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_corvus"))
        .args(arguments)
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .env_remove("DISPLAY")
        .output()
        .unwrap()
}

#[test]
fn wrong_arguments_explain_themselves() {
    let scene = "examples/platformer.scene";
    let cases: [(&[&str], &str); 11] = [
        (&["--help"], "unknown arguments: --help"),
        (&["mcp", "now"], "unknown arguments: mcp now"),
        (&["play"], "unknown arguments: play"),
        (
            &["run", scene],
            "run needs --windowed, because without a window nobody can play",
        ),
        (&["run", "--windowed"], "run needs the path of a scene"),
        (
            &["run", "--windowed", scene, "b.scene"],
            "one scene at a time, not also b.scene",
        ),
        (
            &["run", "--windowed", "--fast", scene],
            "unknown option --fast",
        ),
        (
            &["run", "--windowed", scene, "--seed"],
            "--seed needs a value",
        ),
        (
            &["run", "--windowed", scene, "--seed", "-1"],
            "-1 is not a seed",
        ),
        (
            &["run", "--windowed", scene, "--key", "F"],
            "F is not like F=Fire",
        ),
        (
            &["run", "--windowed", scene, "--key", "Fn+F=Fire"],
            "there is no key Fn+F",
        ),
    ];
    for (arguments, problem) in cases {
        let output = corvus(arguments);
        let errors = String::from_utf8(output.stderr).unwrap();
        assert_eq!(errors.lines().next(), Some(problem));
        assert!(errors.contains("usage: corvus"));
        assert_eq!((output.status.code(), output.stdout), (Some(2), vec![]));
    }
}

#[test]
fn a_level_that_does_not_load_opens_no_window() {
    let output = corvus(&["run", "--windowed", "no.scene"]);
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(errors.trim_end(), "no.scene: file not found");
    assert_eq!((output.status.code(), output.stdout), (Some(1), vec![]));
}

#[cfg(target_os = "linux")]
#[test]
fn a_machine_without_a_display_says_so() {
    let output = corvus(&["run", "--windowed", "examples/platformer.scene"]);
    let errors = String::from_utf8(output.stderr).unwrap();
    assert_eq!(errors.trim_end(), "there is no display to open a window on");
    assert_eq!(output.status.code(), Some(1));
}
