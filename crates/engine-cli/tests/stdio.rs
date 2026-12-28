//! Talks to the real `corvus` binary the way an agent does.

#![allow(clippy::unwrap_used)]

use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};

/// Sends the commands and returns one response per command, without the blank line that ends it.
fn talk(commands: &[&str]) -> Vec<String> {
    talk_with(&[], commands.join("\n").as_bytes())
}

fn talk_with(variables: &[(&str, &str)], input: &[u8]) -> Vec<String> {
    let mut corvus = Command::new(env!("CARGO_BIN_EXE_corvus"))
        .envs(variables.iter().copied())
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = corvus.stdin.take().unwrap();
    stdin.write_all(input).unwrap();
    drop(stdin);
    let output = corvus.wait_with_output().unwrap();
    assert!(output.status.success());

    let mut responses = vec![String::new()];
    for line in String::from_utf8(output.stdout).unwrap().lines() {
        if line.is_empty() {
            responses.push(String::new());
        } else if let Some(response) = responses.last_mut() {
            *response += line;
            *response += "\n";
        }
    }
    assert_eq!(responses.pop().unwrap(), "", "unterminated response");
    responses
}

#[test]
fn readme_session_is_real() {
    let readme = include_str!("../../../README.md");
    let (_, rest) = readme.split_once("```text\n").unwrap();
    let (session, _) = rest.split_once("```").unwrap();

    let level: Vec<_> = include_str!("../../../examples/platformer.jsonl")
        .lines()
        .collect();
    let session_commands: Vec<_> = session
        .lines()
        .filter_map(|line| line.strip_prefix("> "))
        .collect();
    let responses = talk(&[level.clone(), session_commands.clone()].concat());
    let actual: String = session_commands
        .iter()
        .zip(&responses[level.len()..])
        .map(|(command, response)| format!("> {command}\n{response}\n"))
        .collect();
    assert!(
        actual.trim_end() == session.trim_end(),
        "the README session now produces:\n{actual}"
    );
}

