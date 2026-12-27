use std::collections::{BTreeMap, BTreeSet};

use engine_protocol::{
    Change, Command, Components, EntityId, Query, Response, Simulation, SnapshotId, TraceEvent,
    Vec3,
};

use crate::{
    edit,
    error::EngineError,
    ports::{SimulationRunner, WorldBackend},
    world::{WorldState, diff, entity_diff, spawned},
};

/// Executes protocol commands against a backend and owns the rules that no backend may bend.
pub struct Engine<B> {
    backend: B,
    snapshots: BTreeMap<SnapshotId, WorldState>,
    next_snapshot: SnapshotId,
}

impl<B: WorldBackend + SimulationRunner> Engine<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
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
            .unwrap_or_else(|error| Response::Error {
                code: error.code(),
                message: error.to_string(),
            })
    }

    pub fn execute(&mut self, command: Command) -> Result<Response, EngineError> {
        match command {
            Command::Schema {} => Ok(Response::Schema(self.backend.schema().clone())),
            Command::Query(query) => self.query(query),
            Command::Raycast(ray) => {
                let Vec3 { x, y, z } = ray.dir;
                // `is_normal` also rejects lengths that would overflow or vanish when normalized.
                let valid = ray.from.is_finite()
                    && (x * x + y * y + z * z).is_normal()
                    && ray.max.is_none_or(|max| max.is_finite() && max >= 0.0);
                if !valid {
                    return Err(EngineError::InvalidRay);
                }
                Ok(Response::Raycast(self.backend.raycast(&ray)))
            }
            Command::Spawn { add, fields } => {
                let mut components = Components::new();
                edit::apply(self.backend.schema(), &mut components, &add, &fields)?;
                let id = self.backend.spawn(&components)?;
                Ok(Response::Diff(vec![spawned(id, &self.read(id)?)]))
            }
            Command::Set {
                id,
                add,
                remove,
                fields,
            } => {
                let before = self.read(id)?;
                let mut components = before.clone();
                edit::apply(self.backend.schema(), &mut components, &add, &fields)?;
                for name in &remove {
                    edit::known_component(self.backend.schema(), name)?;
                    components.remove(name);
                }
                self.backend.write(id, &components)?;
                let change = entity_diff(id, &before, &self.read(id)?);
                Ok(Response::Diff(change.into_iter().collect()))
            }
            Command::Despawn { id } => {
                self.read(id)?;
                self.backend.despawn(id);
                Ok(Response::Diff(vec![Change::Despawned { id }]))
            }
            Command::Diff { since } => {
                let changes = diff(self.snapshot(since)?, &self.backend.capture());
                Ok(Response::Diff(changes))
            }
            Command::Snapshot {} => {
                let id = self.next_snapshot;
                self.next_snapshot = SnapshotId(id.0 + 1);
                self.snapshots.insert(id, self.backend.capture());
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
                let target = self.snapshot(snapshot)?.clone();
                self.backend.restore(&target)?;
                // Later snapshots describe a future that no longer happened. This one stays, so an
                // agent can try again without taking another.
                self.snapshots.split_off(&SnapshotId(snapshot.0 + 1));
                Ok(Response::Diff(diff(&before, &target)))
            }
            Command::Simulate(simulation) => self.simulate(&simulation),
        }
    }

    fn query(&self, query: Query) -> Result<Response, EngineError> {
        let schema = self.backend.schema();
        for path in &query.select {
            edit::known_field(schema, path)?;
        }
        for name in query.with.iter().chain(&query.without) {
            edit::known_component(schema, name)?;
        }
        if let Some(near) = query.near
            && !(near.at.is_finite() && near.radius.is_finite() && near.radius >= 0.0)
        {
            return Err(EngineError::InvalidNear);
        }
        if let Some(aabb) = query.in_aabb {
            let (min, max) = (aabb.min, aabb.max);
            let ordered = min.x <= max.x && min.y <= max.y && min.z <= max.z;
            if !(min.is_finite() && max.is_finite() && ordered) {
                return Err(EngineError::InvalidAabb);
            }
        }
        let mut rows = self.backend.query(&query);
        rows.sort_unstable_by_key(|row| row.id);
        Ok(Response::Rows {
            select: query.select,
            rows,
        })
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
        self.backend.begin(simulation.seed)?;
        let mut trace = Vec::new();
        for frame in 0..frames {
            let held: BTreeSet<_> = simulation
                .inputs
                .iter()
                .filter(|span| (span.from..span.until).contains(&frame))
                .map(|span| span.action.as_str())
                .collect();
            let events = self.backend.step(&held).into_iter();
            trace.extend(
                events
                    .filter(|event| simulation.watch.iter().any(|name| name == event.name()))
                    .map(|event| TraceEvent { frame, event }),
            );
        }
        Ok(Response::Trace(trace))
    }

    fn read(&self, id: EntityId) -> Result<Components, EngineError> {
        self.backend.read(id).ok_or(EngineError::UnknownEntity(id))
    }

    fn snapshot(&self, id: SnapshotId) -> Result<&WorldState, EngineError> {
        self.snapshots
            .get(&id)
            .ok_or(EngineError::UnknownSnapshot(id))
    }
}
