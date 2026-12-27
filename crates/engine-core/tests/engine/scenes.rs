//! Saves and loads scene files. `golden/level.scene` is the specification of the format.

use std::{fs, path::Path};

use engine_core::{Frame, ScriptError, ScriptRuntime, Source};
use engine_protocol::Event;

use crate::memory::MemoryBackend;

type Engine = engine_core::Engine<MemoryBackend, Paths>;

const GOLDEN: &str = include_str!("../golden/level.scene");

/// Shows in the trace which scripts are active, and refuses those with `broken` in their path.
#[derive(Default)]
struct Paths(Vec<String>);

impl ScriptRuntime for Paths {
    fn read(&self, paths: &[String]) -> Result<Vec<Source>, ScriptError> {
        let sources = paths.iter().map(|path| Source {
            path: path.clone(),
            text: String::new(),
        });
        Ok(sources.collect())
    }

    fn begin(&mut self, scripts: &[Source], _seed: u64) -> Result<(), ScriptError> {
        let paths = scripts.iter().map(|it| it.path.clone());
        self.0 = paths.collect();
        match self.0.iter().find(|it| it.contains("broken")) {
            Some(path) => Err(ScriptError(format!("{path}:7: unexpected symbol"))),
            None => Ok(()),
        }
    }

    fn update(&mut self, frame: Frame) -> Result<(), ScriptError> {
        frame
            .events
            .extend(self.0.iter().cloned().map(Event::Print));
        Ok(())
    }

    fn react(&mut self, _frame: Frame, _contacts: &[Event]) -> Result<(), ScriptError> {
        Ok(())
    }
}

/// Runs commands that must succeed and returns the last response without its terminator.
fn run(engine: &mut Engine, commands: &[&str]) -> String {
    let mut last = String::new();
    for command in commands {
        last = engine.respond(command).to_string();
        assert!(!last.starts_with('!'), "{command}\n{last}");
    }
    last.trim_end().to_owned()
}

fn engine(commands: &[&str]) -> Engine {
    let mut engine = Engine::new(MemoryBackend::default(), Paths::default());
    run(&mut engine, commands);
    engine
}

