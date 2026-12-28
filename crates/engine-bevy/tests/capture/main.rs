//! Looks at the pictures that `capture` writes. Without a GPU, checks that it says so instead.

#![allow(clippy::unwrap_used)]

mod models;

use std::{
    fs,
    io::Cursor,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
};

use engine_bevy::BevyBackend;

type Engine = engine_core::Engine<BevyBackend, ()>;
type Pixel = [u8; 3];

/// 10 m high and 10 pixels per meter, with the origin in the middle.
const FRONT: &str = r#""from":[0,0,20],"at":[0,0,0],"ortho":10,"size":[100,100]"#;
const TOP: &str = r#""from":[0,20,0],"at":[0,0,0],"ortho":10,"size":[100,100]"#;

#[derive(PartialEq)]
struct Picture {
    width: usize,
    pixels: Vec<Pixel>,
}

impl Picture {
    fn at(&self, x: usize, y: usize) -> Pixel {
        self.pixels[y * self.width + x]
    }

    /// Whether something was drawn there. Nothing ever is in the corner of these pictures.
    fn shows(&self, x: usize, y: usize) -> bool {
        self.at(x, y) != self.at(0, 0)
    }

    /// First column, first row, last column and last row that show something.
    fn extent(&self) -> [usize; 4] {
        let all = (0..self.pixels.len()).map(|i| (i % self.width, i / self.width));
        all.filter(|&(x, y)| self.shows(x, y)).fold(
            [usize::MAX, usize::MAX, 0, 0],
            |[left, top, right, bottom], (x, y)| {
                [left.min(x), top.min(y), right.max(x), bottom.max(y)]
            },
        )
    }
}

/// Lets one test at a time draw, until its thread ends. WARP, which draws on a Windows without a GPU,
/// sometimes crashes when several threads have a device each.
fn take_turn() {
    static TURN: Mutex<()> = Mutex::new(());
    thread_local! {
        static TAKEN: MutexGuard<'static, ()> =
            TURN.lock().unwrap_or_else(PoisonError::into_inner);
    }
    TAKEN.with(|_| ());
}

fn engine(commands: &[&str]) -> Engine {
    take_turn();
    let mut engine = Engine::new(BevyBackend::default(), ());
    run(&mut engine, commands);
    engine
}

/// Runs commands that must succeed and returns the last response.
fn run(engine: &mut Engine, commands: &[&str]) -> String {
    let mut last = String::new();
    for command in commands {
        last = engine.respond(command).to_string();
        assert!(!last.starts_with('!'), "{command}\n{last}");
    }
    last
}

/// `name` keeps tests out of each other's files.
fn path_of(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    path.to_str().unwrap().replace('\\', "/")
}

