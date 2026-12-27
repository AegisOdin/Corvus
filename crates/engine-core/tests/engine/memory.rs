use std::collections::{BTreeMap, BTreeSet};

use engine_core::{
    AssetError, AssetStore, Breakdown, RejectedEntity, RejectedValue, RenderError, Renderer,
    SimulationRunner, WorldBackend, WorldState,
};
use engine_protocol::{
    Capture, ComponentValue, Components, EntityId, Event, FieldPath, Hit, Query, Ray, Row, Vec3,
};

const JUMP_FRAMES: u32 = 30;
const STEP: f32 = 0.1;

/// A one-dimensional platformer without Bevy. The player walks right, crates block it unless it is
/// in the air, and passing the goal raises `Reached(Goal)`.
pub struct MemoryBackend {
    schema: Components,
    state: WorldState,
    airborne: u32,
    touching: Option<EntityId>,
}

impl Default for MemoryBackend {
    fn default() -> Self {
        let origin = ComponentValue::Vec3(Vec3::from([0.0; 3]));
        Self {
            schema: Components::from([
                ("Crate".into(), BTreeMap::new()),
                ("Goal".into(), BTreeMap::new()),
                (
                    "Health".into(),
                    BTreeMap::from([
                        ("current".into(), ComponentValue::Int(3)),
                        ("regen".into(), ComponentValue::Float(0.0)),
                    ]),
                ),
                (
                    "Model".into(),
                    BTreeMap::from([("path".into(), ComponentValue::Text(String::new()))]),
                ),
                ("Player".into(), BTreeMap::new()),
                ("Transform".into(), BTreeMap::from([("pos".into(), origin)])),
            ]),
            state: WorldState {
                next_id: EntityId(1),
                entities: BTreeMap::new(),
            },
            airborne: 0,
            touching: None,
        }
    }
}

impl MemoryBackend {
    fn find(&self, tag: &str) -> Vec<(EntityId, Vec3)> {
        let tagged = self
            .state
            .entities
            .iter()
            .filter(|(_, it)| it.contains_key(tag));
        tagged
            .filter_map(|(&id, it)| Some((id, position(it)?)))
            .collect()
    }
}

fn position(components: &Components) -> Option<Vec3> {
    match components.get("Transform")?.get("pos")? {
        ComponentValue::Vec3(position) => Some(*position),
        _ => None,
    }
}

fn accept(components: &Components) -> Result<(), RejectedValue> {
    match components.get("Health").and_then(|it| it.get("current")) {
        Some(ComponentValue::Int(..0)) => Err(RejectedValue {
            path: FieldPath {
                component: "Health".into(),
                field: "current".into(),
            },
            reason: "must be 0 or more".into(),
        }),
        _ => Ok(()),
    }
}

impl WorldBackend for MemoryBackend {
    fn schema(&self) -> &Components {
        &self.schema
    }

    fn query(&self, query: &Query) -> Vec<Row> {
        let in_range = |components: &Components| {
            let at = position(components);
            query
                .near
                .is_none_or(|near| at.is_some_and(|at| near.contains(at)))
                && query
                    .in_aabb
                    .is_none_or(|aabb| at.is_some_and(|at| aabb.contains(at)))
        };
        let matches = self.state.entities.iter().filter(|(_, components)| {
            query.with.iter().all(|name| components.contains_key(name))
                && !query.without.iter().any(|it| components.contains_key(it))
                && in_range(components)
        });
        // Reversed, because the port lets backends answer in any order.
        matches
            .rev()
            .filter_map(|(&id, components)| {
                let field = |path: &FieldPath| components.get(&path.component)?.get(&path.field);
                let values = query.select.iter().map(|path| field(path).cloned());
                Some(Row {
                    id,
                    values: values.collect::<Option<_>>()?,
                })
            })
            .collect()
    }

    /// Crates are the only solids, and only rays along +x can hit them.
    fn raycast(&self, ray: &Ray) -> Option<Hit> {
        let crates = self.find("Crate").into_iter();
        crates
            .filter(|(id, _)| ray.ignore != Some(*id))
            .map(|(id, at)| (id, at.x - 0.5 - ray.from.x))
            .filter(|(_, distance)| {
                ray.dir.x > 0.0 && (0.0..=ray.max.unwrap_or(f32::MAX)).contains(distance)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, distance)| Hit {
                id,
                distance,
                point: Vec3 {
                    x: ray.from.x + distance,
                    ..ray.from
                },
            })
    }

