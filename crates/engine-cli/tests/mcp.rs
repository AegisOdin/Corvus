//! Talks to `corvus mcp` the way an MCP client does.

#![allow(clippy::unwrap_used)]

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use serde_json::{Value, json};

const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
const README: &str = include_str!("../../../README.md");

struct Client {
    server: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    /// Goes with every request. Null for clients that open with a handshake.
    meta: Value,
}

impl Client {
    /// Follows version 2026-07-28, which has no handshake.
    fn start(directory: &str) -> Self {
        let mut server = Command::new(env!("CARGO_BIN_EXE_corvus"))
            .arg("mcp")
            .current_dir(directory)
            // Leaves `capture` without a GPU, which it would take seconds to start.
            .env("WGPU_BACKEND", "gl")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: server.stdin.take().unwrap(),
            output: BufReader::new(server.stdout.take().unwrap()),
            server,
            meta: json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
            }),
        }
    }

    fn start_with_handshake(directory: &str) -> Self {
        let mut client = Self::start(directory);
        client.meta = Value::Null;
        let hello = client.request("initialize", json!({"protocolVersion": "2025-11-25"}));
        assert_eq!(hello["protocolVersion"], "2025-11-25");
        client.send(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
        client
    }

    fn send(&mut self, message: &str) {
        writeln!(self.input, "{message}").unwrap();
    }

    fn exchange(&mut self, message: &str) -> Value {
        self.send(message);
        let mut answer = String::new();
        self.output.read_line(&mut answer).unwrap();
        serde_json::from_str(&answer).unwrap()
    }

    fn request(&mut self, method: &str, mut params: Value) -> Value {
        if !self.meta.is_null() {
            params["_meta"] = self.meta.clone();
        }
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        self.exchange(&request.to_string())["result"].take()
    }

    /// The text of the result, as an error if the client would show it as one.
    fn call(&mut self, tool: &str, arguments: Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let text = result["content"][0]["text"].as_str().unwrap().to_owned();
        if result["isError"].as_bool().unwrap() {
            Err(text)
        } else {
            Ok(text)
        }
    }

    fn run<'a>(&mut self, commands: impl IntoIterator<Item = &'a str>) -> Result<String, String> {
        let commands: Vec<Value> = commands
            .into_iter()
            .map(|command| serde_json::from_str(command).unwrap())
            .collect();
        self.call("run", json!({"commands": commands}))
    }
}

/// The block of the README that begins with `start`.
fn block(start: &str) -> &'static str {
    let from = README.find(&format!("\n{start}")).unwrap() + 1;
    README[from..].split_once("\n```").unwrap().0
}

#[test]
fn the_example_level_is_won_through_mcp() {
    let level = include_str!("../../../examples/platformer.jsonl");
    let session = block("> {\"cmd\":\"query\"");
    let commands = session.lines().filter_map(|line| line.strip_prefix("> "));
    // What the README shows, with an index in the place of each command.
    let mut expected = session.to_owned() + "\n\n";
    for (index, command) in commands.clone().enumerate() {
        expected = expected.replacen(command, &index.to_string(), 1);
    }

    for mut client in [
        Client::start(REPOSITORY),
        Client::start_with_handshake(REPOSITORY),
    ] {
        let tools = client.request("tools/list", json!({}));
        let names = [&tools["tools"][0]["name"], &tools["tools"][1]["name"]];
        assert_eq!(names, ["run", "help"]);
        let help = client.call("help", json!({"topic": "Scripts"})).unwrap();
        assert!(help.contains("`signal(\"Reached\", \"Goal\")`"), "{help}");

        client.run(level.lines()).unwrap();
        assert_eq!(client.run(commands.clone()).unwrap(), expected);
        assert!(expected.ends_with("135\tReached(Goal)\n\n"), "{expected}");

        drop(client.input);
        assert!(client.server.wait().unwrap().success());
    }
}

