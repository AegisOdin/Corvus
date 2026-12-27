//! The text format of scene files. `tests/golden/level.scene` specifies it.
//!
//! The first line gives the version. The lines down to `next-id` choose scripts and define
//! components. Below it come the entities, each one followed by its components. Blank lines,
//! indentation and whatever follows a `#` mean nothing, and are lost when the scene is saved again.

use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, File},
    io::{self, BufRead, BufReader, Write},
    process,
    str::{self, Chars},
};

use engine_protocol::{ComponentValue, Components, EntityId, FieldPath, Vec3};

use crate::{
    error::EngineError,
    ports::{RejectedEntity, ScriptError},
    state::WorldState,
    world::{ID_LIMIT, apply, check_definition, known_component},
};

/// What the first line starts with in every version.
const TITLE: &str = "corvus scene ";
const HEADER: &str = "corvus scene 1";

/// Some Windows tools put it at the start of every UTF-8 file.
const BYTE_ORDER_MARK: &str = "\u{feff}";

pub(crate) struct Scene {
    pub scripts: Vec<String>,
    /// What the game defined. The components of the backend are not part of a scene.
    pub defined: Components,
    pub world: WorldState,
}

/// The line behind everything that can still be rejected after parsing.
#[derive(Default)]
pub(crate) struct Lines {
    scripts: Vec<(String, usize)>,
    components: BTreeMap<(EntityId, String), usize>,
}

impl Lines {
    pub fn of_value(&self, error: &RejectedEntity) -> usize {
        self.of_component(error.id, &error.value.path.component)
    }

    pub fn of_component(&self, id: EntityId, component: &str) -> usize {
        let key = (id, component.to_owned());
        self.components.get(&key).copied().unwrap_or(1)
    }

    pub fn of_script(&self, error: &ScriptError) -> usize {
        let is_named = |path: &str| {
            let rest = error.0.strip_prefix(path);
            rest.is_some_and(|it| it.starts_with(':'))
        };
        let named = self.scripts.iter().find(|(path, _)| is_named(path));
        named.or(self.scripts.first()).map_or(1, |(_, line)| *line)
    }
}

impl Scene {
    pub fn read(path: &str, built_in: &Components) -> Result<(Self, Lines), EngineError> {
        let source = fs::read(path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => unusable(path, "file not found"),
            _ => unusable(path, error),
        })?;
        Self::parse(&source, built_in).map_err(|(line, problem)| problem.at(path, line))
    }

    /// Refuses to replace anything but a scene of this version, because an agent that mistypes the
    /// path would lose a script or a picture. The scene may be broken below its first line.
    pub fn write(&self, path: &str) -> Result<(), EngineError> {
        match File::open(path) {
            Ok(file) => {
                let mut line = Vec::new();
                BufReader::new(file)
                    .read_until(b'\n', &mut line)
                    .map_err(|error| unusable(path, error))?;
                check_header(&String::from_utf8_lossy(&line)).map_err(|problem| {
                    unusable(path, format!("{problem}, so the file was kept"))
                })?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(unusable(path, error)),
        }
        // A crash or a full disk in the middle of a write must not cost the last good scene.
        let draft = format!("{path}.{}.tmp", process::id());
        let mut file = File::create_new(&draft).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => unusable(path, "its folder does not exist"),
            // Not `AlreadyExists`, because Windows denies access instead if it is a folder.
            _ if fs::symlink_metadata(&draft).is_ok() => {
                let reason = "already exists, and save needs this path for its draft";
                unusable(&draft, reason)
            }
            _ => unusable(path, error),
        })?;
        let written = file
            .write_all(self.to_string().as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        written
            .and_then(|()| fs::rename(&draft, path))
            .map_err(|error| {
                // The first error is the one to report.
                let _ = fs::remove_file(&draft);
                unusable(path, error)
            })
    }

    /// On failure, also returns the number of the line that has the problem.
    fn parse(source: &[u8], built_in: &Components) -> Result<(Self, Lines), (usize, EngineError)> {
        let text = str::from_utf8(source).map_err(|error| {
            let valid = &source[..error.valid_up_to()];
            let line = 1 + valid.iter().filter(|it| **it == b'\n').count();
            (line, syntax("this is not UTF-8 text"))
        })?;
        let mut lines = text.lines();
        check_header(lines.next().unwrap_or_default()).map_err(|it| (1, it))?;
        let mut parser = Parser {
            built_in,
            schema: built_in.clone(),
            scripts: Vec::new(),
            defined: Components::new(),
            next_id: None,
            entities: BTreeMap::new(),
            entity: None,
            lines: Lines::default(),
        };
        let mut last = 1;
        for (index, line) in lines.enumerate() {
            last = index + 2;
            let mut line = Line(line);
            if !line.is_done() {
                parser.read(&mut line, last).map_err(|it| (last, it))?;
            }
        }
        let next_id = parser
            .next_id
            .ok_or_else(|| (last, syntax("the scene ends without a next-id")))?;
        let scene = Self {
            scripts: parser.scripts,
            defined: parser.defined,
            world: WorldState {
                next_id,
                entities: parser.entities,
            },
        };
        Ok((scene, parser.lines))
    }
}

