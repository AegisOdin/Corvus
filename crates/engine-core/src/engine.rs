use std::collections::{BTreeMap, BTreeSet};

use engine_protocol::{
    Capture, Change, Command, ComponentValue, Components, Event, Failure, FieldPath, Response,
    Simulation, SnapshotId, TraceEvent,
};

use crate::{
    error::EngineError,
    ports::{
        Frame, RejectedEntity, RejectedValue, Renderer, ScriptRuntime, SimulationRunner,
        WorldBackend,
    },
    scene::Scene,
    state::{WorldState, diff, entity_diff},
    world::{MODEL, World, check_definition, is_finite, model},
};

/// Longest side of a picture, in pixels. More than a model can make out, and within the reach of any
/// GPU.
pub(crate) const LARGEST_CAPTURE: u32 = 4096;

/// Executes protocol commands against a backend and owns the rules that no backend may bend.
pub struct Engine<B, S> {
    backend: B,
    scripts: S,
    /// The files that `scripts` runs.
    script_paths: Vec<String>,
    /// The backend's components and the ones defined at run time.
    schema: Components,
    snapshots: BTreeMap<SnapshotId, Snapshot>,
    next_snapshot: SnapshotId,
}

struct Snapshot {
    world: WorldState,
    schema: Components,
}

impl<B: WorldBackend + SimulationRunner + Renderer, S: ScriptRuntime> Engine<B, S> {
    pub fn new(backend: B, scripts: S) -> Self {
        Self {
            schema: backend.schema().clone(),
            backend,
            scripts,
            script_paths: Vec::new(),
            snapshots: BTreeMap::new(),
            next_snapshot: SnapshotId(1),
        }
    }

    /// The exact world, where protocol output is rounded.
    pub fn state(&self) -> WorldState {
        self.backend.capture()
    }

    /// Answers one line of JSONL. Failures become error responses, so a session survives them.
    pub fn respond(&mut self, line: &str) -> Response {
        Command::parse(line)
            .map_err(EngineError::from)
            .and_then(|command| self.execute(command))
            .unwrap_or_else(|error| {
                Response::Error(Failure {
                    code: error.code(),
                    message: error.to_string(),
                })
            })
    }

    pub fn execute(&mut self, command: Command) -> Result<Response, EngineError> {
        match command {
            Command::Schema {} => Ok(Response::Schema(self.schema.clone())),
            Command::Query(query) => {
                let rows = self.world().query(&query)?;
                let select = query.select;
                Ok(Response::Rows { select, rows })
            }
            Command::Raycast(ray) => Ok(Response::Raycast(self.world().raycast(&ray)?)),
            Command::Define { component, fields } => self.define(&component, &fields),
            Command::Spawn(spawn) => {
                let mut world = self.world();
                let id = world.spawn(&spawn)?;
                let components = world.read(id)?.into_keys().collect();
                Ok(Response::Diff(vec![Change::Spawned { id, components }]))
            }
            Command::Set {
                id,
                add,
                remove,
                fields,
            } => {
                let mut world = self.world();
                let before = world.read(id)?;
                world.set(id, &add, &remove, &fields)?;
                let change = entity_diff(id, &before, &world.read(id)?);
                Ok(Response::Diff(change.into_iter().collect()))
            }
            Command::Despawn { id } => {
                self.world().despawn(id)?;
                Ok(Response::Diff(vec![Change::Despawned { id }]))
            }
            Command::Diff { since } => {
                let changes = diff(&self.snapshot(since)?.world, &self.backend.capture());
                Ok(Response::Diff(changes))
            }
            Command::Snapshot {} => {
                let id = self.next_snapshot;
                self.next_snapshot = SnapshotId(id.0 + 1);
                let snapshot = Snapshot {
                    world: self.backend.capture(),
                    schema: self.schema.clone(),
                };
                self.snapshots.insert(id, snapshot);
                Ok(Response::Snapshot(id))
            }
            Command::Commit { snapshot } => {
                self.snapshot(snapshot)?;
                // Later snapshots were taken inside the transaction that ends here.
                self.snapshots.split_off(&snapshot);
                Ok(Response::Diff(Vec::new()))
            }
            Command::Rollback { snapshot } => {
                let before = self.backend.capture();
                let Snapshot { world, schema } = self.snapshot(snapshot)?;
                let (world, schema) = (world.clone(), schema.clone());
                self.backend.restore(&world)?;
                self.schema = schema;
                // Later snapshots describe a future that no longer happened. This one stays, so an
                // agent can try again without taking another.
                self.snapshots.split_off(&SnapshotId(snapshot.0 + 1));
                Ok(Response::Diff(diff(&before, &world)))
            }
            Command::Scripts { paths } => {
                self.scripts.load(&paths)?;
                self.script_paths = paths;
                Ok(Response::Diff(Vec::new()))
            }
            Command::Save { path } => {
                self.scene()?.write(&path)?;
                Ok(Response::Diff(Vec::new()))
            }
            Command::Load { path } => self.load(&path),
            Command::Simulate(simulation) => self.simulate(&simulation),
            Command::Capture(capture) => {
                check_view(&capture)?;
                self.backend.draw(&self.backend.capture(), &capture)?;
                let Capture { path, size, .. } = capture;
                Ok(Response::Captured { path, size })
            }
        }
    }

