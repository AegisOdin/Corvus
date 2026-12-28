//! The files in `golden` are the protocol's specification. Changing one changes the contract with
//! every existing agent.

use std::collections::BTreeMap;

use engine_protocol::{
    Aabb, Capture, Change, Command, ComponentValue, Components, EntityId, Event, Failure,
    FieldPath, Hit, InputSpan, Near, Playtest, Query, Ray, Response, Row, Simulation, SnapshotId,
    Spawn, Trace, TraceEvent, Variant, Vec3,
};

fn path(component: &str, field: &str) -> FieldPath {
    FieldPath {
        component: component.into(),
        field: field.into(),
    }
}

fn vec3(x: f32, y: f32, z: f32) -> ComponentValue {
    ComponentValue::Vec3(Vec3 { x, y, z })
}

fn span(action: &str, from: u32, until: u32) -> InputSpan {
    InputSpan {
        action: action.into(),
        from,
        until,
    }
}

#[test]
fn commands_parse() {
    let expected = [
        Command::Schema {},
        Command::Query(Query {
            select: vec![path("Transform", "pos")],
            with: vec!["Player".into()],
            without: vec!["Dead".into()],
            near: None,
            in_aabb: None,
        }),
        Command::Query(Query {
            select: vec![],
            with: vec![],
            without: vec![],
            near: Some(Near {
                at: Vec3::from([0.0, 1.5, 0.0]),
                radius: 5.0,
            }),
            in_aabb: Some(Aabb {
                min: Vec3::from([-1.0, 0.0, -1.0]),
                max: Vec3::from([1.0, 2.0, 1.0]),
            }),
        }),
        Command::Raycast(Ray {
            from: Vec3::from([0.0, 5.0, 0.0]),
            dir: Vec3::from([0.0, -1.0, 0.0]),
            max: Some(10.0),
            ignore: None,
        }),
        Command::Raycast(Ray {
            from: Vec3::from([0.0, 5.0, 0.0]),
            dir: Vec3::from([0.0, -1.0, 0.0]),
            max: None,
            ignore: Some(EntityId(1)),
        }),
        Command::Define {
            component: "Goal".into(),
            fields: BTreeMap::new(),
        },
        Command::Define {
            component: "Health".into(),
            fields: BTreeMap::from([
                ("current".into(), ComponentValue::Int(3)),
                ("regen".into(), ComponentValue::Float(0.5)),
            ]),
        },
        Command::Scripts {
            paths: vec!["scripts/rules.luau".into()],
        },
        Command::Save {
            path: "levels/1.scene".into(),
        },
        Command::Load {
            path: "levels/1.scene".into(),
        },
        Command::Spawn(Spawn {
            add: vec!["Player".into()],
            fields: BTreeMap::from([
                (path("Transform", "pos"), vec3(0.0, 1.0, 0.0)),
                (path("Health", "current"), ComponentValue::Int(3)),
                (path("Health", "regen"), ComponentValue::Float(0.5)),
                (path("Health", "immune"), ComponentValue::Bool(false)),
                (path("Label", "text"), ComponentValue::Text("Hero".into())),
            ]),
        }),
        Command::Set {
            id: EntityId(7),
            add: vec!["Goal".into()],
            remove: vec!["Crate".into()],
            fields: BTreeMap::from([(path("Transform", "pos"), vec3(4.0, 0.5, 0.0))]),
        },
        Command::Despawn { id: EntityId(7) },
        Command::Diff {
            since: SnapshotId(1),
        },
        Command::Snapshot {},
        Command::Commit {
            snapshot: SnapshotId(1),
        },
        Command::Rollback {
            snapshot: SnapshotId(1),
        },
        Command::Simulate(Simulation {
            frames: 180,
            seed: 0,
            inputs: vec![],
            watch: vec![],
        }),
        Command::Simulate(Simulation {
            frames: 180,
            seed: 42,
            inputs: vec![span("MoveRight", 0, 180), span("Jump", 40, 41)],
            watch: vec!["Collision".into(), "Reached".into()],
        }),
        Command::Playtest(Playtest {
            frames: 180,
            inputs: vec![span("MoveRight", 0, 180)],
            watch: vec!["Reached".into()],
            variants: vec![
                Variant {
                    seed: 7,
                    inputs: vec![span("Jump", 40, 41)],
                },
                Variant::default(),
            ],
        }),
        Command::Capture(Capture {
            path: "shot.png".into(),
            from: Vec3::from([0.0, 8.0, 20.0]),
            at: Vec3::from([0.0, 1.0, 0.0]),
            ortho: None,
            size: [640, 360],
        }),
        Command::Capture(Capture {
            path: "map.png".into(),
            from: Vec3::from([0.0, 50.0, 0.0]),
            at: Vec3::from([0.0, 0.0, 0.0]),
            ortho: Some(12.0),
            size: [320, 320],
        }),
    ];
    let parsed: Vec<_> = include_str!("golden/commands.jsonl")
        .lines()
        .map(|line| Command::parse(line).unwrap())
        .collect();
    assert_eq!(parsed, expected);
}

#[test]
fn a_run_can_be_written_down_as_a_command() {
    let line = r#"{"cmd":"simulate","frames":120,"seed":18446744073709551615,"inputs":[["MoveRight",0,120],["\"é\"",45,46]],"watch":["Reached","\\"]}"#;
    let Command::Simulate(simulation) = Command::parse(line).unwrap() else {
        panic!("not a run");
    };
    assert_eq!(simulation.to_string(), line);
}