/// Decides from the first line of a file whether `load` reads it and whether `save` may replace it.
fn check_header(line: &str) -> Result<(), EngineError> {
    let header = line.strip_prefix(BYTE_ORDER_MARK).unwrap_or(line).trim();
    if header == HEADER {
        return Ok(());
    }
    Err(syntax(if header.starts_with(TITLE) {
        format!("only `{HEADER}` can be read, not `{header}`")
    } else {
        // Without quoting the line, which can be a whole file of another kind.
        format!("not a scene, the first line has to be `{HEADER}`")
    }))
}

fn unusable(path: &str, reason: impl ToString) -> EngineError {
    EngineError::SceneFile {
        path: path.to_owned(),
        reason: reason.to_string(),
    }
}

fn syntax(problem: impl Into<String>) -> EngineError {
    EngineError::SceneSyntax(problem.into())
}

struct Parser<'a> {
    built_in: &'a Components,
    /// Built-in and defined components together.
    schema: Components,
    scripts: Vec<String>,
    defined: Components,
    /// Absent above the `next-id` line.
    next_id: Option<EntityId>,
    entities: BTreeMap<EntityId, Components>,
    /// The entity that the next components belong to.
    entity: Option<EntityId>,
    lines: Lines,
}

impl Parser<'_> {
    fn read(&mut self, line: &mut Line, number: usize) -> Result<(), EngineError> {
        let word = line.word();
        let Some(next_id) = self.next_id else {
            return self.read_preamble(word, line, number);
        };
        // A game may define a component with the name of a keyword.
        let is_component = self.schema.contains_key(word);
        match (word, self.entity) {
            ("entity", _) if !is_component || line.has_digit() => {
                self.read_entity(line.id()?, next_id)?;
                line.end()
            }
            ("script" | "define" | "next-id", _) if !is_component => {
                Err(syntax(format!("{word} has no place below next-id")))
            }
            (_, None) => Err(syntax(format!("expected `entity`, got `{word}`"))),
            (component, Some(id)) => self.read_component(id, component, line, number),
        }
    }

    fn read_preamble(
        &mut self,
        word: &str,
        line: &mut Line,
        number: usize,
    ) -> Result<(), EngineError> {
        match word {
            "script" => {
                let path = line.text()?;
                self.lines.scripts.push((path.clone(), number));
                self.scripts.push(path);
            }
            "define" => {
                let component = line.word();
                let fields = line.fields(component)?.into_iter();
                let fields = fields.map(|(path, value)| (path.field, value)).collect();
                check_definition(self.built_in, component, &fields)?;
                if self.defined.contains_key(component) {
                    return Err(syntax(format!("{component} is defined twice")));
                }
                self.schema.insert(component.to_owned(), fields.clone());
                self.defined.insert(component.to_owned(), fields);
            }
            "next-id" => {
                let id = line.id()?;
                if id > ID_LIMIT {
                    return Err(syntax(format!("next-id cannot exceed {ID_LIMIT}")));
                }
                self.next_id = Some(id);
            }
            _ => {
                return Err(syntax(format!(
                    "expected `script`, `define` or `next-id`, got `{word}`"
                )));
            }
        }
        line.end()
    }

    fn read_entity(&mut self, id: EntityId, next_id: EntityId) -> Result<(), EngineError> {
        if id >= next_id {
            let error = format!("entity {id} is not below next-id, which is {next_id}");
            return Err(syntax(error));
        }
        if self.entities.insert(id, Components::new()).is_some() {
            return Err(syntax(format!("entity {id} appears twice")));
        }
        self.entity = Some(id);
        Ok(())
    }

    fn read_component(
        &mut self,
        id: EntityId,
        component: &str,
        line: &mut Line,
        number: usize,
    ) -> Result<(), EngineError> {
        known_component(&self.schema, component)?;
        let fields = line.fields(component)?;
        let key = (id, component.to_owned());
        if self.lines.components.insert(key, number).is_some() {
            return Err(syntax(format!("entity {id} has {component} twice")));
        }
        let components = self.entities.entry(id).or_default();
        apply(&self.schema, components, &[component.to_owned()], &fields)
    }
}

