//! Runs Luau scripts against the real physics backend.

#![allow(clippy::unwrap_used)]

use std::{fs, path::PathBuf, time::Instant};

use engine_bevy::BevyBackend;
use engine_core::ScriptRuntime;
use engine_protocol::{Command, Event};
use engine_scripting::LuauRuntime;

type Engine = engine_core::Engine<BevyBackend, LuauRuntime>;

const GROUND: &str =
    r#"{"cmd":"spawn","fields":{"Collider.size":[40,1,40],"Transform.pos":[0,-0.5,0]}}"#;
const CRATE: &str = r#"{"cmd":"spawn","add":["RigidBody","Collider","Enemy"],"fields":{"Transform.pos":[0,0.5,0]}}"#;
const ENEMY: &str = r#"{"cmd":"define","component":"Enemy","fields":{"hp":3,"name":"orc"}}"#;

/// A script file that a test may rewrite.
struct File(PathBuf);

impl File {
    fn new(name: &str, source: &str) -> Self {
        let file = Self(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name));
        file.write(source);
        file
    }

    fn write(&self, source: &str) {
        fs::write(&self.0, source).unwrap();
    }

    fn path(&self) -> String {
        self.0.to_str().unwrap().replace('\\', "/")
    }
}

fn run(engine: &mut Engine, commands: &[&str]) -> String {
    let mut last = String::new();
    for command in commands {
        last = engine.respond(command).to_string();
    }
    last.trim_end().to_owned()
}

