//! Exercises the domain rules through the ports, without Bevy.

#![allow(clippy::unwrap_used)]

mod memory;

use std::collections::BTreeMap;

use engine_core::{Engine, WorldState, diff};
use engine_protocol::{ComponentValue, Components, EntityId, Vec3};
use memory::MemoryBackend;

const LEVEL: [&str; 3] = [
    r#"{"cmd":"spawn","add":["Player","Transform"]}"#,
    r#"{"cmd":"spawn","add":["Crate"],"fields":{"Transform.pos":[6,0,0]}}"#,
    r#"{"cmd":"spawn","add":["Goal"],"fields":{"Transform.pos":[10,0,0]}}"#,
];

/// Runs the lines that start with `> ` and returns the transcript they really produce.
fn replay(engine: &mut Engine<MemoryBackend>, transcript: &str) -> String {
    transcript
        .lines()
        .filter_map(|line| line.strip_prefix("> "))
        .map(|command| format!("> {command}\n{}", engine.respond(command)))
        .collect()
}

#[test]
fn session_matches_the_golden_transcript() {
    let golden = include_str!("../golden/session.txt");
    let mut engine = Engine::new(MemoryBackend::new().0);
    let actual = replay(&mut engine, golden);
    assert!(actual == golden, "the session now produces:\n{actual}");
}

#[test]
fn readme_session_is_real() {
    let readme = include_str!("../../../../README.md");
    let (_, rest) = readme.split_once("```text\n").unwrap();
    let (session, _) = rest.split_once("```").unwrap();
    let mut engine = Engine::new(MemoryBackend::new().0);
    for command in LEVEL {
        engine.respond(command);
    }
    let actual = replay(&mut engine, session);
    assert!(
        actual.trim_end() == session.trim_end(),
        "the README session now produces:\n{actual}"
    );
}

#[test]
fn rollback_restores_the_exact_world() {
    let (backend, world) = MemoryBackend::new();
    let mut engine = Engine::new(backend);
    for command in LEVEL {
        engine.respond(command);
    }
    let initial = world.borrow().clone();

    engine.respond(r#"{"cmd":"snapshot"}"#);
    engine.respond(r#"{"cmd":"set","id":2,"add":["Goal"],"remove":["Crate"]}"#);
    engine.respond(r#"{"cmd":"spawn","add":["Crate"]}"#);
    engine.respond(r#"{"cmd":"despawn","id":3}"#);
    engine.respond(r#"{"cmd":"simulate","frames":7,"inputs":[["MoveRight",0,7]],"watch":[]}"#);
    assert_ne!(*world.borrow(), initial);

    engine.respond(r#"{"cmd":"rollback","snapshot":1}"#);
    assert_eq!(*world.borrow(), initial);
}

#[test]
fn diff_skips_changes_too_small_to_print() {
    let world = |x: f32| WorldState {
        next_id: EntityId(2),
        entities: BTreeMap::from([(
            EntityId(1),
            Components::from([(
                "Transform".into(),
                BTreeMap::from([(
                    "pos".into(),
                    ComponentValue::Vec3(Vec3::from([x, 0.0, 0.0])),
                )]),
            )]),
        )]),
    };
    assert_eq!(diff(&world(1.0), &world(1.001)), []);
    assert_eq!(diff(&world(1.0), &world(1.01)).len(), 1);
}
