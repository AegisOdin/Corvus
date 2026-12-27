//! Talks to the real `corvus` binary the way an agent does.

#![allow(clippy::unwrap_used)]

use std::{
    io::Write,
    process::{Command, Stdio},
};

/// Sends the commands and returns one response per command, without the blank line that ends it.
fn talk(commands: &[&str]) -> Vec<String> {
    let mut corvus = Command::new(env!("CARGO_BIN_EXE_corvus"))
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = corvus.stdin.take().unwrap();
    stdin.write_all(commands.join("\n").as_bytes()).unwrap();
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
fn errors_and_blank_lines_do_not_end_the_session() {
    let responses = talk(&["not json", "", r#"{"cmd":"spawn"}"#]);
    assert_eq!(
        responses,
        ["!\tbad_command\texpected ident at column 2\n", "+\t1\n"]
    );
}