/// What is left to read of one line.
struct Line<'a>(&'a str);

impl<'a> Line<'a> {
    fn is_done(&mut self) -> bool {
        self.0 = self.0.trim_start();
        self.0.is_empty() || self.0.starts_with('#')
    }

    fn has_digit(&self) -> bool {
        self.0
            .trim_start()
            .starts_with(|it: char| it.is_ascii_digit())
    }

    fn end(&mut self) -> Result<(), EngineError> {
        if self.is_done() {
            return Ok(());
        }
        let word = self.until(&[]);
        Err(syntax(format!("expected the line to end before `{word}`")))
    }

    /// Everything up to a space, a comment or one of `stops`.
    fn until(&mut self, stops: &[char]) -> &'a str {
        self.0 = self.0.trim_start();
        let end = self
            .0
            .find(|it: char| it.is_whitespace() || it == '#' || stops.contains(&it));
        let (word, rest) = self.0.split_at(end.unwrap_or(self.0.len()));
        self.0 = rest;
        word
    }

    fn word(&mut self) -> &'a str {
        self.until(&['='])
    }

    fn id(&mut self) -> Result<EntityId, EngineError> {
        let id = self.until(&[]);
        id.parse()
            .map(EntityId)
            .map_err(|_| syntax(format!("expected an id, got `{id}`")))
    }

    /// Reads `field=value` until the line ends.
    fn fields(
        &mut self,
        component: &str,
    ) -> Result<BTreeMap<FieldPath, ComponentValue>, EngineError> {
        let mut fields = BTreeMap::new();
        while !self.is_done() {
            let field = self.word();
            self.0 = self
                .0
                .trim_start()
                .strip_prefix('=')
                .ok_or_else(|| syntax(format!("expected field=value, got `{field}`")))?;
            let path = FieldPath {
                component: component.to_owned(),
                field: field.to_owned(),
            };
            let value = self.value(&path)?;
            if fields.contains_key(&path) {
                return Err(syntax(format!("{path} appears twice")));
            }
            fields.insert(path, value);
        }
        Ok(fields)
    }

    fn value(&mut self, path: &FieldPath) -> Result<ComponentValue, EngineError> {
        if self.0.trim_start().starts_with('"') {
            return self.text().map(ComponentValue::Text);
        }
        let word = self.until(&[]);
        unquoted(word).ok_or_else(|| {
            syntax(format!(
                "{path} expects true, false, a number, x,y,z or \"text\", got `{word}`"
            ))
        })
    }

    fn text(&mut self) -> Result<String, EngineError> {
        self.0 = self.0.trim_start();
        let Some(rest) = self.0.strip_prefix('"') else {
            let word = self.until(&[]);
            return Err(syntax(format!("expected \"text\", got `{word}`")));
        };
        let mut text = String::new();
        let mut characters = rest.chars();
        loop {
            text.push(match characters.next() {
                Some('"') => break,
                Some('\\') => unescape(&mut characters)?,
                Some(other) => other,
                None => return Err(syntax("a \" is missing at the end of the text")),
            });
        }
        self.0 = characters.as_str();
        Ok(text)
    }
}