    /// Entities that already have the component keep the values whose field and type survive.
    fn define(
        &mut self,
        component: &str,
        fields: &BTreeMap<String, ComponentValue>,
    ) -> Result<Response, EngineError> {
        check_definition(self.backend.schema(), component, fields)?;
        self.schema.insert(component.to_owned(), fields.clone());

        let before = self.backend.capture();
        for (&id, components) in &before.entities {
            let Some(old) = components.get(component) else {
                continue;
            };
            let mut values = fields.clone();
            for (field, value) in &mut values {
                if let Some(kept) = old.get(field).filter(|it| it.kind() == value.kind()) {
                    *value = kept.clone();
                }
            }
            let mut components = components.clone();
            components.insert(component.to_owned(), values);
            self.backend.write(id, &components)?;
        }
        Ok(Response::Diff(diff(&before, &self.backend.capture())))
    }

    fn scene(&self) -> Result<Scene, EngineError> {
        let built_in = self.backend.schema();
        let mut defined = self.schema.clone();
        defined.retain(|name, _| !built_in.contains_key(name));
        let world = self.backend.capture();
        // Only a run that broke down leaves such a world. No scene can hold it, and writing one
        // would replace the last good version of the level.
        for (&id, components) in &world.entities {
            for (component, fields) in components {
                if let Some((field, _)) = fields.iter().find(|(_, value)| !is_finite(value)) {
                    let path = FieldPath {
                        component: component.clone(),
                        field: field.clone(),
                    };
                    let reason = "must be finite to be saved".to_owned();
                    let value = RejectedValue { path, reason };
                    return Err(RejectedEntity { id, value }.into());
                }
            }
        }
        Ok(Scene {
            scripts: self.script_paths.clone(),
            defined,
            world,
        })
    }

    /// Changes the world, the schema and the scripts together or not at all.
    fn load(&mut self, path: &str) -> Result<Response, EngineError> {
        let (scene, lines) = Scene::read(path, self.backend.schema())?;
        // `restore` does not look at models, so that a rollback never reads the disk.
        let mut models = BTreeSet::new();
        for (&id, components) in &scene.world.entities {
            if let Some(model) = model(components)
                && models.insert(model)
                && let Err(error) = self.world().check_model(model)
            {
                return Err(error.at(path, lines.of_component(id, MODEL)));
            }
        }
        let before = self.backend.capture();
        if let Err(error) = self.backend.restore(&scene.world) {
            let line = lines.of_value(&error);
            return Err(EngineError::Rejected(error.value).at(path, line));
        }
        // Scripts go last, because the previous ones might not load again.
        if let Err(error) = self.scripts.load(&scene.scripts) {
            self.backend.restore(&before)?;
            let line = lines.of_script(&error);
            return Err(EngineError::Script(error).at(path, line));
        }
        self.script_paths = scene.scripts;
        self.schema = self.backend.schema().clone();
        self.schema.extend(scene.defined);
        Ok(Response::Diff(diff(&before, &self.backend.capture())))
    }

    fn simulate(&mut self, simulation: &Simulation) -> Result<Response, EngineError> {
        let frames = simulation.frames;
        for span in &simulation.inputs {
            if span.from >= span.until || span.until > frames {
                return Err(EngineError::InvalidInput {
                    span: span.clone(),
                    frames,
                });
            }
        }
        self.scripts.begin(simulation.seed)?;
        self.backend.begin()?;
        let is_watched = |event: &Event| {
            matches!(event, Event::Print(_)) || simulation.watch.iter().any(|it| it == event.name())
        };
        let mut trace = Vec::new();
        for frame in 0..frames {
            let held = simulation
                .inputs
                .iter()
                .filter(|span| (span.from..span.until).contains(&frame))
                .map(|span| span.action.as_str())
                .collect();
            let mut events = Vec::new();
            let result = self.step(frame, &held, &mut events);
            let events = events.into_iter().filter(is_watched);
            trace.extend(events.map(|event| TraceEvent { frame, event }));
            if let Err(error) = result {
                return Ok(Response::Trace {
                    events: trace,
                    failure: Some(Failure {
                        code: error.code(),
                        message: format!("frame {frame}: {error}"),
                    }),
                });
            }
        }
        Ok(Response::Trace {
            events: trace,
            failure: None,
        })
    }

    fn step(
        &mut self,
        number: u32,
        held: &BTreeSet<&str>,
        events: &mut Vec<Event>,
    ) -> Result<(), EngineError> {
        self.scripts.update(Frame {
            number,
            world: World::new(&mut self.backend, &self.schema),
            held,
            events,
        })?;
        let contacts = self.backend.step(held)?;
        events.extend_from_slice(&contacts);
        self.scripts.react(
            Frame {
                number,
                world: World::new(&mut self.backend, &self.schema),
                held,
                events,
            },
            &contacts,
        )?;
        Ok(())
    }

    fn world(&mut self) -> World<'_> {
        World::new(&mut self.backend, &self.schema)
    }

    fn snapshot(&self, id: SnapshotId) -> Result<&Snapshot, EngineError> {
        self.snapshots
            .get(&id)
            .ok_or(EngineError::UnknownSnapshot(id))
    }
}

fn check_view(capture: &Capture) -> Result<(), EngineError> {
    let (from, at) = (capture.from, capture.at);
    let [x, y, z] = [at.x - from.x, at.y - from.y, at.z - from.z];
    // As in `raycast`, `is_normal` also rejects a direction that cannot be normalized.
    let valid = (x * x + y * y + z * z).is_normal()
        && capture.ortho.is_none_or(|it| it.is_normal() && it > 0.0)
        && capture
            .size
            .iter()
            .all(|side| (1..=LARGEST_CAPTURE).contains(side));
    if valid {
        Ok(())
    } else {
        Err(EngineError::InvalidView)
    }
}