/// Nothing on a machine that cannot draw.
fn capture(engine: &mut Engine, name: &str, view: &str) -> Option<Picture> {
    let path = path_of(name);
    let _ = fs::remove_file(&path);
    let response = engine.respond(&format!(r#"{{"cmd":"capture","path":"{path}",{view}}}"#));
    let response = response.to_string();
    if response.starts_with("!\tno_gpu\tcapture needs a GPU: ") {
        assert!(!fs::exists(&path).unwrap());
        return None;
    }
    assert!(response.starts_with("capture\t"), "{response}");
    let mut reader = png::Decoder::new(Cursor::new(fs::read(&path).unwrap()))
        .read_info()
        .unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    assert_eq!(
        response,
        format!("capture\t{path}\t{}\t{}\n\n", info.width, info.height)
    );
    assert_eq!(info.color_type, png::ColorType::Rgb);
    Some(Picture {
        width: info.width as usize,
        pixels: bytes.as_chunks().0.to_vec(),
    })
}

#[test]
fn an_orthographic_view_is_to_scale() {
    let shapes = [
        (r#""Collider.size":[2,4,1]"#, [40, 30, 59, 69]),
        (
            r#""Collider.size":[2,1,1],"Transform.scale":[1,2,1]"#,
            [40, 40, 59, 59],
        ),
        (
            r#""Collider.size":[2,4,1],"Transform.rot":[0,0,90]"#,
            [30, 40, 69, 59],
        ),
        (
            r#""Collider.size":[2,4,1],"Transform.pos":[1,2,0]"#,
            [50, 10, 69, 49],
        ),
        (
            r#""Collider.size":[2,2,2],"Collider.shape":"sphere""#,
            [40, 40, 59, 59],
        ),
        (
            r#""Collider.size":[2,4,2],"Collider.shape":"capsule""#,
            [40, 30, 59, 69],
        ),
    ];
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#]);
    for (fields, extent) in shapes {
        run(
            &mut engine,
            &[
                r#"{"cmd":"set","id":1,"remove":["Collider","Transform"]}"#,
                &format!(r#"{{"cmd":"set","id":1,"fields":{{{fields}}}}}"#),
            ],
        );
        let Some(picture) = capture(&mut engine, "scale.png", FRONT) else {
            return;
        };
        assert_eq!(picture.pixels.len(), 100 * 100);
        assert_eq!(picture.extent(), extent, "{fields}");
        let [left, top, ..] = extent;
        let is_round = fields.contains("shape");
        assert_eq!(picture.shows(left + 1, top + 1), !is_round, "{fields}");
    }
}

#[test]
fn a_perspective_view_shrinks_what_is_far() {
    let mut engine = engine(&[
        r#"{"cmd":"spawn","fields":{"Transform.pos":[-2,0,0]}}"#,
        r#"{"cmd":"set","id":1,"add":["Collider"]}"#,
        r#"{"cmd":"spawn","add":["Collider"],"fields":{"Transform.pos":[4,0,-10]}}"#,
    ]);
    let view = r#""from":[0,0,10],"at":[0,0,0]"#;
    let Some(picture) = capture(&mut engine, "perspective.png", view) else {
        return;
    };
    assert_eq!((picture.width, picture.pixels.len()), (640, 640 * 360));
    let width =
        |columns: std::ops::Range<usize>| columns.filter(|&x| picture.shows(x, 180)).count();
    let (near, far) = (width(0..320), width(320..640));
    assert!(far > 10 && near > far * 3 / 2, "{near} {far}");
}

#[test]
fn a_view_from_above_has_x_to_the_right_and_forward_up() {
    let mut engine =
        engine(&[r#"{"cmd":"spawn","fields":{"Collider.size":[2,1,1],"Transform.pos":[3,0,-2]}}"#]);
    if let Some(picture) = capture(&mut engine, "above.png", TOP) {
        assert_eq!(picture.extent(), [70, 25, 89, 34]);
    }
}

#[test]
fn bodies_are_told_apart_and_sensors_are_seen_through() {
    let mut engine = engine(&[
        r#"{"cmd":"spawn","fields":{"Collider.size":[8,1,8],"Transform.pos":[0,-0.5,0]}}"#,
        r#"{"cmd":"spawn","add":["Collider"],"fields":{"Transform.pos":[-2,0.5,0]}}"#,
        r#"{"cmd":"spawn","add":["Collider","RigidBody"],"fields":{"Transform.pos":[-1,0.5,0]}}"#,
        r#"{"cmd":"spawn","add":["Collider","RigidBody"],"fields":{"Transform.pos":[0,0.5,0]}}"#,
        r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Collider.size":[2,3,1],"Transform.pos":[0.5,1.5,2]}}"#,
    ]);
    let Some(picture) = capture(&mut engine, "colors.png", FRONT) else {
        return;
    };
    let mut colors = [
        picture.at(0, 0),
        picture.at(20, 55), // The ground.
        picture.at(30, 45),
        picture.at(40, 45),
        picture.at(50, 45), // The last box, behind the sensor.
        picture.at(60, 45), // Only the sensor.
    ];
    // An entity keeps its color, whatever happens to the others.
    run(
        &mut engine,
        &[
            r#"{"cmd":"despawn","id":5}"#,
            r#"{"cmd":"despawn","id":2}"#,
            r#"{"cmd":"simulate","frames":1,"watch":[]}"#,
        ],
    );
    let alone = capture(&mut engine, "colors.png", FRONT).unwrap();
    assert_eq!(alone.at(40, 45), colors[3]);
    assert_ne!(alone.at(50, 45), colors[4]);
    assert!(!alone.shows(60, 45) && !alone.shows(30, 45));

    colors.sort();
    let distance = |a: Pixel, b: Pixel| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max();
    for (i, &a) in colors.iter().enumerate() {
        for &b in &colors[i + 1..] {
            assert!(distance(a, b) > Some(15), "{a:?} {b:?}");
        }
    }
}

#[test]
fn a_picture_does_not_depend_on_earlier_ones() {
    let level = [
        r#"{"cmd":"spawn","fields":{"Collider.size":[8,1,8],"Transform.pos":[0,-0.5,0]}}"#,
        r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Transform.pos":[-2,0.5,0]}}"#,
        r#"{"cmd":"spawn","add":["RigidBody"],"fields":{"Collider.shape":"capsule","Collider.size":[1,2,1],"Transform.pos":[2,1,0]}}"#,
    ];
    let view = r#""from":[3,4,9],"at":[0,0,0],"size":[160,90]"#;
    let mut fresh = engine(&level);
    let Some(expected) = capture(&mut fresh, "fresh.png", view) else {
        return;
    };
    // Each command needs shaders that the pictures before it did not.
    let mut used = engine(&[]);
    capture(&mut used, "used.png", FRONT);
    for command in level {
        run(&mut used, &[command]);
        capture(&mut used, "used.png", FRONT);
    }
    let picture = capture(&mut used, "used.png", view).unwrap();
    assert!(picture == expected);
}

/// Every place where a capture could leave a trace, next to a session that never captures.
#[test]
fn a_capture_changes_no_simulation() {
    let level = [
        r#"{"cmd":"spawn","fields":{"Collider.size":[40,1,40],"Transform.pos":[0,-0.5,0]}}"#,
        r#"{"cmd":"spawn","add":["Controller"],"fields":{"Collider.shape":"capsule","Collider.size":[0.6,1.8,0.6],"Transform.pos":[0,0.9,0]}}"#,
        r#"{"cmd":"spawn","add":["RigidBody","Collider"],"fields":{"Transform.pos":[3,0.6,0],"Transform.rot":[10,20,30]}}"#,
        r#"{"cmd":"spawn","add":["RigidBody","Collider"],"fields":{"Transform.pos":[3.3,1.9,0.1],"Transform.rot":[0,40,5]}}"#,
        r#"{"cmd":"spawn","fields":{"Collider.sensor":true,"Transform.pos":[5,0.5,0]}}"#,
    ];
    let steps = [
        r#"{"cmd":"snapshot"}"#,
        r#"{"cmd":"simulate","frames":120,"inputs":[["MoveRight",0,120]],"watch":["Collision","Trigger"]}"#,
        r#"{"cmd":"simulate","frames":60,"inputs":[["MoveRight",0,60],["Jump",9,10]],"watch":["Collision","Trigger"]}"#,
        r#"{"cmd":"rollback","snapshot":1}"#,
        r#"{"cmd":"simulate","frames":60,"watch":["Collision"]}"#,
        r#"{"cmd":"spawn"}"#,
    ];
    let play = |looks: bool| {
        let mut engine = engine(&level);
        let mut transcript = String::new();
        for step in steps {
            if looks {
                capture(&mut engine, "unchanged.png", FRONT);
            }
            // `Debug` prints floats with every significant digit and the sign of zero.
            transcript += &format!("{}{:?}\n", run(&mut engine, &[step]), engine.state());
        }
        transcript
    };
    let undisturbed = play(false);
    assert!(undisturbed.contains("Collision(2,3)"));
    assert_eq!(play(true), undisturbed);
}

#[test]
fn a_world_that_broke_down_can_still_be_looked_at() {
    let needle = r#"{"cmd":"spawn","add":["RigidBody"],"fields":{"Collider.size":[0.001,100000,0.001],"RigidBody.spin":[100000,100000,0]}}"#;
    let mut engine = engine(&[r#"{"cmd":"spawn","add":["Collider"]}"#, needle, needle]);
    let trace = engine.respond(r#"{"cmd":"simulate","frames":60,"watch":[]}"#);
    assert!(trace.to_string().contains("physics_error"), "{trace}");
    if let Some(picture) = capture(&mut engine, "broken.png", FRONT) {
        assert!(picture.shows(50, 50));
    }
}

#[test]
fn a_failed_write_names_the_path() {
    let mut engine = engine(&[r#"{"cmd":"spawn","add":["Collider"]}"#]);
    if capture(&mut engine, "write.png", FRONT).is_none() {
        return;
    }
    let command = r#"{"cmd":"capture","path":"no/such/folder.png","from":[0,0,9],"at":[0,0,0]}"#;
    let response = engine.respond(command).to_string();
    assert!(
        response.starts_with("!\twrite_error\tno/such/folder.png: "),
        "{response}"
    );
    assert!(capture(&mut engine, "write.png", FRONT).is_some());
}
