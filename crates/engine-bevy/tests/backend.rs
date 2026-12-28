//! Drives the adapter through protocol commands, so another backend could reuse these tests.

#![allow(clippy::unwrap_used)]

use std::{cell::RefCell, rc::Rc};

use engine_bevy::BevyBackend;
use engine_core::{Frame, ScriptError, ScriptRuntime, Source, World};
use engine_protocol::{ComponentValue, EntityId, Event, FieldPath};

type EditWorld = fn(&mut World);
type Engine<S = ()> = engine_core::Engine<BevyBackend, S>;

/// Edits the world before every step of a run, as a script would. The ones that `playtest` makes do
/// nothing.
struct Edit<F>(Option<F>);

impl<F> Default for Edit<F> {
    fn default() -> Self {
        Self(None)
    }
}

impl<F: FnMut(u32, World)> ScriptRuntime for Edit<F> {
    fn read(&self, _paths: &[String]) -> Result<Vec<Source>, ScriptError> {
        Ok(Vec::new())
    }

    fn begin(&mut self, _scripts: &[Source], _seed: u64) -> Result<(), ScriptError> {
        Ok(())
    }

    fn update(&mut self, frame: Frame) -> Result<(), ScriptError> {
        if let Some(edit) = &mut self.0 {
            edit(frame.number, frame.world);
        }
        Ok(())
    }

    fn react(&mut self, _frame: Frame, _contacts: &[Event]) -> Result<(), ScriptError> {
        Ok(())
    }
}

fn write(world: &mut World, id: u64, path: &str, value: ComponentValue) {
    let (component, field) = path.split_once('.').unwrap();
    let path = FieldPath {
        component: component.into(),
        field: field.into(),
    };
    world
        .set(EntityId(id), &[], &[], &[(path, value)].into())
        .unwrap();
}

fn vec3(x: f32, y: f32, z: f32) -> ComponentValue {
    ComponentValue::Vec3([x, y, z].into())
}

/// Runs commands that must succeed and returns the last response without its terminator.
fn run<S: ScriptRuntime + Default>(engine: &mut Engine<S>, commands: &[&str]) -> String {
    let mut last = String::new();
    for command in commands {
        last = engine.respond(command).to_string();
        assert!(!last.starts_with('!'), "{command}\n{last}");
    }
    last.trim_end().to_owned()
}