fn unquoted(word: &str) -> Option<ComponentValue> {
    if let Ok(value) = word.parse() {
        return Some(ComponentValue::Bool(value));
    }
    if let Ok(value) = word.parse() {
        return Some(ComponentValue::Int(value));
    }
    let numbers: Vec<f32> = word
        .split(',')
        .map(|it| it.parse().ok())
        .collect::<Option<_>>()?;
    match numbers[..] {
        [value] => Some(ComponentValue::Float(value)),
        [x, y, z] => Some(ComponentValue::Vec3(Vec3 { x, y, z })),
        _ => None,
    }
}

fn unescape(characters: &mut Chars) -> Result<char, EngineError> {
    let code = |characters: &mut Chars| {
        let mut digits = (0..4).map(|_| characters.next()?.to_digit(16));
        char::from_u32(digits.try_fold(0, |code, digit| Some(code * 16 + digit?))?)
    };
    match characters.next() {
        Some(it @ ('"' | '\\')) => Some(it),
        Some('n') => Some('\n'),
        Some('r') => Some('\r'),
        Some('t') => Some('\t'),
        Some('u') => code(characters),
        _ => None,
    }
    .ok_or_else(|| syntax("unknown escape in the text, where a backslash is written twice"))
}

impl fmt::Display for Scene {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{HEADER}")?;
        if !self.scripts.is_empty() {
            writeln!(f)?;
        }
        for path in &self.scripts {
            writeln!(f, "script {}", quoted(path))?;
        }
        if !self.defined.is_empty() {
            writeln!(f)?;
        }
        for (component, fields) in &self.defined {
            write!(f, "define ")?;
            write_component(f, component, fields)?;
        }
        writeln!(f, "\nnext-id {}", self.world.next_id)?;
        for (id, components) in &self.world.entities {
            writeln!(f, "\nentity {id}")?;
            for (component, fields) in components {
                write!(f, "  ")?;
                write_component(f, component, fields)?;
            }
        }
        Ok(())
    }
}

/// Writes every field, even at its default, so that a new default cannot change an old level.
fn write_component(
    f: &mut fmt::Formatter<'_>,
    component: &str,
    fields: &BTreeMap<String, ComponentValue>,
) -> fmt::Result {
    f.write_str(component)?;
    for (field, value) in fields {
        write!(f, " {field}={}", exact(value))?;
    }
    writeln!(f)
}

/// Unlike the protocol's rounded output, keeps the type, every bit of a float and any text.
fn exact(value: &ComponentValue) -> String {
    match value {
        ComponentValue::Bool(value) => value.to_string(),
        ComponentValue::Int(value) => value.to_string(),
        // `Debug` prints the fewest digits that parse back to the same bits. It always adds a point
        // or an exponent, which is what tells a float from an int.
        ComponentValue::Float(value) => format!("{value:?}"),
        ComponentValue::Vec3(Vec3 { x, y, z }) => [x, y, z]
            .map(|it| {
                let float = format!("{it:?}");
                float.strip_suffix(".0").unwrap_or(&float).to_owned()
            })
            .join(","),
        ComponentValue::Text(text) => quoted(text),
    }
}

fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted += "\\\"",
            '\\' => quoted += "\\\\",
            '\n' => quoted += "\\n",
            '\r' => quoted += "\\r",
            '\t' => quoted += "\\t",
            // One of these is enough for git to treat the whole file as binary.
            other if other.is_control() => quoted += &format!("\\u{:04x}", u32::from(other)),
            other => quoted.push(other),
        }
    }
    quoted + "\""
}
