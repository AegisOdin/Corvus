use std::fmt;

use crate::value::{
    ComponentValue, Components, EntityId, FieldPath, SnapshotId, Vec3, write_escaped,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    /// Every registered component with its default values. Only the types are printed.
    Schema(Components),
    Rows {
        select: Vec<FieldPath>,
        rows: Vec<Row>,
    },
    /// Prints nothing for a miss.
    Raycast(Option<Hit>),
    Diff(Vec<Change>),
    Trace(Trace),
    /// One line per run, which starts with its index.
    Traces(Vec<Trace>),
    Snapshot(SnapshotId),
    /// The file that now holds the picture, and the size of the picture in pixels.
    Captured {
        path: String,
        size: [u32; 2],
    },
    Error(Failure),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    /// Stable identifier that agents can branch on.
    pub code: &'static str,
    pub message: String,
}

/// One query result, with values in the order of the query's `select`.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: EntityId,
    pub values: Vec<ComponentValue>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub id: EntityId,
    pub distance: f32,
    pub point: Vec3,
}

/// New entities and components are listed by name only. Their values are one `query` away, and
/// whoever created them usually knows them already.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Spawned {
        id: EntityId,
        components: Vec<String>,
    },
    Modified {
        id: EntityId,
        added: Vec<String>,
        removed: Vec<String>,
        fields: Vec<(FieldPath, ComponentValue)>,
    },
    Despawned {
        id: EntityId,
    },
}

/// What happened in a run. One that fails reports everything up to that point first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trace {
    pub events: Vec<TraceEvent>,
    pub failure: Option<Failure>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TraceEvent {
    pub frame: u32,
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Two solid bodies started touching.
    Collision(EntityId, EntityId),
    /// A body, second, entered a sensor, first.
    Trigger(EntityId, EntityId),
    /// Raised by gameplay code, such as `Reached(Goal)`.
    Signal { name: String, argument: String },
    /// A script played the sound file at this path.
    Sound(String),
    /// Debug output of a script. Always reported, because someone asked for it in the code.
    Print(String),
}

impl Event {
    /// The names of all events but signals. No signal may take one, or nobody could tell from a trace
    /// what really happened.
    pub const RESERVED: [&str; 4] = ["Collision", "Trigger", "Sound", "print"];

    /// The name that `watch` matches against.
    pub fn name(&self) -> &str {
        let [collision, trigger, sound, print] = Self::RESERVED;
        match self {
            Self::Collision(..) => collision,
            Self::Trigger(..) => trigger,
            Self::Signal { name, .. } => name,
            Self::Sound(_) => sound,
            Self::Print(_) => print,
        }
    }
}

impl fmt::Display for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema(components) => {
                for (component, fields) in components {
                    f.write_str(component)?;
                    for (field, default) in fields {
                        write!(f, "\t{field}:{}", default.kind())?;
                    }
                    writeln!(f)?;
                }
            }
            Self::Rows { select, rows } => {
                f.write_str("id")?;
                for path in select {
                    write!(f, "\t{path}")?;
                }
                writeln!(f)?;
                for row in rows {
                    row.id.fmt(f)?;
                    for value in &row.values {
                        write!(f, "\t{value}")?;
                    }
                    writeln!(f)?;
                }
            }
            Self::Raycast(None) => {}
            Self::Raycast(Some(hit)) => {
                let distance = ComponentValue::Float(hit.distance);
                let point = ComponentValue::Vec3(hit.point);
                writeln!(f, "hit\t{}\t{distance}\t{point}", hit.id)?;
            }
            Self::Diff(changes) => {
                for change in changes {
                    writeln!(f, "{change}")?;
                }
            }
            Self::Trace(Trace { events, failure }) => {
                for TraceEvent { frame, event } in events {
                    writeln!(f, "{frame}\t{event}")?;
                }
                if let Some(failure) = failure {
                    writeln!(f, "{failure}")?;
                }
            }
            Self::Traces(traces) => {
                for (index, Trace { events, failure }) in traces.iter().enumerate() {
                    index.fmt(f)?;
                    for TraceEvent { frame, event } in events {
                        write!(f, "\t{frame}:")?;
                        // On its own line, this event takes two cells.
                        if let Event::Print(text) = event {
                            write_call(f, event.name(), text)?;
                        } else {
                            event.fmt(f)?;
                        }
                    }
                    if let Some(failure) = failure {
                        write!(f, "\t{failure}")?;
                    }
                    writeln!(f)?;
                }
            }
            Self::Snapshot(id) => writeln!(f, "snapshot\t{id}")?,
            Self::Captured { path, size } => {
                f.write_str("capture\t")?;
                write_escaped(f, path)?;
                writeln!(f, "\t{}\t{}", size[0], size[1])?;
            }
            Self::Error(failure) => writeln!(f, "{failure}")?,
        }
        writeln!(f)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "!\t{}\t", self.code)?;
        write_escaped(f, &self.message)
    }
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawned { id, components } => {
                write!(f, "+\t{id}")?;
                if !components.is_empty() {
                    write!(f, "\t{}", components.join(","))?;
                }
                Ok(())
            }
            Self::Modified {
                id,
                added,
                removed,
                fields,
            } => {
                write!(f, "~\t{id}")?;
                for component in added {
                    write!(f, "\t+{component}")?;
                }
                for component in removed {
                    write!(f, "\t-{component}")?;
                }
                for (path, value) in fields {
                    write!(f, "\t{path}={value}")?;
                }
                Ok(())
            }
            Self::Despawned { id } => write!(f, "-\t{id}"),
        }
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Collision(a, b) | Self::Trigger(a, b) => {
                write!(f, "{}({a},{b})", self.name())
            }
            Self::Signal { name, argument } => write_call(f, name, argument),
            Self::Sound(path) => write_call(f, self.name(), path),
            Self::Print(text) => {
                f.write_str("print\t")?;
                write_escaped(f, text)
            }
        }
    }
}

fn write_call(f: &mut fmt::Formatter<'_>, name: &str, argument: &str) -> fmt::Result {
    write_escaped(f, name)?;
    f.write_str("(")?;
    write_escaped(f, argument)?;
    f.write_str(")")
}