fn engine(commands: &[&str]) -> Engine {
    let mut engine = Engine::new(BevyBackend::default(), ());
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
fn bits<S: ScriptRuntime + Default>(engine: &Engine<S>) -> String {
    format!("{:?}", engine.state())
}

/// One selected number of one entity, unrounded.
fn number<S: ScriptRuntime + Default>(
    engine: &Engine<S>,
    id: u64,
    component: &str,
    field: &str,
    axis: usize,
) -> f32 {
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

fn messy_engine() -> Engine {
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

/// Four substeps let some of the pairs fall over, two let the tower fall.
#[test]
fn stacks_stay_up() {
    // Each stack stands 10 m from the next, as crate sizes from the bottom up.
    let mut stacks = vec![vec![0.5, 3.0]; 12];
    stacks.push(vec![1.0; 20]);
    let mut level = vec![GROUND.replace("[40,1,40]", "[400,1,40]")];
    let mut heights = Vec::new();
    for (i, stack) in (0u8..).zip(&stacks) {
        let mut top = 0.0;
        for (j, size) in (0u8..).zip(stack) {
            // Crates never sit exactly on top of each other.
            let shift = size * 0.02 * f32::from((i * 5 + j * 7) % 11) / 10.0;
            let (x, y) = (f32::from(i) * 10.0 - 60.0 + shift, top + size / 2.0);
            level.push(format!(
                r#"{{"cmd":"spawn","fields":{{"RigidBody.kind":"dynamic","Collider.size":[{size},{size},{size}],"Transform.pos":[{x},{y},{shift}]}}}}"#
            ));
            heights.push(y);
            top += size;
        }
    }
    level.push(r#"{"cmd":"simulate","frames":1200,"watch":[]}"#.to_owned());
    let engine = engine(&level.iter().map(String::as_str).collect::<Vec<_>>());
    for (id, height) in (2..).zip(heights) {
        let sunk = height - number(&engine, id, "Transform", "pos", 1);
        assert!(sunk.abs() < 0.2, "crate {id} is {sunk} m below its place");
    }
}

#[test]
fn slow_kinematic_bodies_keep_moving_and_carry_their_load() {
    let platform = r#"{"cmd":"spawn","fields":{"RigidBody.kind":"kinematic","RigidBody.vel":[0.1,0,0],"Collider.size":[4,1,4]}}"#;
    let load =
        r#"{"cmd":"spawn","add":["RigidBody","Collider"],"fields":{"Transform.pos":[0,1,0]}}"#;
    let turn =
        r#"{"cmd":"spawn","fields":{"RigidBody.kind":"kinematic","RigidBody.spin":[0,0.14,0]}}"#;
    let simulate = r#"{"cmd":"simulate","frames":600,"watch":[]}"#;
    let alone = engine(&[platform, simulate]);
    let loaded = engine(&[platform, load, simulate]);
    for (world, id) in [(&alone, 1), (&loaded, 1), (&loaded, 2)] {
        let x = number(world, id, "Transform", "pos", 0);
        assert!((x - 1.0).abs() < 0.01, "body {id} moved {x} m");
    }
    let rotating = engine(&[turn, simulate]);
    let yaw = number(&rotating, 1, "Transform", "rot", 1);
    assert!((yaw - 1.4_f32.to_degrees()).abs() < 0.01, "{yaw}");
}

#[test]
fn a_fast_kinematic_wall_pushes_small_resting_crates() {
    let mut level = engine(&[
        r#"{"cmd":"spawn","fields":{"Collider.size":[200,1,60],"Transform.pos":[0,-0.5,0]}}"#,
        r#"{"cmd":"spawn","fields":{"RigidBody.kind":"kinematic","RigidBody.vel":[20,0,0],"Collider.size":[1,4,60],"Transform.pos":[-10,2.01,0]}}"#,
    ]);
    for i in 0..20 {
        let x = 0.37 * f64::from(i);
        let z = 2.9 * f64::from(i) - 28.0;
        run(
            &mut level,
            &[&format!(
                r#"{{"cmd":"spawn","add":["RigidBody"],"fields":{{"Collider.size":[0.25,0.25,0.25],"Transform.pos":[{x},0.125,{z}]}}}}"#
            )],
        );
    }
    run(
        &mut level,
        &[r#"{"cmd":"simulate","frames":72,"watch":[]}"#],
    );
    let wall = number(&level, 2, "Transform", "pos", 0);
    assert!((wall - 14.0).abs() < 0.01, "wall reached {wall}");
    for id in 3..23 {
        let x = number(&level, id, "Transform", "pos", 0);
        assert!(x > wall, "crate {id} at {x} behind wall at {wall}");
    }
}

/// Fails without continuous collision detection, and with fewer than three substeps.
#[test]
fn fast_bodies_do_not_pass_through_a_thin_floor() {
    let bodies = [
        ("sphere", "[0.2,0.2,0.2]"),
        ("cuboid", "[0.3,0.3,0.3]"),
        ("capsule", "[0.2,0.6,0.2]"),
        ("cuboid", "[1,0.05,1]"),
    ];
    let floor = r#"{"cmd":"spawn","fields":{"Collider.size":[400,0.01,400]}}"#;
    for (shape, size) in bodies {
        let mut level = vec![floor.to_owned()];
        for (i, speed) in (0u8..).zip([10, 50, 200, 1000]) {
            for (j, sideways) in (0u8..).zip([0, speed, speed * 4]) {
                for k in 0u8..4 {
                    let (x, z) = (
                        f32::from(i) * 20.0 - 40.0,
                        f32::from(j * 4 + k) * 5.0 - 30.0,
                    );
                    let y = 2.0 + f32::from(k) * 0.3;
                    level.push(format!(
                        r#"{{"cmd":"spawn","fields":{{"RigidBody.kind":"dynamic","RigidBody.vel":[{sideways},-{speed},0],"Collider.shape":"{shape}","Collider.size":{size},"Transform.pos":[{x},{y},{z}]}}}}"#
                    ));
                }
            }
        }
        level.push(r#"{"cmd":"simulate","frames":40,"watch":[]}"#.to_owned());
        let engine = engine(&level.iter().map(String::as_str).collect::<Vec<_>>());
        for id in 2..50 {
            let [x, y, z] = [0, 1, 2].map(|it| number(&engine, id, "Transform", "pos", it));
            let over_the_floor = x.abs().max(z.abs()) < 200.0;
            assert!(
                y > 0.0 || !over_the_floor,
                "{shape} {id} fell through to {x} {y} {z}"
            );
        }
    }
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
fn a_ray_can_ignore_the_body_that_casts_it() {
    let mut engine = engine(&[
        r#"{"cmd":"spawn","fields":{"Collider.size":[1,1,1],"Transform.pos":[0,5,0]}}"#,
        r#"{"cmd":"spawn","fields":{"Collider.size":[40,1,40]}}"#,
    ]);
    let mut cast = |ignore: &str| {
        let ray = format!(r#"{{"cmd":"raycast","from":[0,5,0],"dir":[0,-1,0]{ignore}}}"#);
        run(&mut engine, &[&ray])
    };
    assert_eq!(cast(""), "hit\t1\t0\t0,5,0");
    assert_eq!(cast(r#","ignore":1"#), "hit\t2\t4.5\t0,0.5,0");
    assert_eq!(cast(r#","ignore":1,"max":4"#), "");
    assert_eq!(cast(r#","ignore":9"#), "hit\t1\t0\t0,5,0");
}

#[test]
fn written_values_read_back_exactly() {
    for fields in [
        r#""Transform.pos":[0.1,-2.7,1e-3],"Transform.rot":[10,200,-33.3]"#,
        r#""Transform.scale":[0.3,1,7]"#,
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

        // The same edit of an entity that already has the component, which changes it in place.
        let component = fields.trim_start_matches('"').split('.').next().unwrap();
        let spawn = format!(r#"{{"cmd":"spawn","add":["{component}"]}}"#);
        assert_eq!(bits(&self::engine(&[&spawn, &set])), written, "{fields}");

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
    run(
        &mut engine,
        &[r#"{"cmd":"set","id":1,"fields":{"RigidBody.spin":[1,0,0]}}"#],
    );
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

#[test]
fn physics_sees_a_scaled_collider_where_a_script_puts_it() {
    let script = Edit(Some(|frame, mut world: World| {
        if frame == 1 {
            write(&mut world, 1, "Transform.pos", vec3(0.0, -0.5, 0.0));
            write(&mut world, 1, "Transform.rot", vec3(0.0, 90.0, 0.0));
        }
    }));
    let mut level = Engine::new(BevyBackend::default(), script);
    let trace = run(
        &mut level,
        &[
            r#"{"cmd":"spawn","add":["Collider"],"fields":{"Transform.scale":[1,1,6],"Transform.pos":[10,0,0]}}"#,
            r#"{"cmd":"spawn","add":["RigidBody","Collider"],"fields":{"Transform.pos":[2,0.5,0]}}"#,
            r#"{"cmd":"simulate","frames":60,"watch":["Collision"]}"#,
        ],
    );
    assert_eq!(trace, "1\tCollision(1,2)");
    assert!((number(&level, 2, "Transform", "pos", 1) - 0.5).abs() < 0.01);
}

#[test]
fn editing_a_run_wakes_whatever_it_affects() {
    let edits: [(&str, &str, EditWorld); 10] = [
        ("push the crate", "static", |world| {
            write(world, 2, "RigidBody.vel", vec3(0.0, 4.0, 0.0));
        }),
        ("move the crate", "static", |world| {
            write(world, 2, "Transform.pos", vec3(0.0, 9.0, 0.0));
        }),
        ("move the floor", "static", |world| {
            write(world, 1, "Transform.pos", vec3(0.0, -9.0, 0.0));
        }),
        ("move the platform", "kinematic", |world| {
            write(world, 1, "Transform.pos", vec3(0.0, -9.0, 0.0));
        }),
        ("tilt the floor", "static", |world| {
            write(world, 1, "Transform.rot", vec3(0.0, 0.0, 45.0));
        }),
        ("drive the platform", "kinematic", |world| {
            write(world, 1, "RigidBody.vel", vec3(0.0, -5.0, 0.0));
        }),
        ("move a wall into the crate", "static", |world| {
            write(world, 3, "Transform.pos", vec3(0.8, 0.5, 0.0));
        }),
        ("drive a wall into the crate", "static", |world| {
            write(world, 3, "RigidBody.vel", vec3(-60.0, 0.0, 0.0));
        }),
        ("open the floor", "static", |world| {
            write(world, 1, "Collider.sensor", ComponentValue::Bool(true));
        }),
        ("remove the floor", "static", |world| {
            world.despawn(EntityId(1)).unwrap();
        }),
    ];
    for (name, floor, edit) in edits {
        let script = Edit(Some(move |frame, mut world: World| {
            if frame == 300 {
                edit(&mut world);
            }
        }));
        let mut engine = Engine::new(BevyBackend::default(), script);
        run(
            &mut engine,
            &[
                &GROUND.replace("static", floor),
                r#"{"cmd":"spawn","add":["RigidBody"],"fields":{"Collider.size":[1,1,1],"Transform.pos":[0,0.5,0]}}"#,
                r#"{"cmd":"spawn","fields":{"RigidBody.kind":"kinematic","Collider.size":[1,1,1],"Transform.pos":[5,0.5,0]}}"#,
                r#"{"cmd":"simulate","frames":300,"watch":[]}"#,
            ],
        );
        assert!((number(&engine, 2, "Transform", "pos", 1) - 0.5).abs() < 0.01);
        run(
            &mut engine,
            &[r#"{"cmd":"simulate","frames":310,"watch":[]}"#],
        );
        let speed = |axis| number(&engine, 2, "RigidBody", "vel", axis).abs();
        let fastest = speed(0).max(speed(1));
        assert!(fastest > 0.3, "{name}: the crate still has speed {fastest}");
    }
}

#[test]
fn editing_a_run_keeps_the_contacts_it_does_not_change() {
    let script = Edit(Some(|frame: u32, mut world: World| {
        write(
            &mut world,
            2,
            "Counter.frames",
            ComponentValue::Int(frame.into()),
        );
        write(&mut world, 2, "RigidBody.vel", vec3(1.0, 0.0, 0.0));
        write(&mut world, 2, "Transform.rot", vec3(0.0, frame as f32, 0.0));
    }));
    let mut engine = Engine::new(BevyBackend::default(), script);
    let trace = run(
        &mut engine,
        &[
            r#"{"cmd":"define","component":"Counter","fields":{"frames":0}}"#,
            GROUND,
            r#"{"cmd":"spawn","add":["RigidBody","Collider"],"fields":{"Transform.pos":[0,0.5,0]}}"#,
            r#"{"cmd":"simulate","frames":60,"watch":["Collision"]}"#,
        ],
    );
    assert_eq!(events(&trace), ["Collision(1,2)"]);
    let row = run(
        &mut engine,
        &[r#"{"cmd":"query","select":["Counter.frames","Transform.rot"]}"#],
    );
    assert!(row.ends_with("2\t59\t0,59,0"), "{row}");
}

/// Plays a level while writing random fields of random entities, and logs the answer to every write
/// and the exact world in every frame. Naming a component that is already there changes nothing, but
/// makes `World::set` write the whole entity instead of the one field.
fn scramble(whole_entities: bool) -> Vec<String> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let lines = log.clone();
    let mut seed = 7u32;
    let script = Edit(Some(move |frame, mut world: World| {
        let mut lines = lines.borrow_mut();
        let mut roll = |sides: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as usize % sides
        };
        // The pauses are long enough for bodies to fall asleep.
        let writes = if frame % 150 < 15 { 4 } else { 0 };
        for _ in 0..writes {
            // Not the ground, because everything would fall out of the level sooner or later.
            let id = EntityId(2 + roll(22) as u64);
            let components = world.read(id).unwrap();
            let fields = components.iter().flat_map(|(component, fields)| {
                fields.iter().map(move |(field, value)| {
                    let (component, field) = (component.clone(), field.clone());
                    (FieldPath { component, field }, value)
                })
            });
            let fields: Vec<_> = fields.collect();
            let (path, old) = fields[roll(fields.len())].clone();
            let mut number = || roll(90) as f32 / 10.0 - 3.0;
            let (x, y, z) = (number(), number(), number());
            let values = match old {
                ComponentValue::Bool(it) => vec![ComponentValue::Bool(!it)],
                ComponentValue::Int(it) => vec![ComponentValue::Int(it + 1)],
                ComponentValue::Float(_) => [x, -0.0, 1e6].map(ComponentValue::Float).into(),
                ComponentValue::Vec3(_) => vec![
                    vec3(x, y, z),
                    vec3(x.abs(), x.abs(), x.abs()),
                    vec3(1.0, 2.0, 1.0),
                    vec3(-0.0, 0.0, 0.0),
                    vec3(0.0, y * 1e6, 0.0),
                ],
                ComponentValue::Text(_) => ["dynamic", "static", "kinematic", "cuboid", "sphere"]
                    .map(|it| ComponentValue::Text(it.into()))
                    .into(),
            };
            let value = match roll(values.len() + 2) {
                0 => old.clone(),
                1 => ComponentValue::Int(1),
                i => values[i - 2].clone(),
            };
            let add = whole_entities.then(|| path.component.clone());
            let add = add.as_slice();
            let answer = world.set(id, add, &[], &[(path.clone(), value.clone())].into());
            let answer = answer.map_err(|error| error.to_string());
            lines.push(format!("{frame}: {id} {path}={value:?} {answer:?}"));
        }
        let everything = (1..24).map(|id| world.read(EntityId(id)).unwrap());
        lines.push(format!("{frame}: {:?}", everything.collect::<Vec<_>>()));
    }));
    let mut engine = Engine::new(BevyBackend::default(), script);
    let mut level = messy_level();
    level.push(
        r#"{"cmd":"define","component":"Loot","fields":{"gold":0,"name":"","worth":0.0}}"#.into(),
    );
    level.extend((2..12).map(|id| format!(r#"{{"cmd":"set","id":{id},"add":["Loot"]}}"#)));
    run(
        &mut engine,
        &level.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let simulate = r#"{"cmd":"simulate","frames":600,"watch":["Collision","Trigger"]}"#;
    let trace = run(&mut engine, &[simulate]);
    log.borrow_mut().extend([trace, bits(&engine)]);
    log.take()
}

#[test]
fn writing_one_field_equals_writing_the_whole_entity() {
    let (fields, entities) = (scramble(false), scramble(true));
    for outcome in ["Ok(())", "must be between", "must be one of", "expects"] {
        assert!(fields.iter().any(|it| it.contains(outcome)), "{outcome}");
    }
    for (field, entity) in fields.iter().zip(&entities) {
        assert_eq!(field, entity);
    }
    assert_eq!(fields.len(), entities.len());
}

/// A script gives and takes models while the pile falls. Neither the trace nor any number may show it.
#[test]
fn models_do_not_change_a_run() {
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/nothing.gltf").replace('\\', "/");
    let nothing = r#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{}]}"#;
    std::fs::write(&path, nothing).unwrap();
    let play = |has_models: bool| {
        let model = ComponentValue::Text(path.clone());
        let script = Edit(Some(move |frame, mut world: World| {
            let id = u64::from(frame % 23) + 1;
            if has_models && frame < 100 {
                write(&mut world, id, "Model.path", model.clone());
            } else if has_models && frame < 115 {
                let model = ["Model".to_owned()];
                world.set(EntityId(id), &[], &model, &[].into()).unwrap();
            }
        }));
        let mut engine = Engine::new(BevyBackend::default(), script);
        let level = messy_level();
        run(
            &mut engine,
            &level.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let trace = run(&mut engine, &[PLAYTEST]);
        let mut state = engine.state();
        let models = state
            .entities
            .values_mut()
            .filter_map(|it| it.remove("Model"));
        (trace, models.count(), format!("{state:?}"))
    };
    let (trace, count, world) = play(false);
    assert!(trace.contains("Collision(") && count == 0);
    assert_eq!(play(true), (trace, 8, world));
}

#[test]
fn gameplay_components_are_stored_as_given() {
    let mut engine = engine(&[
        r#"{"cmd":"define","component":"Loot","fields":{"gold":0,"name":"","worth":0.5}}"#,
        r#"{"cmd":"define","component":"Rare"}"#,
        r#"{"cmd":"spawn","add":["Rare"],"fields":{"Loot.name":"ring","Loot.worth":1e30}}"#,
        r#"{"cmd":"spawn","fields":{"Loot.gold":3,"Transform.pos":[1,0,0]}}"#,
        r#"{"cmd":"snapshot"}"#,
    ]);
    let before = bits(&engine);
    assert_eq!(
        run(
            &mut engine,
            &[r#"{"cmd":"query","select":["Loot.gold","Loot.name"],"with":["Rare"]}"#],
        ),
        "id\tLoot.gold\tLoot.name\n1\t0\tring"
    );
    run(
        &mut engine,
        &[
            r#"{"cmd":"set","id":1,"remove":["Loot"]}"#,
            r#"{"cmd":"set","id":2,"add":["Collider"],"fields":{"Loot.gold":9}}"#,
            r#"{"cmd":"simulate","frames":2,"watch":[]}"#,
            r#"{"cmd":"rollback","snapshot":1}"#,
        ],
    );
    assert_eq!(bits(&engine), before);
}

/// Sends `save` or `load` for a file in the folder for the temporary files of tests.
fn scene(command: &str, name: &str) -> (String, String) {
    let path = format!("{}/{name}", env!("CARGO_TARGET_TMPDIR")).replace('\\', "/");
    (format!(r#"{{"cmd":"{command}","path":"{path}"}}"#), path)
}

#[test]
fn a_simulated_world_survives_a_scene_file_exactly() {
    let (save, _) = scene("save", "messy.scene");
    let (load, _) = scene("load", "messy.scene");
    let mut original = messy_engine();
    run(
        &mut original,
        &[
            r#"{"cmd":"define","component":"Loot","fields":{"gold":0,"worth":0.5}}"#,
            r#"{"cmd":"set","id":7,"fields":{"Loot.worth":1e-9}}"#,
            // Falls out of the bounds that a command has to respect.
            r#"{"cmd":"spawn","fields":{"Transform.pos":[0,-99999,0],"RigidBody.vel":[0,-99999,0]}}"#,
            r#"{"cmd":"despawn","id":24}"#,
            r#"{"cmd":"spawn","fields":{"Transform.pos":[9,-99999,0],"RigidBody.vel":[0,-99999,0]}}"#,
            PLAYTEST,
            &save,
        ],
    );
    let saved = bits(&original);
    assert!(number(&original, 25, "Transform", "pos", 1) < -100_000.0);

    let mut copy = engine(&[&load]);
    assert_eq!(bits(&copy), saved);
    let next = [PLAYTEST, r#"{"cmd":"spawn"}"#];
    assert_eq!(run(&mut copy, &next), run(&mut original, &next));
    assert_eq!(bits(&copy), bits(&original));
}

#[test]
fn a_scene_with_impossible_values_is_rejected_whole() {
    let (save, path) = scene("save", "impossible.scene");
    let (load, _) = scene("load", "impossible.scene");
    let mut engine = engine(&[GROUND, PLAYER, &save]);
    let before = bits(&engine);
    let good = std::fs::read_to_string(&path).unwrap();
    let bounds = "must be between 0.001 and 100000 on every axis";
    for (line, old, new, problem) in [
        (
            7,
            "kind=\"static\"",
            "kind=\"flying\"",
            "RigidBody.kind: must be one of dynamic, kinematic, static",
        ),
        // Left alone, this one makes avian3d panic during the next run.
        (
            6,
            "size=40,1,40",
            "size=40,1e30,40",
            "Collider.size: must be between -100000 and 100000",
        ),
        (
            6,
            "size=40,1,40",
            "size=40,0,40",
            &format!("Collider.size: times the scale {bounds}"),
        ),
        (
            8,
            "scale=1,1,1",
            "scale=1,0,1",
            &format!("Transform.scale: {bounds}"),
        ),
        (
            12,
            "speed=5.0",
            "speed=1e6",
            "Controller.speed: must be between -100000 and 100000",
        ),
        (
            13,
            "vel=0,0,0",
            "vel=0,1e39,0",
            "RigidBody.vel must be finite",
        ),
    ] {
        let mut lines: Vec<_> = good.lines().map(str::to_owned).collect();
        let broken = lines[line - 1].replace(old, new);
        assert_ne!(lines[line - 1], broken);
        lines[line - 1] = broken;
        std::fs::write(&path, lines.join("\n")).unwrap();
        let expected = format!("!\tscene_error\t{path}:{line}: {problem}\n\n");
        assert_eq!(engine.respond(&load).to_string(), expected);
        assert_eq!(bits(&engine), before);
    }
}

#[test]
fn an_overflow_in_physics_is_reported_and_can_be_undone() {
    let needle = r#"{"cmd":"spawn","add":["RigidBody"],"fields":{"Collider.size":[0.001,100000,0.001],"RigidBody.spin":[100000,100000,0]}}"#;
    let (save, path) = scene("save", "overflow.scene");
    let mut engine = engine(&[GROUND, needle, needle, r#"{"cmd":"snapshot"}"#, &save]);
    let before = bits(&engine);
    let saved = std::fs::read(&path).unwrap();
    let simulate = r#"{"cmd":"simulate","frames":60,"watch":[]}"#;
    let trace = engine.respond(simulate).to_string();
    assert!(trace.starts_with("!\tphysics_error\tframe "), "{trace}");
    assert_eq!(engine.respond(simulate).to_string().lines().count(), 2);

    // Saving this would replace a good level with one that does not load.
    let refusal = engine.respond(&save).to_string();
    assert!(
        refusal.starts_with("!\tinvalid_value\tentity "),
        "{refusal}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), saved);

    run(&mut engine, &[r#"{"cmd":"rollback","snapshot":1}"#]);
    assert_eq!(bits(&engine), before);
    assert_eq!(engine.respond(simulate).to_string(), trace);
}
