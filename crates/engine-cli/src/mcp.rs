//! Serves the protocol to MCP clients: JSON-RPC 2.0, one message per line.
//!
//! Version 2026-07-28 of MCP dropped the handshake. Every request now names the version it follows.
//! Clients of earlier versions open with `initialize`, and this server answers both kinds.

use std::{
    fmt,
    io::{self, BufRead, Write},
};

use engine_protocol::{Failure, Response, Trace};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::{Value, json, value::RawValue};

use crate::Corvus;

const STATELESS_VERSION: &str = "2026-07-28";
/// Newest first. 2025-03-26 is missing because its servers must accept several messages in one array.
const HANDSHAKE_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2024-11-05"];

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const UNSUPPORTED_VERSION: i32 = -32022;

/// The variants of `engine_protocol::Command`, in the same order. A test compares the two.
const COMMANDS: [&str; 17] = [
    "schema", "query", "raycast", "define", "spawn", "set", "despawn", "diff", "snapshot",
    "commit", "rollback", "scripts", "save", "load", "simulate", "playtest", "capture",
];

/// The sections of the README that an agent may need, by their headings.
const TOPICS: [&str; 9] = [
    "Commands",
    "Example session",
    "Many playtests at once",
    "Built-in components",
    "Scripts",
    "Scenes",
    "Pictures",
    "Models",
    "Playing in a window",
];

/// Answers until the client closes stdin.
pub fn serve(corvus: Corvus) -> io::Result<()> {
    let mut server = Server {
        corvus,
        greeted: false,
    };
    let mut output = io::stdout().lock();
    // Bytes, because `lines` would end the session at the first line that is not UTF-8.
    for line in io::stdin().lock().split(b'\n') {
        let line = line?;
        if line.trim_ascii().is_empty() {
            continue;
        }
        if let Some(answer) = server.answer(&line) {
            writeln!(output, "{answer}")?;
            output.flush()?;
        }
    }
    Ok(())
}

/// A JSON object whose values are still the text that the client sent. A `Value` would keep only the last
/// of two fields with the same name, and hide from the parser of commands what was wrong with them.
#[derive(Default)]
struct Object<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Object<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Fields;

        impl<'de> Visitor<'de> for Fields {
            type Value = Object<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut fields = Vec::new();
                while let Some(field) = map.next_entry()? {
                    fields.push(field);
                }
                Ok(Object(fields))
            }
        }

        deserializer.deserialize_map(Fields)
    }
}

impl<'a> Object<'a> {
    /// Returns nothing if the field is missing or is no `T`. Whoever sends it twice made a mistake that
    /// the server cannot resolve.
    fn get<T: Deserialize<'a>>(&self, name: &str) -> Result<Option<T>, Value> {
        let mut values = self.0.iter().filter(|(field, _)| field == name);
        let value = values.next();
        if values.next().is_some() {
            let problem = format!("duplicate field `{name}`");
            return Err(rejection(INVALID_REQUEST, problem));
        }
        Ok(value.and_then(|(_, value)| serde_json::from_str(value.get()).ok()))
    }
}

struct Server {
    corvus: Corvus,
    /// Whether the client opened with `initialize`.
    greeted: bool,
}

/// An `Err` is a JSON-RPC error object, for a request that the client got wrong. What goes wrong inside
/// a tool is a result instead, because clients may keep the errors from the model.
type Outcome = Result<Value, Value>;