/// A command about a file in the folder for the temporary files of tests.
fn file(command: &str, name: &str) -> (String, String) {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let path = path.to_str().unwrap().replace('\\', "/");
    (format!(r#"{{"cmd":"{command}","path":"{path}"}}"#), path)
}

fn save(engine: &mut Engine, name: &str) -> String {
    let (save, path) = file("save", name);
    assert_eq!(run(engine, &[&save]), "");
    fs::read_to_string(path).unwrap()
}

fn load(engine: &mut Engine, name: &str, source: &[u8]) -> String {
    let (load, path) = file("load", name);
    fs::write(&path, source).unwrap();
    let response = engine.respond(&load).to_string();
    response.trim_end().replace(&path, name)
}

/// All that a scene has. `Debug` tells every float apart, also 0 from -0.
fn everything(engine: &mut Engine) -> [String; 3] {
    let world = format!("{:?}", engine.state());
    let schema = run(engine, &[r#"{"cmd":"schema"}"#]);
    // Entities stay where they are, because this backend only moves the player while a key is held.
    let scripts = run(engine, &[r#"{"cmd":"simulate","frames":1,"watch":[]}"#]);
    [world, schema, scripts]
}

#[test]
fn a_scene_matches_the_golden_file_and_loads_back_exactly() {
    let mut original = engine(&[
        r#"{"cmd":"define","component":"Boss"}"#,
        r#"{"cmd":"define","component":"Enemy","fields":{"asleep":false,"home":[0,0.5,0],"hp":3,"name":"orc","speed":1.5}}"#,
        r#"{"cmd":"scripts","paths":["rules/score.luau","rules/last \"one\".luau"]}"#,
        r#"{"cmd":"spawn","add":["Player","Transform"],"fields":{"Health.regen":3}}"#,
        r#"{"cmd":"spawn"}"#,
        r#"{"cmd":"spawn","add":["Crate"]}"#,
        r#"{"cmd":"spawn","add":["Boss"],"fields":{"Enemy.asleep":true,"Enemy.hp":-9223372036854775808,"Enemy.name":"\"Ñu\" 🦀 # a=b\\c\ttab\nline\r\u0000\u0085","Enemy.speed":-0.0,"Enemy.home":[-0.0,0.1,1e-45]}}"#,
        r#"{"cmd":"spawn","fields":{"Enemy.name":"","Enemy.speed":3.4028235e38,"Transform.pos":[16777216,-1e16,0.33333334]}}"#,
        r#"{"cmd":"spawn"}"#,
        r#"{"cmd":"despawn","id":3}"#,
        r#"{"cmd":"despawn","id":6}"#,
    ]);
    let saved = save(&mut original, "golden.scene");
    assert!(saved == GOLDEN, "the scene now is:\n{saved}");

    let mut copy = engine(&[r#"{"cmd":"spawn","add":["Goal"]}"#]);
    assert_eq!(
        load(&mut copy, "golden_copy.scene", GOLDEN.as_bytes()),
        "~\t1\t+Health\t+Player\t+Transform\t-Goal\n+\t2\n+\t4\tBoss,Enemy\n+\t5\tEnemy,Transform"
    );
    assert_eq!(everything(&mut copy), everything(&mut original));
    assert_eq!(save(&mut copy, "golden.scene"), GOLDEN);
    assert_eq!(run(&mut copy, &[r#"{"cmd":"spawn"}"#]), "+\t7");
}

#[test]
fn what_people_write_by_hand_is_understood() {
    let by_hand = "\u{feff}corvus scene 1 \r\n\
        define entity hp=3\t# a component may have the name of a keyword\r\n\
        define Tag#1\r\n\
        script \"b#1.luau\" # runs first\r\n\
        script \"a.luau\"\r\n\
        next-id 4# the last line of the first part\r\n\
        entity 3\r\n\
        Transform pos = 1.50,+2,-0# in the air\r\n\
        \tentity\r\n\
        # entity 2 is gone\r\n\
        \r\n\
        entity 1\r\n\
        entity hp=5\r\n\
        Health regen= 2";
    let mut engine = engine(&[]);
    let response = load(&mut engine, "by_hand.scene", by_hand.as_bytes());
    assert_eq!(response, "+\t1\tHealth,entity\n+\t3\tTransform,entity");
    let tidy = "corvus scene 1\n\n\
        script \"b#1.luau\"\n\
        script \"a.luau\"\n\n\
        define Tag\n\
        define entity hp=3\n\n\
        next-id 4\n\n\
        entity 1\n  Health current=3 regen=2.0\n  entity hp=5\n\n\
        entity 3\n  Transform pos=1.5,2,-0\n  entity hp=3\n";
    assert_eq!(save(&mut engine, "by_hand.scene"), tidy);
}

#[test]
fn a_broken_scene_names_the_line_and_changes_nothing() {
    let level = [
        "corvus scene 1",
        "script \"rules.luau\"",
        "define Enemy hp=3 name=\"orc\" speed=1.5",
        "next-id 5",
        "entity 1",
        "  Enemy hp=7 name=\"elf\" speed=2.0",
        "  Transform pos=1,2,3",
        "entity 4",
        "  Goal",
        "  Model path=\"crate.glb\"",
    ];
    let values = "true, false, a number, x,y,z or \"text\"";
    let cases = [
        (
            1,
            "corvus scene 2",
            "only `corvus scene 1` can be read, not `corvus scene 2`",
        ),
        (
            1,
            "",
            "not a scene, the first line has to be `corvus scene 1`",
        ),
        (
            2,
            "script rules.luau",
            "expected \"text\", got `rules.luau`",
        ),
        (
            2,
            "script \"rules.luau",
            "a \" is missing at the end of the text",
        ),
        (
            2,
            r#"script "C:\rules.luau\""#,
            "a \" is missing at the end of the text",
        ),
        (
            2,
            r#"script "a\b.luau""#,
            "unknown escape in the text, where a backslash is written twice",
        ),
        (
            2,
            r#"script "\ud800""#,
            "unknown escape in the text, where a backslash is written twice",
        ),
        (
            2,
            r#"script "\u+041""#,
            "unknown escape in the text, where a backslash is written twice",
        ),
        (
            2,
            "script \"a.luau\" \"b.luau\"",
            "expected the line to end before `\"b.luau\"`",
        ),
        (
            2,
            "script \"broken.luau\"",
            "broken.luau:7: unexpected symbol",
        ),
        (3, "define Goal", "Goal is built in and cannot be redefined"),
        (
            3,
            "define Big-Boss",
            "`Big-Boss` is not a name: use letters, digits and _, starting with a letter",
        ),
        (
            3,
            "define Enemy a.b=1",
            "`a.b` is not a name: use letters, digits and _, starting with a letter",
        ),
        (3, "define Enemy speed=1e39", "Enemy.speed must be finite"),
        (3, "define Enemy hp", "expected field=value, got `hp`"),
        (3, "define Enemy hp=1 hp=2", "Enemy.hp appears twice"),
        (
            3,
            "defin Enemy",
            "expected `script`, `define` or `next-id`, got `defin`",
        ),
        (
            4,
            "entity 1",
            "expected `script`, `define` or `next-id`, got `entity`",
        ),
        (4, "next-id -5", "expected an id, got `-5`"),
        (
            4,
            "next-id 9007199254740993",
            "next-id cannot exceed 9007199254740992",
        ),
        (5, "Goal", "expected `entity`, got `Goal`"),
        (5, "entity", "expected an id, got ``"),
        (5, "entity 5", "entity 5 is not below next-id, which is 5"),
        (5, "define Friend", "define has no place below next-id"),
        (6, "Enemi hp=7", "component Enemi is not in the schema"),
        (
            6,
            "Enemy hp=7 mana=1",
            "field Enemy.mana is not in the schema",
        ),
        (6, "Enemy hp=7.0", "Enemy.hp expects int, got float"),
        (
            6,
            "Enemy name=elf",
            &format!("Enemy.name expects {values}, got `elf`"),
        ),
        (
            6,
            "Enemy hp=",
            &format!("Enemy.hp expects {values}, got ``"),
        ),
        (6, "Enemy speed=inf", "Enemy.speed must be finite"),
        (
            7,
            "Transform pos=1, 2, 3",
            &format!("Transform.pos expects {values}, got `1,`"),
        ),
        (
            7,
            "Transform pos=1,2,3,4",
            &format!("Transform.pos expects {values}, got `1,2,3,4`"),
        ),
        (7, "Transform pos=1,2,NaN", "Transform.pos must be finite"),
        (7, "Enemy hp=1", "entity 1 has Enemy twice"),
        (8, "entity 1", "entity 1 appears twice"),
        (9, "Health current=-1", "Health.current: must be 0 or more"),
        (10, "Model path=\"tree.glb\"", "tree.glb: does not exist"),
        (10, "Model", "Model.path: must name a .glb or .gltf file"),
    ];
    let mut engine = engine(&[
        r#"{"cmd":"define","component":"Enemy","fields":{"name":"rat"}}"#,
        r#"{"cmd":"scripts","paths":["old.luau"]}"#,
        r#"{"cmd":"spawn","add":["Enemy","Crate"]}"#,
    ]);
    let before = everything(&mut engine);
    for (line, replacement, problem) in cases {
        let mut lines = level;
        lines[line - 1] = replacement;
        let response = load(&mut engine, "broken.scene", lines.join("\n").as_bytes());
        assert_eq!(
            response,
            format!("!\tscene_error\tbroken.scene:{line}: {problem}")
        );
        assert_eq!(everything(&mut engine), before, "{replacement}");
    }

    let unfinished = level[..3].join("\n");
    let response = load(&mut engine, "broken.scene", unfinished.as_bytes());
    let problem = "the scene ends without a next-id";
    assert_eq!(
        response,
        format!("!\tscene_error\tbroken.scene:3: {problem}")
    );

    let latin_1 = [level[..5].join("\n").as_bytes(), b"\nEnemy name=\"\xd1u\""].concat();
    let response = load(&mut engine, "broken.scene", &latin_1);
    let problem = "this is not UTF-8 text";
    assert_eq!(
        response,
        format!("!\tscene_error\tbroken.scene:6: {problem}")
    );
    assert_eq!(everything(&mut engine), before);

    // The same file loads without the mistakes.
    let response = load(&mut engine, "broken.scene", level.join("\n").as_bytes());
    assert!(!response.starts_with('!'), "{response}");
}

#[test]
fn saving_replaces_scenes_and_nothing_else() {
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#]);
    let first = save(&mut engine, "replaced.scene");
    run(&mut engine, &[r#"{"cmd":"spawn"}"#]);
    assert_ne!(save(&mut engine, "replaced.scene"), first);

    let (save, path) = file("save", "precious.luau");
    let no_scene = "not a scene, the first line has to be `corvus scene 1`";
    let newer = "only `corvus scene 1` can be read, not `corvus scene 2`";
    for (precious, problem) in [
        ("function update() end", no_scene),
        ("", no_scene),
        ("corvus scene 2\nnext-id 1", newer),
    ] {
        fs::write(&path, precious).unwrap();
        let expected = format!("{problem}, so the file was kept");
        let response = engine.respond(&save).to_string();
        assert_eq!(response, format!("!\tscene_error\t{path}: {expected}\n\n"));
        assert_eq!(fs::read_to_string(&path).unwrap(), precious);
    }

    let (save, path) = file("save", "no such folder/level.scene");
    let response = engine.respond(&save).to_string();
    let expected = "its folder does not exist";
    assert_eq!(response, format!("!\tscene_error\t{path}: {expected}\n\n"));
}

#[test]
fn load_and_save_agree_on_what_is_a_scene() {
    let mut engine = engine(&[]);
    let (save, path) = file("save", "header.scene");
    let mut accepts = |source: &[u8]| {
        let loaded = !load(&mut engine, "header.scene", source).starts_with('!');
        let saved = !engine.respond(&save).to_string().starts_with('!');
        assert_ne!(saved, fs::read(&path).unwrap() == source);
        [loaded, saved]
    };
    for header in [
        "corvus scene 1\r",
        "  corvus scene 1",
        "\u{feff}corvus scene 1",
        "\u{feff}\t\u{3000}corvus scene 1\u{a0} \r",
        &format!("{:9999}corvus scene 1{:9999}", "", ""),
    ] {
        let source = format!("{header}\nnext-id 7");
        assert_eq!(accepts(source.as_bytes()), [true, true], "{header:?}");
    }
    for header in [
        b"corvus scene planning notes".as_slice(),
        b"corvus scene 2",
        b"corvus scene 10",
        b"corvus scene 1 # notes",
        b"corvus scene 1\xff",
        b"corvus scene 1\rnotes",
        b"corvus scene",
        b"\ncorvus scene 1",
        b"\xef\xbb\xbf\xef\xbb\xbfcorvus scene 1",
        b" \xef\xbb\xbfcorvus scene 1",
    ] {
        let source = [header, b"\nnext-id 7"].concat();
        let name = String::from_utf8_lossy(header);
        assert_eq!(accepts(&source), [false, false], "{name:?}");
    }
    // A broken scene can be replaced, wherever the mistake is.
    for source in [b"corvus scene 1".as_slice(), b"corvus scene 1\n\xff"] {
        assert_eq!(accepts(source), [false, true]);
    }
}

#[test]
fn a_save_that_fails_keeps_the_previous_scene_and_whatever_is_in_the_way() {
    let mut engine = engine(&[r#"{"cmd":"spawn"}"#]);
    let first = save(&mut engine, "interrupted.scene");
    let (save, path) = file("save", "interrupted.scene");
    let draft = format!("{path}.{}.tmp", std::process::id());
    assert!(!Path::new(&draft).exists());
    run(&mut engine, &[r#"{"cmd":"spawn"}"#]);

    let problem = "already exists, and save needs this path for its draft";
    let refused = format!("!\tscene_error\t{draft}: {problem}\n\n");
    fs::write(&draft, "unrelated").unwrap();
    assert_eq!(engine.respond(&save).to_string(), refused);
    assert_eq!(fs::read_to_string(&draft).unwrap(), "unrelated");
    fs::remove_file(&draft).unwrap();
    fs::create_dir(&draft).unwrap();
    assert_eq!(engine.respond(&save).to_string(), refused);
    fs::remove_dir(&draft).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), first);

    // No file can be renamed to an empty path, so this fails once the draft is written.
    let response = engine.respond(r#"{"cmd":"save","path":""}"#).to_string();
    assert!(response.starts_with("!\tscene_error\t: "), "{response}");
    let draft = format!(".{}.tmp", std::process::id());
    assert!(!Path::new(&draft).exists());
}

#[test]
fn a_spawn_past_the_last_id_changes_nothing_and_every_world_can_be_saved() {
    let spawn = r#"{"cmd":"spawn","add":["Crate"]}"#;
    let refused = "!\tout_of_ids\tno ids are left below 9007199254740992: save the scene, lower \
        next-id and the ids above it, and load it\n\n";
    let full = "corvus scene 1\n\nnext-id 9007199254740992\n";
    let mut engine = engine(&[]);
    load(&mut engine, "last_id.scene", full.as_bytes());
    let before = everything(&mut engine);
    assert_eq!(engine.respond(spawn).to_string(), refused);
    assert_eq!(everything(&mut engine), before);
    assert_eq!(save(&mut engine, "last_id.scene"), full);

    let one_left = b"corvus scene 1\nnext-id 9007199254740991";
    load(&mut engine, "last_id.scene", one_left);
    assert_eq!(run(&mut engine, &[spawn]), "+\t9007199254740991\tCrate");
    let before = everything(&mut engine);
    assert_eq!(engine.respond(spawn).to_string(), refused);
    assert_eq!(everything(&mut engine), before);
    let saved = save(&mut engine, "last_id.scene");
    assert_eq!(saved, format!("{full}\nentity 9007199254740991\n  Crate\n"));
    assert_eq!(load(&mut engine, "last_id.scene", saved.as_bytes()), "");
    assert_eq!(everything(&mut engine), before);
}

#[test]
fn a_rollback_undoes_a_load_except_for_the_scripts() {
    let mut engine = engine(&[
        r#"{"cmd":"define","component":"Friend","fields":{"mood":1}}"#,
        r#"{"cmd":"scripts","paths":["old.luau"]}"#,
        r#"{"cmd":"spawn","add":["Friend"]}"#,
        r#"{"cmd":"snapshot"}"#,
    ]);
    let [world, schema, old_scripts] = everything(&mut engine);
    load(&mut engine, "undone.scene", GOLDEN.as_bytes());
    let [_, _, new_scripts] = everything(&mut engine);
    let rollback = r#"{"cmd":"rollback","snapshot":1}"#;
    run(&mut engine, &[r#"{"cmd":"diff","since":1}"#, rollback]);
    assert_eq!(
        everything(&mut engine),
        [world.clone(), schema.clone(), new_scripts]
    );

    run(&mut engine, &[r#"{"cmd":"scripts","paths":["old.luau"]}"#]);
    assert_eq!(everything(&mut engine), [world, schema, old_scripts]);
}