#[test]
fn the_platformer_can_be_won_and_lost() {
    let level: Vec<_> = include_str!("../../../examples/platformer.jsonl")
        .lines()
        .collect();
    let play = |inputs: &str| {
        let simulate = format!(
            r#"{{"cmd":"simulate","frames":240,"seed":7,"inputs":[{inputs}],"watch":["Reached","Fell"]}}"#
        );
        let everything = r#"{"cmd":"query","select":["Transform.pos","Transform.rot"]}"#;
        talk(&[&level[..], &[&simulate, everything]].concat()).split_off(level.len())
    };
    let won = play(r#"["MoveRight",0,240],["Jump",45,46]"#);
    assert_eq!(won[0].matches("Reached(Goal)").count(), 1);
    assert_eq!(won, play(r#"["MoveRight",0,240],["Jump",45,46]"#));

    // Without a jump the crate is in the way.
    assert_eq!(play(r#"["MoveRight",0,240]"#)[0], "");

    let lost = play(r#"["MoveLeft",0,240]"#);
    assert!(lost[0].ends_with("\tFell(2)\n"), "{lost:?}");
}

#[test]
fn a_saved_level_plays_the_same_after_a_restart() {
    let path = format!("{}/platformer.scene", env!("CARGO_TARGET_TMPDIR")).replace('\\', "/");
    let save = format!(r#"{{"cmd":"save","path":"{path}"}}"#);
    let load = format!(r#"{{"cmd":"load","path":"{path}"}}"#);
    let level: Vec<_> = include_str!("../../../examples/platformer.jsonl")
        .lines()
        .collect();
    // The README shows the scene of the example level.
    talk(&[&level[..], &[&save]].concat());
    let scene = fs::read_to_string(&path).unwrap();
    let readme = include_str!("../../../README.md");
    assert!(readme.contains(&scene), "the scene now is:\n{scene}");
    let example = include_str!("../../../examples/platformer.scene");
    assert_eq!(scene, example);

    // Half of a jump, so that the scene has to keep a body in motion.
    let half =
        r#"{"cmd":"simulate","frames":60,"inputs":[["MoveRight",0,60],["Jump",45,46]],"watch":[]}"#;
    let rest = r#"{"cmd":"simulate","frames":120,"inputs":[["MoveRight",0,120]],"watch":["Collision","Reached"]}"#;
    let before = talk(&[&level[..], &[half, &save, rest, &save]].concat());
    let trace = &before[level.len() + 2];
    assert!(trace.contains("Reached(Goal)"), "{trace}");
    let end = fs::read_to_string(&path).unwrap();

    talk(&[&level[..], &[half, &save]].concat());
    let after = talk(&[&load, rest, &save]);
    assert_eq!(after[0].lines().count(), 4, "{after:?}");
    assert_eq!(&after[1], trace);
    assert_eq!(fs::read_to_string(&path).unwrap(), end);
}

#[test]
fn errors_and_blank_lines_do_not_end_the_session() {
    let responses = talk(&["not json", "", r#"{"cmd":"spawn"}"#]);
    assert_eq!(
        responses,
        ["!\tbad_command\texpected ident at column 2\n", "+\t1\n"]
    );
}

#[test]
fn invalid_utf8_rejects_only_its_line() {
    let responses = talk_with(
        &[],
        b"{\"cmd\":\"snapshot\"}\n\xff\n{\"cmd\":\"snapshot\"}\n",
    );
    assert_eq!(
        responses,
        [
            "snapshot\t1\n",
            "!\tbad_command\texpected UTF-8\n",
            "snapshot\t2\n"
        ]
    );
}

#[test]
fn a_capture_answers_in_one_line() {
    let path = concat!(env!("CARGO_TARGET_TMPDIR"), "/level.png").replace('\\', "/");
    let capture = format!(
        r#"{{"cmd":"capture","path":"{path}","from":[6,6,18],"at":[6,1,0],"size":[64,36]}}"#
    );
    let level = include_str!("../../../examples/platformer.jsonl").lines();
    let responses = talk(&level.chain([&*capture, &*capture]).collect::<Vec<_>>());
    for response in &responses[responses.len() - 2..] {
        assert!(
            *response == format!("capture\t{path}\t64\t36\n")
                || response.starts_with("!\tno_gpu\tcapture needs a GPU: "),
            "{response}"
        );
    }
}

#[test]
fn everything_but_capture_works_without_a_gpu() {
    // The binary is built without OpenGL, so this leaves nothing to draw with on any machine.
    let no_gpu = [("WGPU_BACKEND", "gl")];
    let mut commands: Vec<_> = include_str!("../../../examples/platformer.jsonl")
        .lines()
        .collect();
    commands.extend([
        r#"{"cmd":"snapshot"}"#,
        r#"{"cmd":"capture","path":"never.png","from":[6,6,18],"at":[6,1,0]}"#,
        r#"{"cmd":"simulate","frames":240,"inputs":[["MoveRight",0,240],["Jump",45,46]],"watch":["Reached"]}"#,
        r#"{"cmd":"capture","path":"never.png","from":[6,6,18],"at":[6,1,0]}"#,
        r#"{"cmd":"rollback","snapshot":1}"#,
        r#"{"cmd":"query","select":["Transform.pos"],"with":["Player"]}"#,
    ]);
    let responses = talk_with(&no_gpu, commands.join("\n").as_bytes());
    let [.., first, run, second, _, query] = &responses[..] else {
        panic!("{responses:?}");
    };
    assert!(
        first.starts_with("!\tno_gpu\tcapture needs a GPU: "),
        "{first}"
    );
    assert_eq!(first, second);
    assert_eq!(run, "135\tReached(Goal)\n");
    assert_eq!(query, "id\tTransform.pos\n2\t0,0.9,0\n");
    assert!(!std::path::Path::new("../../never.png").exists());
}