impl Server {
    /// Notifications get no answer, not even when they make no sense.
    fn answer(&mut self, line: &[u8]) -> Option<Value> {
        let message: &RawValue = match serde_json::from_slice(line) {
            Ok(message) => message,
            Err(error) => return Some(envelope(None, Err(rejection(PARSE_ERROR, error)))),
        };
        // What is no object lacks every field of a request.
        let message: Object = serde_json::from_str(message.get()).unwrap_or_default();
        let method = message.get::<String>("method");
        let has_id = message.0.iter().any(|(field, _)| field == "id");
        if !has_id && !matches!(method, Ok(None)) {
            return None;
        }
        let id = message.get::<Value>("id");
        let usable_id = id.clone().unwrap_or_default();
        let usable_id = usable_id.filter(|it| it.is_string() || it.is_i64() || it.is_u64());
        let outcome = id.and(method).and_then(|method| {
            let version: Option<String> = message.get("jsonrpc")?;
            let params: Option<Object> = message.get("params")?;
            match method {
                Some(method) if usable_id.is_some() && version.as_deref() == Some("2.0") => {
                    self.handle(&method, &params.unwrap_or_default())
                }
                _ => Err(rejection(
                    INVALID_REQUEST,
                    "expected one JSON-RPC 2.0 request, whose id is a string or an integer",
                )),
            }
        });
        Some(envelope(usable_id.as_ref(), outcome))
    }

    fn handle(&mut self, method: &str, params: &Object) -> Outcome {
        let meta: Object = params.get("_meta")?.unwrap_or_default();
        let version: Option<String> = meta.get("io.modelcontextprotocol/protocolVersion")?;
        let capabilities: Option<Object> =
            meta.get("io.modelcontextprotocol/clientCapabilities")?;
        let stateless = match version {
            Some(version) if version != STATELESS_VERSION => {
                let mut error = rejection(UNSUPPORTED_VERSION, "unsupported protocol version");
                error["data"] = json!({"supported": versions(), "requested": version});
                return Err(error);
            }
            Some(_) if capabilities.is_some() => true,
            None if self.greeted || matches!(method, "initialize" | "ping") => false,
            _ => {
                return Err(rejection(
                    INVALID_PARAMS,
                    "a request needs io.modelcontextprotocol/protocolVersion and \
                     io.modelcontextprotocol/clientCapabilities in _meta, or an `initialize` before it",
                ));
            }
        };
        let mut result = match method {
            "initialize" if !stateless => self.initialize(params)?,
            "ping" if !stateless => json!({}),
            "server/discover" if stateless => {
                json!({"supportedVersions": versions(), "capabilities": {"tools": {}}})
            }
            "tools/list" => json!({"tools": tools()}),
            "tools/call" => self.call(params)?,
            _ => {
                let message = format!("unknown method: {method}");
                return Err(rejection(METHOD_NOT_FOUND, message));
            }
        };
        if stateless {
            result["resultType"] = json!("complete");
            result["_meta"] = json!({"io.modelcontextprotocol/serverInfo": server_info()});
            if method != "tools/call" {
                // How long clients may keep the answer, which only another build of `corvus` changes.
                result["ttlMs"] = json!(3_600_000);
                result["cacheScope"] = json!("public");
            }
        }
        Ok(result)
    }

    /// A client that wants a version unknown here gets the newest one and decides whether to go on.
    fn initialize(&mut self, params: &Object) -> Outcome {
        let requested: Option<String> = params.get("protocolVersion")?;
        self.greeted = true;
        let version = HANDSHAKE_VERSIONS
            .into_iter()
            .find(|it| requested.as_deref() == Some(it))
            .unwrap_or(HANDSHAKE_VERSIONS[0]);
        Ok(json!({
            "protocolVersion": version,
            "capabilities": {"tools": {}},
            "serverInfo": server_info(),
        }))
    }