#[test]
fn the_first_error_ends_a_call() {
    let mut client = Client::start(env!("CARGO_TARGET_TMPDIR"));
    let example: Value = serde_json::from_str(block("{\"commands\"")).unwrap();
    let answer = client.call("run", example).unwrap_err();
    assert_eq!(answer.trim_end(), block("> 0\n"));

    // A run that breaks down says so on the last line of its trace.
    let script = concat!(env!("CARGO_TARGET_TMPDIR"), "/broken.luau").replace('\\', "/");
    std::fs::write(
        &script,
        "function update(dt, frame) print(frame) error('no') end",
    )
    .unwrap();
    let scripts = json!({"cmd": "scripts", "paths": [script]}).to_string();
    let answer = client.run([
        &scripts,
        r#"{"cmd":"simulate","frames":2,"watch":[]}"#,
        r#"{"cmd":"spawn"}"#,
    ]);
    let answer = answer.unwrap_err();
    assert!(
        answer.starts_with("> 0\n\n> 1\n0\tprint\t0\n!\tscript_error\t"),
        "{answer}"
    );
    assert!(
        answer.ends_with("\n\n> 2 and later did not run\n"),
        "{answer}"
    );

    // Unlike a variant of a playtest that does, because the others go on.
    let playtest = r#"{"cmd":"playtest","frames":2,"watch":[],"variants":[{}]}"#;
    let answer = client.run([playtest, r#"{"cmd":"spawn"}"#]).unwrap();
    assert!(answer.ends_with("\n\n> 1\n+\t1\n\n"), "{answer}");
}

#[test]
fn the_model_reads_what_is_wrong_with_its_arguments() {
    let mut client = Client::start(env!("CARGO_TARGET_TMPDIR"));
    let command = json!({"cmd": "snapshot"});
    for (tool, arguments, problem) in [
        ("run", json!({}), "missing field `commands`"),
        (
            "run",
            json!({"commands": command}),
            "invalid type: map, expected a sequence",
        ),
        (
            "run",
            json!({"commands": [], "atomic": true}),
            "unknown field `atomic`, expected `commands`",
        ),
        (
            "help",
            json!({"topic": "scripts"}),
            "no topic `scripts`, expected one of Commands, Example session, Many playtests at once, \
             Built-in components, Scripts, Scenes, Pictures, Models, Playing in a window",
        ),
    ] {
        let answer = client.call(tool, arguments).unwrap_err();
        assert_eq!(answer, format!("!\tbad_arguments\t{problem}\n\n"));
    }
    // Nothing ran, or this snapshot would not be the first.
    let answer = client.call("run", json!({"commands": [command, "two\nlines"]}));
    assert_eq!(
        answer.unwrap_err(),
        "> 0\nsnapshot\t1\n\n> 1\n!\tbad_command\tinvalid type: string \"two\\\\nlines\", \
         expected internally tagged enum Command\n\n"
    );
}

#[test]
fn every_command_is_offered_and_explained() {
    let mut client = Client::start(env!("CARGO_TARGET_TMPDIR"));
    let tools = client.request("tools/list", json!({}));
    let command = &tools["tools"][0]["inputSchema"]["properties"]["commands"]["items"];
    // The engine lists its commands when it gets one that it does not know.
    let answer = client.run([r#"{"cmd":""}"#]).unwrap_err();
    let known: Vec<_> = answer.split('`').skip(3).step_by(2).collect();
    assert_eq!(command["properties"]["cmd"]["enum"], json!(known));

    let help = client.call("help", json!({"topic": "Commands"})).unwrap();
    let mut explained = Vec::new();
    for example in help.split('`').filter(|it| it.starts_with('{')) {
        let answer = client.run([example]).unwrap_or_else(|error| error);
        assert!(!answer.contains("\tbad_command\t"), "{example}: {answer}");
        explained.push(serde_json::from_str::<Value>(example).unwrap()["cmd"].take());
    }
    for command in known {
        assert!(
            explained.contains(&json!(command)),
            "the README lacks {command}"
        );
    }
}

#[test]
fn every_topic_is_a_section_of_the_readme() {
    let mut client = Client::start(env!("CARGO_TARGET_TMPDIR"));
    let tools = client.request("tools/list", json!({}));
    let topics = &tools["tools"][1]["inputSchema"]["properties"]["topic"]["enum"];
    let topics = topics.as_array().unwrap();
    for topic in topics {
        let help = client.call("help", json!({"topic": topic})).unwrap();
        assert!(
            help.len() > 100 && !help.contains("\n## "),
            "{topic}: {help}"
        );
    }
    // Whoever adds a section decides here whether agents need it.
    let others: Vec<_> = README
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
        .filter(|section| !topics.contains(&json!(section)))
        .collect();
    let expected = "Vision, Architecture, Quick start, MCP clients, Roadmap, Contributing, License";
    assert_eq!(others.join(", "), expected);
}

#[test]
fn versions_are_negotiated() {
    let mut client = Client::start(env!("CARGO_TARGET_TMPDIR"));
    let supported = json!(["2026-07-28", "2025-11-25", "2025-06-18", "2024-11-05"]);
    let server = json!({"name": "corvus", "version": env!("CARGO_PKG_VERSION")});
    assert_eq!(
        client.request("server/discover", json!({})),
        json!({
            "resultType": "complete",
            "supportedVersions": supported,
            "capabilities": {"tools": {}},
            "ttlMs": 3_600_000,
            "cacheScope": "public",
            "_meta": {"io.modelcontextprotocol/serverInfo": server},
        })
    );

    let later = r#"{"jsonrpc":"2.0","id":"a","method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2027-01-01","io.modelcontextprotocol/clientCapabilities":{}}}}"#;
    let refusal = json!({
        "jsonrpc": "2.0",
        "id": "a",
        "error": {
            "code": -32022,
            "message": "unsupported protocol version",
            "data": {"supported": supported, "requested": "2027-01-01"},
        },
    });
    assert_eq!(client.exchange(later), refusal);

    // Without a version in the request, only a handshake can agree on one.
    client.meta = Value::Null;
    let early = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
    assert_eq!(client.exchange(early)["error"]["code"], -32602);
    assert_eq!(client.request("ping", json!({})), json!({}));
    for (requested, agreed) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
    ] {
        assert_eq!(
            client.request("initialize", json!({"protocolVersion": requested})),
            json!({"protocolVersion": agreed, "capabilities": {"tools": {}}, "serverInfo": server})
        );
    }
    let result = client.exchange(early)["result"].take();
    let fields: Vec<_> = result.as_object().unwrap().keys().collect();
    assert_eq!(fields, ["tools"]);
}

#[test]
fn broken_requests_get_errors_and_notifications_get_nothing() {
    let mut client = Client::start_with_handshake(env!("CARGO_TARGET_TMPDIR"));
    for (message, id, code) in [
        ("not json", Value::Null, -32700),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"ping""#,
            Value::Null,
            -32700,
        ),
        (
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
            Value::Null,
            -32600,
        ),
        (
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            Value::Null,
            -32600,
        ),
        (
            r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
            Value::Null,
            -32600,
        ),
        (r#"{"jsonrpc":"2.0","id":7}"#, json!(7), -32600),
        (r#"{"id":"é\n","method":"ping"}"#, json!("é\n"), -32600),
        (
            r#"{"jsonrpc":"2.0","id":-7,"method":"resources/list"}"#,
            json!(-7),
            -32601,
        ),
        (
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call"}"#,
            json!(7),
            -32602,
        ),
        (
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"jump"}}"#,
            json!(7),
            -32602,
        ),
        (
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"run","arguments":[[]]}}"#,
            json!(7),
            -32602,
        ),
    ] {
        // Neither a blank line nor a notification has an answer that could be taken for this one.
        client.send("\r");
        client.send(r#"{"jsonrpc":"2.0","method":"tools/call","params":{"name":"jump"}}"#);
        let answer = client.exchange(message);
        assert_eq!(answer["error"]["code"], code, "{message}: {answer}");
        assert_eq!(answer.get("id").unwrap_or(&Value::Null), &id, "{message}");
        assert!(!answer["error"]["message"].as_str().unwrap().is_empty());
    }
    assert_eq!(client.request("ping", json!({})), json!({}));
}