fn load(engine: &mut Engine, files: &[&File]) -> String {
    let paths: Vec<_> = files.iter().map(|it| format!("{:?}", it.path())).collect();
    let command = format!(r#"{{"cmd":"scripts","paths":[{}]}}"#, paths.join(","));
    run(engine, &[&command])
}

/// An entity 1 that is the ground, an entity 2 that is a crate lying on it, and one script.
fn scene(file: &File) -> Engine {
    let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
    run(&mut engine, &[ENEMY, GROUND, CRATE]);
    assert_eq!(load(&mut engine, &[file]), "");
    engine
}

fn simulate(frames: u32, seed: u64) -> String {
    format!(
        r#"{{"cmd":"simulate","frames":{frames},"seed":{seed},"inputs":[["Fire",1,2]],"watch":["Collision","Trigger","Hit"]}}"#
    )
}

#[test]
fn an_edited_script_takes_effect_without_a_restart() {
    let hit = |amount: u32| {
        format!(
            r#"function update() world.set(2, "Enemy.hp", world.get(2, "Enemy.hp") + {amount}) end"#
        )
    };
    let hp = r#"{"cmd":"query","select":["Enemy.hp"]}"#;
    let file = File::new("reload.luau", &hit(1));
    let mut engine = scene(&file);
    run(&mut engine, &[&simulate(10, 0)]);
    assert_eq!(run(&mut engine, &[hp]), "id\tEnemy.hp\n2\t13");

    file.write(&hit(100));
    run(&mut engine, &[&simulate(10, 0)]);
    assert_eq!(run(&mut engine, &[hp]), "id\tEnemy.hp\n2\t1013");

    file.write("function update(");
    let before = engine.state();
    let error = run(&mut engine, &[&simulate(10, 0)]);
    assert!(error.starts_with("!\tscript_error\t"), "{error}");
    assert_eq!(engine.state(), before);

    file.write(&hit(0));
    assert_eq!(run(&mut engine, &[&simulate(10, 0)]), "0\tCollision(1,2)");
}

#[test]
fn the_readme_script_runs() {
    let readme = include_str!("../../../README.md");
    let (_, rest) = readme.split_once("```lua\n").unwrap();
    let file = File::new("readme.luau", rest.split_once("```").unwrap().0);
    let mut engine = scene(&file);
    let define = r#"{"cmd":"define","component":"Enemy","fields":{"hp":3,"speed":1.5}}"#;
    let trace = run(&mut engine, &[define, &simulate(60, 0)]);
    assert_eq!(trace, "0\tCollision(1,2)");
    let velocity = r#"{"cmd":"query","select":["RigidBody.vel"],"with":["Enemy"]}"#;
    let row = run(&mut engine, &[velocity]);
    assert!(row.contains("\n2\t1."), "{row}");
}

#[test]
fn a_reload_takes_less_than_ten_milliseconds() {
    let file = File::new(
        "speed.luau",
        include_str!("../../../examples/platformer.luau"),
    );
    let mut scripts = LuauRuntime::default();
    let fastest = (0..10).map(|_| {
        let start = Instant::now();
        let sources = scripts.read(&[file.path()]).unwrap();
        scripts.begin(&sources, 0).unwrap();
        start.elapsed().as_millis()
    });
    // The fastest of several, because a busy machine can delay any single one.
    assert!(fastest.min().unwrap() < 10);
}

#[test]
fn scripts_read_write_spawn_and_react() {
    let file = File::new(
        "api.luau",
        r#"
        function update(dt, frame)
            if frame == 0 then
                local id = world.spawn({
                    Transform = { pos = vector.create(0, 5, 0) },
                    Enemy = { name = "bat" },
                })
                world.add(id, "Collider")
                world.set(id, "Enemy.hp", 0 * -1)
                print(id, world.get(id, "Enemy.name"), world.get(id, "Enemy.hp"), world.get(id, "Transform.pos").y)
                print(world.raycast(vector.create(0, 9, 0), vector.create(0, -1, 0)))
                print(world.raycast(vector.create(0, 9, 0), vector.create(0, 1, 0)))
                print(world.raycast(vector.create(0, 5, 0), vector.create(0, -1, 0), nil, id))
                print(world.raycast(vector.create(0, 5, 0), vector.create(0, -1, 0), 1, id))
                print(#world.query(), #world.query("Enemy"), #world.query("Enemy", "RigidBody"))
            elseif held("Fire") then
                world.despawn(3)
                world.remove(2, "Enemy")
                print(world.has(2, "Enemy"), world.get(2, "Enemy.hp"), world.has(3, "Enemy"))
            end
        end

        function on_collision(a, b)
            signal("Hit", b)
            signal("Unwatched")
            world.set(b, "RigidBody.vel", { 0, 3, 0 })
        end
        "#,
    );
    let trace = run(&mut scene(&file), &[&simulate(3, 0)]);
    assert_eq!(
        trace.lines().collect::<Vec<_>>(),
        [
            "0\tprint\t3 bat 0 5",
            "0\tprint\t3 3.5 0,5.5,0",
            "0\tprint\tnil nil nil",
            "0\tprint\t2 4 0,1,0",
            "0\tprint\tnil nil nil",
            "0\tprint\t3 2 1",
            "0\tCollision(1,2)",
            "0\tHit(2)",
            "1\tprint\tfalse nil false",
        ]
    );
}

#[test]
fn mistakes_are_explained_where_they_happen() {
    let cases = [
        (
            "function update(\n",
            "2: Expected identifier when parsing variable name, got <eof>",
        ),
        ("local x = nil\nx.y = 1", "2: attempt to index nil with 'y'"),
        (
            "while true do end",
            "1: too much work for one frame, is there an endless loop?",
        ),
        (
            "world.get(2, 'Enemy.hp')",
            "1: world.get only works while update, on_collision or on_trigger runs",
        ),
        (
            "print('hi')",
            "1: print only works while update, on_collision or on_trigger runs",
        ),
        (
            "function on_hit() end",
            " nothing calls on_hit, the callbacks are on_collision, on_trigger, update",
        ),
        (
            "math.floor = print",
            "1: attempt to modify a readonly table",
        ),
        ("world.get = print", "1: attempt to modify a readonly table"),
        (
            "getmetatable(world).__index = print",
            "1: attempt to modify a readonly table",
        ),
        (
            "local shared = getmetatable(getfenv()).__index\ngetmetatable(shared).__index = {}",
            "2: attempt to modify a readonly table",
        ),
        ("print(os.clock())", "1: attempt to index nil with 'clock'"),
        ("require('other')", "1: attempt to call a nil value"),
    ];
    let file = File::new("load_errors.luau", "");
    let mut engine = scene(&file);
    for (source, message) in cases {
        file.write(source);
        let expected = format!("!\tscript_error\t{}:{message}", file.path());
        assert_eq!(load(&mut engine, &[&file]), expected, "{source}");
    }

    let cases = [
        ("error('boom')", "boom"),
        (
            "while true do pcall(function() while true do end end) end",
            "too much work for one frame, is there an endless loop?",
        ),
        (
            "while true do world.spawn() end",
            "too much work for one frame, is there an endless loop?",
        ),
        (
            "world.find('Enemy')",
            "world.find does not exist, use one of add, despawn, get, has, query, raycast, remove, set, spawn",
        ),
        (
            "world.get(nil, 'Enemy.hp')",
            "expected an entity id, got nil",
        ),
        (
            "world.get(2, 'hp')",
            "`hp` is not a field path like `Transform.pos`",
        ),
        (
            "world.raycast(vector.zero, vector.one, 1, vector.zero)",
            "expected an entity id, got 0,0,0",
        ),
        ("world.set(9, 'Enemy.hp', 1)", "entity 9 does not exist"),
        (
            "world.set(2, 'Enemy.hp', 1.5)",
            "Enemy.hp expects int, got float",
        ),
        (
            "world.set(2, 'Enemy.hp', nil)",
            "expected a boolean, a number, a string or a vector, got nil",
        ),
        (
            "world.set(2, 'Transform.pos', vector.one / 0)",
            "Transform.pos must be finite",
        ),
        (
            "world.set(2, 'Model.path', 'no/crate.glb')",
            "no/crate.glb: does not exist",
        ),
        ("sound('no/win.ogg')", "no/win.ogg: does not exist"),
        (
            "world.spawn({ Model = {} })",
            "Model.path: must name a .glb or .gltf file",
        ),
        (
            "world.add(2, 'Ghost')",
            "component Ghost is not in the schema",
        ),
        (
            "world.spawn({ 'Enemy' })",
            "expected components such as { Transform = { pos = vector.zero } }, got table",
        ),
        (
            "world.spawn({ Enemy = { hp = {} } })",
            "Enemy.hp: expected a boolean, a number, a string or a vector, got table",
        ),
    ];
    for (source, message) in cases {
        file.write(&format!(
            "function update(dt, frame)\nif frame == 1 then\n{source}\nend end"
        ));
        let mut engine = scene(&file);
        let expected = format!(
            "0\tCollision(1,2)\n!\tscript_error\tframe 1: {}:3: {message}",
            file.path()
        );
        assert_eq!(run(&mut engine, &[&simulate(3, 0)]), expected, "{source}");
    }
}

#[test]
fn a_sound_is_an_event_on_the_frame_that_plays_it() {
    let sound = |name: &str, content: &[u8]| {
        let path = format!("{}/{name}", env!("CARGO_TARGET_TMPDIR")).replace('\\', "/");
        fs::write(&path, content).unwrap();
        path
    };
    let wav = sound("hit.wav", b"RIFF\x24\0\0\0WAVEfmt ");
    let page = [&b"OggS"[..], &[0; 24]].concat();
    let ogg = sound("win.ogg", &[&page, &b"\x01vorbis"[..]].concat());
    let file = File::new(
        "sounds.luau",
        &format!(
            "function update(dt, frame) if frame == 7 then sound('{ogg}') end end
            function on_collision() sound('{wav}') end"
        ),
    );
    let mut engine = scene(&file);
    let mut play = |watch: &str| {
        let simulate = format!(r#"{{"cmd":"simulate","frames":10,"watch":[{watch}]}}"#);
        run(&mut engine, &[&simulate])
    };
    assert_eq!(play(""), "");
    assert_eq!(
        play(r#""Sound""#),
        format!("0\tSound({wav})\n7\tSound({ogg})")
    );

    // Ogg files may also hold Opus, which starts another way.
    let opus = sound("opus.ogg", &[&page, &b"OpusHead"[..]].concat());
    let folder = env!("CARGO_TARGET_TMPDIR").replace('\\', "/");
    let mut cases = vec![
        (opus, "is neither a WAV nor an Ogg Vorbis file"),
        (
            sound("empty.wav", b""),
            "is neither a WAV nor an Ogg Vorbis file",
        ),
        (folder, "is not a file"),
    ];
    if cfg!(windows) {
        let far = "//localhost/share/win.ogg".to_owned();
        cases.push((far, "must be on a disk of this machine"));
    }
    for (path, reason) in cases {
        file.write(&format!("function update() sound('{path}') end"));
        assert_eq!(
            run(&mut engine, &[&simulate(3, 0)]),
            format!(
                "!\tscript_error\tframe 0: {}:1: {path}: {reason}",
                file.path()
            )
        );
    }
}

#[test]
fn a_signal_cannot_pass_for_an_event_of_the_engine() {
    let wav = format!("{}/real.wav", env!("CARGO_TARGET_TMPDIR")).replace('\\', "/");
    fs::write(&wav, b"RIFF\x24\0\0\0WAVEfmt ").unwrap();
    let file = File::new("names.luau", "");
    let mut engine = scene(&file);
    let mut play = |call: &str| {
        file.write(&format!("function update() {call} end"));
        let simulate = r#"{"cmd":"simulate","frames":1,"watch":["Sound","Hit"]}"#;
        run(&mut engine, &[simulate])
    };
    let failure = |reason: &str| {
        let path = file.path();
        format!("!\tscript_error\tframe 0: {path}:1: {reason}")
    };

    assert_eq!(play(&format!("sound('{wav}')")), format!("0\tSound({wav})"));
    assert_eq!(
        play("sound('no/hit.wav')"),
        failure("no/hit.wav: does not exist")
    );
    for path in [&*wav, "no/hit.wav"] {
        assert_eq!(
            play(&format!("signal('Hit', '{path}')")),
            format!("0\tHit({path})")
        );
        for name in Event::RESERVED {
            assert_eq!(
                play(&format!("signal('{name}', '{path}')")),
                failure(&format!(
                    "{name} is an event of the engine, give the signal a name other than \
                     Collision, Trigger, Sound, print"
                ))
            );
        }
        assert_eq!(play(&format!("pcall(signal, 'Sound', '{path}')")), "");
    }
}

#[test]
fn errors_without_a_line_still_name_the_file() {
    let file = File::new(
        "no_line.luau",
        "local t = {}\nfunction update() while true do t[#t + 1] = string.rep('x', 1e6) .. #t end end",
    );
    let trace = run(&mut scene(&file), &[&simulate(3, 0)]);
    let expected = format!(
        "!\tscript_error\tframe 0: {}: memory error: not enough memory",
        file.path()
    );
    assert_eq!(trace.lines().last(), Some(&*expected));
}

#[test]
fn a_saved_function_acts_on_the_frame_that_calls_it() {
    let file = File::new(
        "saved.luau",
        r#"
        local get, log = world.get, print
        local set
        local walk = coroutine.wrap(function()
            while true do
                local hp = get(2, "Enemy.hp")
                set(2, "Enemy.hp", hp + 1)
                coroutine.yield(hp)
            end
        end)

        function update(dt, frame)
            set = set or world.set
            log(frame, walk(), get(2, "Enemy.hp"))
        end

        function on_collision(a, b)
            log(get(b, "Enemy.hp"), pcall(get, b, "hp"))
        end
        "#,
    );
    let trace = run(&mut scene(&file), &[&simulate(2, 0)]);
    let mistake = format!(
        "0\tprint\t4 false {}:18: `hp` is not a field path like `Transform.pos`",
        file.path()
    );
    assert_eq!(
        trace.lines().collect::<Vec<_>>(),
        [
            "0\tprint\t0 3 4",
            "0\tCollision(1,2)",
            &mistake,
            "1\tprint\t1 4 5",
        ]
    );
}

#[test]
fn scripts_can_catch_and_print_errors() {
    let file = File::new(
        "catch.luau",
        "function update()\nprint(pcall(function() world.get(nil, 'Enemy.hp') end))\nend",
    );
    let trace = run(
        &mut scene(&file),
        &[r#"{"cmd":"simulate","frames":1,"watch":[]}"#],
    );
    let expected = format!(
        "0\tprint\tfalse {}:2: expected an entity id, got nil",
        file.path()
    );
    assert_eq!(trace, expected);
}

#[test]
fn work_is_limited_per_frame_and_not_per_run() {
    let file = File::new(
        "flood.luau",
        "function update() for i = 1, 100 do print(i) end end",
    );
    let simulate = r#"{"cmd":"simulate","frames":20,"watch":[]}"#;
    let mut engine = scene(&file);
    assert_eq!(run(&mut engine, &[simulate]).lines().count(), 2_000);

    file.write("function update() while true do print('x') end end");
    assert_eq!(run(&mut engine, &[simulate]).lines().count(), 1_000);
}

#[test]
fn scripts_are_isolated_and_forget_everything_between_runs() {
    let counter = "n = 0\nfunction update() n += 1; print(n) end";
    let [first, second] = ["first.luau", "second.luau"].map(|name| File::new(name, counter));
    let mut engine = scene(&first);
    assert_eq!(load(&mut engine, &[&first, &second]), "");
    let run_twice = r#"{"cmd":"simulate","frames":2,"watch":[]}"#;
    let expected = "0\tprint\t1\n0\tprint\t1\n1\tprint\t2\n1\tprint\t2";
    assert_eq!(run(&mut engine, &[run_twice]), expected);
    assert_eq!(run(&mut engine, &[run_twice]), expected);

    let missing = r#"{"cmd":"scripts","paths":["missing.luau"]}"#;
    let error = "!\tscript_error\tmissing.luau: file not found";
    assert_eq!(run(&mut engine, &[missing]), error);
    assert_eq!(run(&mut engine, &[run_twice]), expected);

    assert_eq!(load(&mut engine, &[]), "");
    assert_eq!(run(&mut engine, &[run_twice]), "");
}

#[test]
fn a_scene_brings_its_scripts_or_changes_nothing() {
    let file = File::new("scene.luau", "function update() print('new') end");
    let old = File::new("scene_old.luau", "function update() print('old') end");
    let level = File::new("scripted.scene", "");
    let level = level.path();
    let command = |name: &str| format!(r#"{{"cmd":"{name}","path":"{level}"}}"#);
    let frame = r#"{"cmd":"simulate","frames":1,"watch":[]}"#;
    fs::remove_file(&level).unwrap();
    assert_eq!(run(&mut scene(&file), &[&command("save")]), "");

    let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
    load(&mut engine, &[&old]);
    let before = engine.state();
    file.write("function update(");
    // The previous script does not have to work for the engine to keep it.
    old.write("function update(");
    let error = run(&mut engine, &[&command("load")]);
    let expected = format!("!\tscene_error\t{level}:3: {}:1: ", file.path());
    assert!(error.starts_with(&expected), "{error}");
    assert_eq!(engine.state(), before);
    old.write("function update() print('old') end");
    assert_eq!(run(&mut engine, &[frame]), "0\tprint\told");

    file.write("function update() print('new') end");
    assert_eq!(
        run(&mut engine, &[&command("load")]),
        "+\t1\tCollider,Transform\n+\t2\tCollider,Enemy,RigidBody,Transform"
    );
    assert_eq!(run(&mut engine, &[frame]), "0\tprint\tnew");
}

#[test]
fn scripts_never_see_two_entities_with_the_same_id() {
    let file = File::new(
        "twins.luau",
        "function update()\nlocal a = world.spawn()\nprint(a)\nlocal b = world.spawn()\nprint(a == b)\nworld.despawn(b)\nend",
    );
    let level = File::new("twins.scene", "");
    let load = format!(r#"{{"cmd":"load","path":"{}"}}"#, level.path());
    let frame = r#"{"cmd":"simulate","frames":1,"watch":[]}"#;
    let play = |next_id: u64| {
        level.write(&format!(
            "corvus scene 1\nscript \"{}\"\nnext-id {next_id}",
            file.path()
        ));
        let mut engine = Engine::new(BevyBackend::default(), LuauRuntime::default());
        assert_eq!(run(&mut engine, &[&load]), "");
        let trace = run(&mut engine, &[frame]);
        let state = engine.state();
        (
            trace,
            state.next_id.0,
            state.entities.into_keys().map(|it| it.0).collect(),
        )
    };
    let refused = |line: u32| {
        format!(
            "!\tscript_error\tframe 0: {}:{line}: no ids are left below 9007199254740992: save the \
             scene, lower next-id and the ids above it, and load it",
            file.path()
        )
    };
    let last = 9007199254740991;
    assert_eq!(play(last + 1), (refused(2), last + 1, vec![]));
    let trace = format!("0\tprint\t{last}\n{}", refused(4));
    assert_eq!(play(last), (trace, last + 1, vec![last]));
}

#[test]
fn a_scripted_run_repeats_bit_for_bit_and_depends_on_the_seed() {
    let file = File::new(
        "random.luau",
        r#"
        function update(dt, frame)
            if frame % 10 == 0 then
                local id = world.spawn({
                    Collider = {},
                    RigidBody = { spin = vector.create(math.random(), math.random(), 0) },
                    Transform = { pos = vector.create(math.random(-2, 2), 6, math.random()) },
                    Enemy = { hp = math.random(1, 100) },
                })
                if math.random() < 0.3 then world.despawn(id) end
            end
        end

        function on_collision(a, b)
            for name, hit in { left = a, right = b } do signal("Hit", name .. hit) end
        end
        "#,
    );
    let play = |engine: &mut Engine, seed| {
        let trace = run(engine, &[&simulate(180, seed)]);
        assert!(trace.contains("Hit(") && !trace.contains('!'), "{trace}");
        (trace, format!("{:?}", engine.state()))
    };
    let mut engine = scene(&file);
    run(&mut engine, &[r#"{"cmd":"snapshot"}"#]);
    let first = play(&mut engine, 7);
    run(&mut engine, &[r#"{"cmd":"rollback","snapshot":1}"#]);
    assert_eq!(play(&mut engine, 7), first);
    assert_eq!(play(&mut scene(&file), 7), first);
    assert_ne!(play(&mut scene(&file), 8), first);
    // Seeds that only differ above the 32 bits that Luau takes.
    assert_ne!(play(&mut scene(&file), 7 + (1 << 32)), first);
}

/// Plays `runs`, which are `simulate` commands, from the same world. Returns their traces as the lines
/// that `playtest` answers with.
fn one_by_one(engine: &mut Engine, runs: impl IntoIterator<Item = String>) -> String {
    run(engine, &[r#"{"cmd":"snapshot"}"#]);
    let mut lines = String::new();
    for (index, simulate) in runs.into_iter().enumerate() {
        let trace = run(engine, &[&simulate]);
        run(engine, &[r#"{"cmd":"rollback","snapshot":1}"#]);
        lines += &index.to_string();
        for line in trace.lines() {
            let (frame, event) = line.split_once('\t').unwrap();
            lines += &match event.strip_prefix("print\t") {
                _ if frame == "!" => format!("\t{line}"),
                Some(text) => format!("\t{frame}:print({text})"),
                None => format!("\t{frame}:{event}"),
            };
        }
        lines += "\n";
    }
    lines
}

#[test]
fn a_batch_gives_the_traces_of_the_same_runs_one_by_one() {
    let file = File::new(
        "batch.luau",
        r#"
        function update(dt, frame)
            if frame % 20 == 0 then
                world.spawn({
                    Collider = {},
                    RigidBody = { spin = vector.create(math.random(), math.random(), 0) },
                    Transform = { pos = vector.create(math.random(-2, 2), 3, math.random()) },
                })
            end
            if held("Fire") then world.set(2, "Enemy.hp", world.get(2, "Enemy.hp") - 1) end
            if world.get(2, "Enemy.hp") < 0 then error("no hp left") end
        end

        function on_collision(a, b) print("hit", a, b, world.get(b, "Transform.pos")) end
        "#,
    );
    let mut engine = scene(&file);
    let watch = r#""watch":["Collision"]"#;
    // The fifth hit is one too many, so some of these runs fail.
    let variants = (0..24).map(|i| {
        let fire = format!(r#"["Fire",{i},{}]"#, i + 1 + i % 6);
        (i % 5, fire)
    });
    let variants: Vec<_> = variants.collect();
    let runs = variants.iter().map(|(seed, fire)| {
        format!(
            r#"{{"cmd":"simulate","frames":60,"seed":{seed},"inputs":[["Fire",50,51],{fire}],{watch}}}"#
        )
    });
    let expected = one_by_one(&mut engine, runs);
    assert!(expected.contains("print(hit") && expected.contains("\t!\tscript_error\tframe "));

    let before = engine.state();
    let variants = variants
        .iter()
        .map(|(seed, fire)| format!(r#"{{"seed":{seed},"inputs":[{fire}]}}"#));
    let batch = format!(
        r#"{{"cmd":"playtest","frames":60,"inputs":[["Fire",50,51]],{watch},"variants":[{}]}}"#,
        variants.collect::<Vec<_>>().join(",")
    );
    assert_eq!(run(&mut engine, &[&batch]), expected.trim_end());
    let Ok(Command::Playtest(batch)) = Command::parse(&batch) else {
        panic!("not a playtest");
    };
    for threads in [1, 3, 40] {
        let traces = engine.playtest(&batch, threads).unwrap().to_string();
        assert_eq!(traces.trim_end(), expected.trim_end(), "{threads} threads");
    }
    assert_eq!(format!("{:?}", engine.state()), format!("{before:?}"));
}

#[test]
fn a_batch_that_watches_nothing_still_reports_prints_and_failures() {
    let file = File::new(
        "chatty.luau",
        r#"
        function update(dt, frame)
            signal("Unwatched")
            print(held("Jump"), math.random())
            if held("Fail") then error("broken") end
        end
        "#,
    );
    let mut engine = scene(&file);
    let variants = [
        r#""seed":1"#,
        r#""seed":2,"inputs":[["Fail",1,2]]"#,
        r#""seed":3,"inputs":[["Jump",0,2]]"#,
    ];
    let runs = variants.map(|it| format!(r#"{{"cmd":"simulate","frames":3,"watch":[],{it}}}"#));
    let expected = one_by_one(&mut engine, runs);
    let prints: Vec<_> = expected
        .lines()
        .map(|it| it.matches("print(").count())
        .collect();
    assert_eq!(prints, [3, 2, 3]);
    assert!(expected.contains("\t!\tscript_error\tframe 1: ") && !expected.contains("Unwatched"));

    let variants = variants.map(|it| format!("{{{it}}}")).join(",");
    let batch = format!(r#"{{"cmd":"playtest","frames":3,"watch":[],"variants":[{variants}]}}"#);
    assert_eq!(run(&mut engine, &[&batch]), expected.trim_end());
}

#[test]
fn a_script_that_does_not_load_fails_the_batch_once() {
    let file = File::new("late.luau", "");
    let mut engine = scene(&file);
    file.write("function update(");
    let batch = r#"{"cmd":"playtest","frames":9,"watch":[],"variants":[{},{},{}]}"#;
    let answer = run(&mut engine, &[batch]);
    assert!(answer.starts_with("!\tscript_error\t") && answer.lines().count() == 1);
}

#[test]
fn a_script_that_fails_to_start_with_some_seeds_ends_only_their_runs() {
    let file = File::new("chance.luau", "");
    let mut engine = scene(&file);
    file.write(
        "local lucky = math.random() < 0.5\n\
         assert(lucky, 'unlucky')\n\
         function update(dt, frame) if frame == 0 then signal('Lucky') end end",
    );
    let simulate =
        |seed| format!(r#"{{"cmd":"simulate","frames":1,"seed":{seed},"watch":["Lucky"]}}"#);
    let single: Vec<_> = (0..20)
        .map(|seed| engine.respond(&simulate(seed)).to_string())
        .collect();
    // The world is the same for both, because these runs change nothing in it.
    let variants: Vec<_> = (0..20)
        .map(|seed| format!(r#"{{"seed":{seed}}}"#))
        .collect();
    let batch = format!(
        r#"{{"cmd":"playtest","frames":1,"watch":["Lucky"],"variants":[{}]}}"#,
        variants.join(",")
    );
    let answer = run(&mut engine, &[&batch]);
    assert_eq!(answer.lines().count(), 20);
    for (seed, (line, single)) in answer.lines().zip(&single).enumerate() {
        let expected = match single.trim_end().strip_prefix("!\t") {
            Some(problem) => format!("{seed}\t!\t{problem}"),
            None => format!("{seed}\t0:Lucky()"),
        };
        assert_eq!(line, expected);
    }
    assert!(answer.contains("Lucky()") && answer.contains("unlucky"));
}