    fn call(&mut self, params: &Object) -> Outcome {
        let arguments: Option<&RawValue> = params.get("arguments")?;
        let arguments = match arguments.map(RawValue::get) {
            None | Some("null") => "{}",
            Some(arguments) if arguments.starts_with('{') => arguments,
            _ => return Err(rejection(INVALID_PARAMS, "arguments must be an object")),
        };
        let name: Option<String> = params.get("name")?;
        let result = match name.as_deref() {
            Some("run") => self.run(arguments),
            Some("help") => help(arguments),
            Some(name) => {
                return Err(rejection(INVALID_PARAMS, format!("unknown tool: {name}")));
            }
            None => return Err(rejection(INVALID_PARAMS, "the name of a tool is missing")),
        };
        let is_error = result.is_err();
        let (Ok(text) | Err(text)) = result;
        Ok(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
    }

    /// Stops at the first error. Stdio goes on, but there an agent can read each answer before it sends
    /// the next command. Here it cannot, and if `load` rejects a scene for a typo, a `save` to the same
    /// file would replace the level with an empty one.
    fn run(&mut self, arguments: &str) -> Result<String, String> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Arguments<'a> {
            #[serde(borrow)]
            commands: Vec<&'a RawValue>,
        }
        let Arguments { commands } = parse(arguments)?;
        let mut text = String::new();
        for (index, command) in commands.iter().enumerate() {
            let response = self.corvus.respond(command.get());
            // Many responses are empty, so without these lines nobody could tell which is which.
            text += &format!("> {index}\n{response}");
            if matches!(
                response,
                Response::Error(_)
                    | Response::Trace(Trace {
                        failure: Some(_),
                        ..
                    })
            ) {
                let next = index + 1;
                if next < commands.len() {
                    text += &format!("> {next} and later did not run\n");
                }
                return Err(text);
            }
        }
        Ok(text)
    }
}

fn help(arguments: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        topic: String,
    }
    let Arguments { topic } = parse(arguments)?;
    include_str!("../../../README.md")
        .split("\n## ")
        .find_map(|section| section.strip_prefix(&topic)?.strip_prefix('\n'))
        .map(|section| section.trim().to_owned())
        .ok_or_else(|| {
            let topics = TOPICS.join(", ");
            bad_arguments(format!("no topic `{topic}`, expected one of {topics}"))
        })
}

/// Every conversation pays for this text, so it says only what a model needs to begin.
fn tools() -> Value {
    json!([
        {
            "name": "run",
            "description": "Builds, inspects and playtests the level that the Corvus game engine \
                keeps between calls. Runs commands such as \
                {\"cmd\":\"query\",\"select\":[\"Transform.pos\"]} in order. The answer to each one \
                is TSV below a line `> index`, and is empty if it worked and has nothing to report. \
                A line that starts with `!` is an error. It ends the call: later commands do not \
                run, and earlier ones are not undone. Read the help on Commands first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "commands": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {"cmd": {"type": "string", "enum": COMMANDS}},
                            "required": ["cmd"],
                        },
                    },
                },
                "required": ["commands"],
            },
        },
        {
            "name": "help",
            "description": "Explains Corvus. Commands shows the arguments of every command, and \
                Scripts the functions that gameplay scripts in Luau can call.",
            "inputSchema": {
                "type": "object",
                "properties": {"topic": {"type": "string", "enum": TOPICS}},
                "required": ["topic"],
            },
            "annotations": {"readOnlyHint": true},
        },
    ])
}

fn versions() -> Vec<&'static str> {
    [&[STATELESS_VERSION], &HANDSHAKE_VERSIONS[..]].concat()
}

fn server_info() -> Value {
    json!({"name": "corvus", "version": env!("CARGO_PKG_VERSION")})
}

fn parse<'a, T: Deserialize<'a>>(arguments: &'a str) -> Result<T, String> {
    serde_json::from_str(arguments).map_err(|error| {
        // As in the errors of commands, the position is only noise.
        let text = error.to_string();
        bad_arguments(text.split(" at line ").next().unwrap_or(&text))
    })
}

/// Looks like the errors of the engine, so that a model learns only one format.
fn bad_arguments(problem: impl ToString) -> String {
    let failure = Failure {
        code: "bad_arguments",
        message: problem.to_string(),
    };
    Response::Error(failure).to_string()
}

fn rejection(code: i32, message: impl ToString) -> Value {
    json!({"code": code, "message": message.to_string()})
}

fn envelope(id: Option<&Value>, outcome: Outcome) -> Value {
    let mut envelope = match outcome {
        Ok(result) => json!({"jsonrpc": "2.0", "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "error": error}),
    };
    // An answer to a message without a usable id leaves it out. JSON-RPC says null, which MCP forbids.
    if let Some(id) = id {
        envelope["id"] = id.clone();
    }
    envelope
}
