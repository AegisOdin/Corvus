//! Drives the adapter through protocol commands, so another backend could reuse these tests.

#![allow(clippy::unwrap_used)]

use engine_bevy::BevyBackend;
use engine_core::Engine;

/// Runs commands that must succeed and returns the last response without its terminator.
fn run(engine: &mut Engine<BevyBackend>, commands: &[&str]) -> String {
    let mut last = String::new();
    for command in commands {
        last = engine.respond(command).to_string();
        assert!(!last.starts_with('!'), "{command}\n{last}");
    }
    last.trim_end().to_owned()
}

fn engine(commands: &[&str]) -> Engine<BevyBackend> {
    let mut engine = Engine::new(BevyBackend::default());
    run(&mut engine, commands);
    engine
}

/// A trace without its frame numbers.
fn events(trace: &str) -> Vec<&str> {
    trace
        .lines()
        .map(|line| line.split_once('\t').unwrap().1)
        .collect()
}

/// The exact world. `Debug` prints floats with every significant digit and the sign of zero.
fn bits(engine: &Engine<BevyBackend>) -> String {
    format!("{:?}", engine.state())
}

/// One selected number of one entity, unrounded.
fn number(engine: &Engine<BevyBackend>, id: u64, component: &str, field: &str, axis: usize) -> f32 {
    use engine_protocol::{ComponentValue, EntityId};
    match &engine.state().entities[&EntityId(id)][component][field] {
        ComponentValue::Vec3(it) => [it.x, it.y, it.z][axis],
        other => panic!("{component}.{field} is {other:?}"),
    }
}

const GROUND: &str = r#"{"cmd":"spawn","fields":{"RigidBody.kind":"static","Collider.size":[40,1,40],"Transform.pos":[0,-0.5,0]}}"#;
const PLAYER: &str = r#"{"cmd":"spawn","add":["Controller"],"fields":{"Collider.shape":"capsule","Collider.size":[0.6,1.8,0.6],"Transform.pos":[0,0.9,0]}}"#;
const PLAYTEST: &str = r#"{"cmd":"simulate","frames":180,"seed":7,"inputs":[["MoveRight",0,180],["Jump",30,31],["MoveBack",60,90]],"watch":["Collision","Trigger"]}"#;