    fn read(&self, id: EntityId) -> Option<Components> {
        self.state.entities.get(&id).cloned()
    }

    fn has(&self, id: EntityId, component: &str) -> bool {
        let components = self.state.entities.get(&id);
        components.is_some_and(|it| it.contains_key(component))
    }

    fn read_field(&self, id: EntityId, path: &FieldPath) -> Option<ComponentValue> {
        let components = self.state.entities.get(&id)?;
        components.get(&path.component)?.get(&path.field).cloned()
    }

    fn next_id(&self) -> EntityId {
        self.state.next_id
    }

    fn spawn(&mut self, components: &Components) -> Result<EntityId, RejectedValue> {
        accept(components)?;
        let id = self.state.next_id;
        self.state.next_id = EntityId(id.0 + 1);
        self.state.entities.insert(id, components.clone());
        Ok(id)
    }

    fn write(&mut self, id: EntityId, components: &Components) -> Result<(), RejectedValue> {
        accept(components)?;
        self.state.entities.insert(id, components.clone());
        Ok(())
    }

    fn write_field(
        &mut self,
        id: EntityId,
        path: &FieldPath,
        value: &ComponentValue,
    ) -> Result<(), RejectedValue> {
        let mut components = self.read(id).unwrap_or_default();
        if let Some(fields) = components.get_mut(&path.component) {
            fields.insert(path.field.clone(), value.clone());
        }
        self.write(id, &components)
    }

    fn despawn(&mut self, id: EntityId) {
        self.state.entities.remove(&id);
    }

    fn capture(&self) -> WorldState {
        self.state.clone()
    }

    fn restore(&mut self, state: &WorldState) -> Result<(), RejectedEntity> {
        for (&id, components) in &state.entities {
            accept(components).map_err(|value| RejectedEntity { id, value })?;
        }
        self.state = state.clone();
        Ok(())
    }
}

impl SimulationRunner for MemoryBackend {
    fn begin(&mut self, world: &WorldState) -> Result<(), RejectedEntity> {
        self.airborne = 0;
        self.touching = None;
        self.restore(world)
    }

    fn step(&mut self, held: &BTreeSet<&str>) -> Result<Vec<Event>, Breakdown> {
        let Some(&(player, Vec3 { x, y, z })) = self.find("Player").first() else {
            return Ok(vec![]);
        };
        self.airborne = if held.contains("Jump") && self.airborne == 0 {
            JUMP_FRAMES
        } else {
            self.airborne.saturating_sub(1)
        };
        if !held.contains("MoveRight") {
            return Ok(vec![]);
        }
        let target = x + STEP;
        let blocker = self
            .find("Crate")
            .into_iter()
            .find(|(_, at)| self.airborne == 0 && (target - at.x).abs() < 0.5)
            .map(|(id, _)| id);
        let started = blocker.filter(|_| blocker != self.touching);
        self.touching = blocker;
        if blocker.is_some() {
            let events = started.map(|id| Event::Collision(player, id));
            return Ok(events.into_iter().collect());
        }
        if let Some(components) = self.state.entities.get_mut(&player) {
            let moved = ComponentValue::Vec3(Vec3 { x: target, y, z });
            components.insert("Transform".into(), BTreeMap::from([("pos".into(), moved)]));
        }
        let goals = self.find("Goal").into_iter();
        let events = goals
            .filter(|(_, at)| x < at.x && target >= at.x)
            .map(|_| Event::Signal {
                name: "Reached".into(),
                argument: "Goal".into(),
            });
        Ok(events.collect())
    }
}

impl Renderer for MemoryBackend {
    fn draw(&mut self, _world: &WorldState, _capture: &Capture) -> Result<(), RenderError> {
        Err(RenderError::NoGpu("this backend cannot draw".into()))
    }
}

/// There is one file of each kind.
impl AssetStore for MemoryBackend {
    fn check_model(&self, path: &str) -> Result<(), AssetError> {
        only("crate.glb", path)
    }

    fn check_sound(&self, path: &str) -> Result<(), AssetError> {
        only("win.ogg", path)
    }
}

fn only(file: &str, path: &str) -> Result<(), AssetError> {
    if path == file {
        return Ok(());
    }
    Err(AssetError {
        path: path.into(),
        reason: "does not exist".into(),
    })
}
