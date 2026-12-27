//! Exercises the domain rules through the ports, without Bevy.

#![allow(clippy::unwrap_used)]

mod memory;
mod scenes;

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
fn replay(engine: &mut Engine<MemoryBackend, ()>, transcript: &str) -> String {
    transcript
        .lines()
        .filter_map(|line| line.strip_prefix("> "))
        .map(|command| format!("> {command}\n{}", engine.respond(command)))
        .collect()
}

#[test]
fn session_matches_the_golden_transcript() {
    let golden = include_str!("../golden/session.txt");
    let mut engine = Engine::new(MemoryBackend::default(), ());
    let actual = replay(&mut engine, golden);
    assert!(actual == golden, "the session now produces:\n{actual}");
}

#[test]
fn rollback_restores_the_exact_world() {
    let mut engine = Engine::new(MemoryBackend::default(), ());
    for command in LEVEL {
        engine.respond(command);
    }
    let initial = engine.state();

    engine.respond(r#"{"cmd":"snapshot"}"#);
    engine.respond(r#"{"cmd":"set","id":2,"add":["Goal"],"remove":["Crate"]}"#);
    engine.respond(r#"{"cmd":"spawn","add":["Crate"]}"#);
    engine.respond(r#"{"cmd":"despawn","id":3}"#);
    engine.respond(r#"{"cmd":"simulate","frames":7,"inputs":[["MoveRight",0,7]],"watch":[]}"#);
    assert_ne!(engine.state(), initial);

    engine.respond(r#"{"cmd":"rollback","snapshot":1}"#);
    assert_eq!(engine.state(), initial);
}

/// The same edit takes a shortcut when it has nothing else to do.
#[test]
fn a_set_of_one_field_obeys_the_same_rules_as_a_larger_one() {
    for (id, field, answer) in [
        (1, r#""Transform.pos":[1,2,3]"#, "~\t1\tTransform.pos=1,2,3"),
        (1, r#""Transform.pos":[0,0,0]"#, ""),
        (1, r#""Health.current":2"#, "~\t1\t+Health"),
        (2, r#""Health.regen":2"#, "~\t2\tHealth.regen=2"),
        (2, r#""Health.regen":"x""#, "!\ttype_mismatch"),
        (2, r#""Health.current":-1"#, "!\tinvalid_value"),
        (2, r#""Health.max":1"#, "!\tunknown_field"),
        (2, r#""Ghost.hp":1"#, "!\tunknown_component"),
        (9, r#""Health.regen":"x""#, "!\tunknown_entity"),
    ] {
        let [alone, larger] = ["", r#""add":["Transform"],"#].map(|add| {
            let mut engine = Engine::new(MemoryBackend::default(), ());
            engine.respond(LEVEL[0]);
            engine.respond(r#"{"cmd":"spawn","add":["Health","Transform"]}"#);
            let set = format!(r#"{{"cmd":"set","id":{id},{add}"fields":{{{field}}}}}"#);
            (engine.respond(&set).to_string(), engine.state())
        });
        assert!(alone.0.starts_with(answer), "{field}: {}", alone.0);
        assert_eq!(alone, larger, "{field}");
    }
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