/// A player that runs into a leaning pile of crates with a sensor behind it.
fn messy_level() -> Vec<String> {
    let mut level = vec![GROUND.to_owned(), PLAYER.to_owned()];
    for i in 0..20u8 {
        let i = f32::from(i);
        level.push(format!(
            r#"{{"cmd":"spawn","fields":{{"RigidBody.kind":"dynamic","Collider.size":[0.8,0.8,0.8],"Transform.pos":[{},{},{}],"Transform.rot":[{},{},0]}}}}"#,
            3.0 + i * 0.13,
            0.5 + i * 0.9,
            i * 0.07,
            i * 7.0,
            i * 13.0,
        ));
    }
    level.push(r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Collider.size":[1,4,8],"Transform.pos":[6,2,0]}}"#.to_owned());
    level
}

fn messy_engine() -> Engine<BevyBackend> {
    let level = messy_level();
    engine(&level.iter().map(String::as_str).collect::<Vec<_>>())
}

#[test]
fn the_same_run_is_bit_identical_in_two_engines() {
    let [first, second] = [(); 2].map(|()| {
        let mut engine = messy_engine();
        let trace = run(&mut engine, &[PLAYTEST]);
        (trace, bits(&engine))
    });
    assert!(first.0.contains("Collision(") && first.0.contains("Trigger("));
    assert_eq!(first, second);
}

#[test]
fn a_run_repeats_exactly_after_a_rollback() {
    let mut engine = messy_engine();
    // Start from a simulated state, whose rotations never came from the protocol.
    run(&mut engine, &[PLAYTEST, r#"{"cmd":"snapshot"}"#]);
    let first = (run(&mut engine, &[PLAYTEST]), bits(&engine));
    run(&mut engine, &[r#"{"cmd":"rollback","snapshot":1}"#]);
    let second = (run(&mut engine, &[PLAYTEST]), bits(&engine));
    assert_eq!(first, second);
}

#[test]
fn rollback_restores_the_exact_world_and_entity_count() {
    let mut engine = messy_engine();
    run(&mut engine, &[PLAYTEST, r#"{"cmd":"snapshot"}"#]);
    let (before, count) = (bits(&engine), engine.state().entities.len());

    run(
        &mut engine,
        &[
            PLAYER,
            r#"{"cmd":"despawn","id":4}"#,
            r#"{"cmd":"set","id":2,"remove":["Controller"],"fields":{"Transform.rot":[10,20,30]}}"#,
            r#"{"cmd":"set","id":1,"remove":["RigidBody","Collider"]}"#,
            PLAYTEST,
        ],
    );
    assert_ne!(bits(&engine), before);

    run(&mut engine, &[r#"{"cmd":"rollback","snapshot":1}"#]);
    assert_eq!(bits(&engine), before);
    assert_eq!(engine.state().entities.len(), count);
}

#[test]
fn every_requested_frame_advances_the_world() {
    let body = r#"{"cmd":"spawn","add":["RigidBody"]}"#;
    let mut engine = engine(&[body]);
    run(
        &mut engine,
        &[r#"{"cmd":"simulate","frames":1,"watch":[]}"#],
    );
    assert!((number(&engine, 1, "RigidBody", "vel", 1) + 9.81 / 60.0).abs() < 1e-4);
    run(
        &mut engine,
        &[r#"{"cmd":"simulate","frames":59,"watch":[]}"#],
    );
    assert!((number(&engine, 1, "RigidBody", "vel", 1) + 9.81).abs() < 1e-3);
}

#[test]
fn controller_walks_and_jumps_only_from_the_ground() {
    let mut engine = engine(&[GROUND, PLAYER, r#"{"cmd":"snapshot"}"#]);
    let walk = r#"{"cmd":"simulate","frames":60,"inputs":[["MoveRight",0,60]],"watch":[]}"#;
    run(&mut engine, &[walk]);
    assert!((number(&engine, 2, "Transform", "pos", 0) - 5.0).abs() < 0.05);
    assert!((number(&engine, 2, "Transform", "pos", 1) - 0.9).abs() < 0.02);

    let mut height_after = |inputs: &str| {
        let jump = format!(r#"{{"cmd":"simulate","frames":30,"inputs":[{inputs}],"watch":[]}}"#);
        run(&mut engine, &[r#"{"cmd":"rollback","snapshot":1}"#, &jump]);
        number(&engine, 2, "Transform", "pos", 1)
    };
    let single = height_after(r#"["Jump",0,1]"#);
    assert!(single > 2.0, "jumped to {single}");
    assert_eq!(height_after(r#"["Jump",0,1],["Jump",15,30]"#), single);
}

#[test]
fn contacts_are_reported_once_and_sensors_let_bodies_through() {
    let mut engine = engine(&[
        GROUND,
        r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Transform.pos":[0,2,0]}}"#,
        r#"{"cmd":"spawn","add":["RigidBody"],"fields":{"Collider.shape":"sphere","Transform.pos":[0,4,0]}}"#,
    ]);
    let fall = r#"{"cmd":"simulate","frames":120,"watch":["Collision","Trigger"]}"#;
    let trace = run(&mut engine, &[fall]);
    assert_eq!(events(&trace), ["Trigger(2,3)", "Collision(1,3)"]);
    assert!((number(&engine, 3, "Transform", "pos", 1) - 0.5).abs() < 0.02);
}

#[test]
fn colliders_without_a_body_are_static_obstacles() {
    let mut engine = engine(&[
        r#"{"cmd":"spawn","fields":{"Collider.size":[40,1,4],"Transform.pos":[0,-0.5,0]}}"#,
        PLAYER,
        r#"{"cmd":"spawn","fields":{"Collider.size":[1,1,1],"Transform.pos":[3,0.5,0]}}"#,
        r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Transform.pos":[-3,0,0]}}"#,
    ]);
    let walk = r#"{"cmd":"simulate","frames":60,"inputs":[["MoveRight",0,60]],"watch":["Collision","Trigger"]}"#;
    let trace = run(&mut engine, &[walk]);
    // The sensor overlaps the ground, but nothing entered it.
    assert_eq!(events(&trace), ["Collision(1,2)", "Collision(2,3)"]);
    assert!((number(&engine, 2, "Transform", "pos", 0) - 2.2).abs() < 0.02);
    assert!((number(&engine, 2, "Transform", "pos", 1) - 0.9).abs() < 0.02);
    assert_eq!(
        number(&engine, 2, "Transform", "rot", 2),
        0.0,
        "tipped over"
    );
}

#[test]
fn queries_filter_by_component_and_place() {
    let mut engine = engine(&[
        GROUND,
        PLAYER,
        r#"{"cmd":"spawn","fields":{"Transform.pos":[3,0,0]}}"#,
        r#"{"cmd":"spawn"}"#,
    ]);
    let mut ids = |query: &str| run(&mut engine, &[query]).replace('\n', " ");
    assert_eq!(ids(r#"{"cmd":"query"}"#), "id 1 2 3 4");
    assert_eq!(ids(r#"{"cmd":"query","with":["Collider"]}"#), "id 1 2");
    assert_eq!(ids(r#"{"cmd":"query","without":["Collider"]}"#), "id 3 4");
    assert_eq!(
        ids(r#"{"cmd":"query","near":{"at":[3,0,1],"radius":1}}"#),
        "id 3"
    );
    assert_eq!(
        ids(r#"{"cmd":"query","in_aabb":{"min":[-1,0,-1],"max":[3,1,1]}}"#),
        "id 2 3"
    );
    assert_eq!(
        ids(r#"{"cmd":"query","select":["RigidBody.kind"]}"#),
        "id\tRigidBody.kind 1\tstatic 2\tdynamic"
    );
}

#[test]
fn raycast_finds_the_nearest_solid_as_last_edited() {
    let mut engine = engine(&[
        r#"{"cmd":"spawn","add":["Collider"],"fields":{"Transform.pos":[9,0,0]}}"#,
        r#"{"cmd":"spawn","add":["Collider"],"fields":{"Transform.pos":[5,0,0]}}"#,
        r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Transform.pos":[2,0,0]}}"#,
    ]);
    let ray = r#"{"cmd":"raycast","from":[0,0,0],"dir":[2,0,0]}"#;
    let mut cast = |edit: &str| run(&mut engine, &[edit, ray]);
    assert_eq!(cast(r#"{"cmd":"set","id":2}"#), "hit\t2\t4.5\t4.5,0,0");
    assert_eq!(
        cast(r#"{"cmd":"set","id":2,"fields":{"Transform.scale":[2,1,1]}}"#),
        "hit\t2\t4\t4,0,0"
    );
    assert_eq!(
        cast(r#"{"cmd":"set","id":2,"fields":{"Transform.rot":[0,90,0]}}"#),
        "hit\t2\t4.5\t4.5,0,0"
    );
    assert_eq!(cast(r#"{"cmd":"despawn","id":2}"#), "hit\t1\t8.5\t8.5,0,0");
    let short = r#"{"cmd":"raycast","from":[0,0,0],"dir":[1,0,0],"max":8}"#;
    assert_eq!(run(&mut engine, &[short]), "");
}

#[test]
fn written_values_read_back_exactly() {
    for fields in [
        r#""Transform.pos":[0.1,-2.7,1e-3],"Transform.rot":[10,200,-33.3],"Transform.scale":[0.3,1,7]"#,
        r#""RigidBody.kind":"kinematic","RigidBody.vel":[0.1,0.2,0.3],"RigidBody.spin":[1.1,0,-4]"#,
        r#""Collider.shape":"capsule","Collider.size":[0.6,1.8,0.6],"Collider.sensor":true"#,
        r#""Collider.shape":"sphere","Collider.size":[0.7,0.7,0.7]"#,
        r#""Controller.speed":3.3,"Controller.jump":0.1"#,
    ] {
        let mut engine = engine(&[r#"{"cmd":"spawn"}"#]);
        let set = format!(r#"{{"cmd":"set","id":1,"fields":{{{fields}}}}}"#);
        run(&mut engine, &[&set]);
        let written = bits(&engine);
        assert_eq!(run(&mut engine, &[&set]), "", "{fields}");
        run(
            &mut engine,
            &[
                r#"{"cmd":"snapshot"}"#,
                r#"{"cmd":"rollback","snapshot":1}"#,
            ],
        );
        assert_eq!(bits(&engine), written, "{fields}");
    }
}

#[test]
fn a_body_that_left_the_bounds_does_not_break_the_session() {
    let mut engine = engine(&[
        r#"{"cmd":"spawn","fields":{"Transform.pos":[0,-99999,0],"RigidBody.vel":[0,-99999,0]}}"#,
    ]);
    let fall = r#"{"cmd":"simulate","frames":60,"watch":[]}"#;
    run(&mut engine, &[fall, r#"{"cmd":"snapshot"}"#]);
    let fallen = bits(&engine);
    run(&mut engine, &[fall, r#"{"cmd":"rollback","snapshot":1}"#]);
    assert_eq!(bits(&engine), fallen);
}

#[test]
fn components_bring_what_they_require() {
    let mut engine = engine(&[]);
    let mut spawn = |name: &str| {
        run(
            &mut engine,
            &[&format!(r#"{{"cmd":"spawn","add":["{name}"]}}"#)],
        )
    };
    assert_eq!(spawn("Collider"), "+\t1\tCollider,Transform");
    assert_eq!(spawn("RigidBody"), "+\t2\tRigidBody,Transform");
    assert_eq!(spawn("Controller"), "+\t3\tController,RigidBody,Transform");
}

#[test]
fn rejected_values_explain_themselves_and_change_nothing() {
    let mut engine = engine(&[PLAYER]);
    let before = bits(&engine);
    for (field, value, reason) in [
        (
            "RigidBody.kind",
            r#""flying""#,
            "must be one of dynamic, kinematic, static",
        ),
        (
            "RigidBody.vel",
            "[0,1e30,0]",
            "must be between -100000 and 100000",
        ),
        (
            "Controller.jump",
            "-1e30",
            "must be between -100000 and 100000",
        ),
        (
            "Collider.shape",
            r#""cone""#,
            "must be one of capsule, cuboid, sphere",
        ),
        (
            "Collider.size",
            "[1,0,1]",
            "times the scale must be between 0.001 and 100000 on every axis",
        ),
        (
            "Collider.size",
            "[1,0.5,1]",
            "needs x equal to z and y no less than x for a capsule",
        ),
        (
            "Transform.scale",
            "[1,-1,1]",
            "must be between 0.001 and 100000 on every axis",
        ),
    ] {
        let set = format!(r#"{{"cmd":"set","id":1,"fields":{{"{field}":{value}}}}}"#);
        let expected = format!("!\tinvalid_value\t{field}: {reason}\n\n");
        assert_eq!(engine.respond(&set).to_string(), expected);
    }
    let sphere = r#"{"cmd":"spawn","fields":{"Collider.shape":"sphere","Collider.size":[1,2,1]}}"#;
    assert_eq!(
        engine.respond(sphere).to_string(),
        "!\tinvalid_value\tCollider.size: must be equal on every axis for a sphere\n\n"
    );
    assert_eq!(bits(&engine), before);
}