#[test]
fn malformed_commands_explain_themselves() {
    let messages: String = include_str!("golden/rejected.jsonl")
        .lines()
        .map(|line| format!("{}\n", Command::parse(line).unwrap_err()))
        .collect();
    assert_eq!(messages, include_str!("golden/rejected.txt"));
}

#[test]
fn schema_lists_components_and_field_types() {
    let schema = Components::from([
        ("Goal".into(), BTreeMap::new()),
        (
            "Health".into(),
            BTreeMap::from([
                ("current".into(), ComponentValue::Int(3)),
                ("immune".into(), ComponentValue::Bool(false)),
                ("regen".into(), ComponentValue::Float(0.0)),
            ]),
        ),
        (
            "Label".into(),
            BTreeMap::from([("text".into(), ComponentValue::Text(String::new()))]),
        ),
        (
            "Transform".into(),
            BTreeMap::from([("pos".into(), vec3(0.0, 0.0, 0.0))]),
        ),
    ]);
    assert_eq!(
        Response::Schema(schema).to_string(),
        include_str!("golden/schema.tsv")
    );
}

#[test]
fn rows_print_every_value_in_its_shortest_form() {
    let rows = [
        (1, vec3(0.0, 1.0, 0.0), ComponentValue::Float(0.5)),
        (2, vec3(-0.001, 2.999, 12.345), ComponentValue::Float(100.0)),
        (
            3,
            vec3(f32::NAN, f32::INFINITY, -7.25),
            ComponentValue::Int(-4),
        ),
        (4, vec3(10.0, 0.1, 0.0), ComponentValue::Bool(true)),
        (
            5,
            vec3(0.0, 0.0, 0.0),
            ComponentValue::Text("tab\there, line\nbreak, back\\slash".into()),
        ),
    ];
    let response = Response::Rows {
        select: vec![path("Transform", "pos"), path("Sample", "value")],
        rows: rows
            .map(|(id, pos, value)| Row {
                id: EntityId(id),
                values: vec![pos, value],
            })
            .into(),
    };
    assert_eq!(response.to_string(), include_str!("golden/rows.tsv"));
}

#[test]
fn rows_keep_the_header_when_nothing_matches() {
    let response = Response::Rows {
        select: vec![path("Transform", "pos")],
        rows: vec![],
    };
    assert_eq!(response.to_string(), include_str!("golden/rows_empty.tsv"));
}

#[test]
fn diff_marks_created_modified_and_removed_entities() {
    let response = Response::Diff(vec![
        Change::Spawned {
            id: EntityId(3),
            components: vec!["Player".into(), "Transform".into()],
        },
        Change::Modified {
            id: EntityId(7),
            added: vec!["Goal".into()],
            removed: vec!["Crate".into()],
            fields: vec![
                (path("Health", "current"), ComponentValue::Int(2)),
                (path("Transform", "pos"), vec3(4.0, 0.5, 0.0)),
            ],
        },
        Change::Despawned { id: EntityId(9) },
    ]);
    assert_eq!(response.to_string(), include_str!("golden/diff.tsv"));
}

/// A run in which everything happens that a trace can show.
fn eventful_run() -> Trace {
    let events = [
        (12, Event::Collision(EntityId(1), EntityId(2))),
        (48, Event::Trigger(EntityId(5), EntityId(1))),
        (
            48,
            Event::Signal {
                name: "Reached".into(),
                argument: "Goal".into(),
            },
        ),
        (48, Event::Sound("sounds/win.ogg".into())),
        (60, Event::Print("two\nlines".into())),
    ];
    Trace {
        events: events
            .map(|(frame, event)| TraceEvent { frame, event })
            .into(),
        failure: Some(Failure {
            code: "script_error",
            message: "frame 60: rules.luau:3: attempt to index nil".into(),
        }),
    }
}

#[test]
fn only_signals_have_names_that_are_not_reserved() {
    let mut events = eventful_run().events;
    events.retain(|it| !matches!(it.event, Event::Signal { .. }));
    let names: Vec<_> = events.iter().map(|it| it.event.name()).collect();
    assert_eq!(names, Event::RESERVED);
}

#[test]
fn trace_prints_one_event_per_line() {
    let response = Response::Trace(eventful_run());
    assert_eq!(response.to_string(), include_str!("golden/trace.tsv"));
}

#[test]
fn traces_print_one_run_per_line() {
    let quiet = Trace {
        events: vec![],
        failure: None,
    };
    let response = Response::Traces(vec![quiet, eventful_run()]);
    assert_eq!(response.to_string(), include_str!("golden/traces.tsv"));
}

#[test]
fn single_line_and_empty_responses() {
    let hit = Hit {
        id: EntityId(3),
        distance: 4.5,
        point: Vec3::from([0.0, 0.5, 0.0]),
    };
    assert_eq!(
        Response::Raycast(Some(hit)).to_string(),
        "hit\t3\t4.5\t0,0.5,0\n\n"
    );
    assert_eq!(Response::Raycast(None).to_string(), "\n");

    let error = Response::Error(Failure {
        code: "unknown_entity",
        message: "entity 9 does not exist".into(),
    });
    assert_eq!(
        Response::Snapshot(SnapshotId(1)).to_string(),
        "snapshot\t1\n\n"
    );
    assert_eq!(
        error.to_string(),
        "!\tunknown_entity\tentity 9 does not exist\n\n"
    );
    assert_eq!(Response::Diff(vec![]).to_string(), "\n");

    let captured = Response::Captured {
        path: "a\tb.png".into(),
        size: [640, 360],
    };
    assert_eq!(captured.to_string(), "capture\ta\\tb.png\t640\t360\n\n");
}
