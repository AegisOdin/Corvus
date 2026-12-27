use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use engine_core::{RejectedValue, SimulationRunner, WorldBackend, WorldState};
use engine_protocol::{ComponentValue, Components, EntityId, Event, FieldPath, Query, Row, Vec3};

const JUMP_FRAMES: u32 = 30;
const STEP: f32 = 0.1;

/// A one-dimensional platformer without Bevy. The player walks right, crates block it unless it is
/// in the air, and passing the goal raises `Reached(Goal)`.
pub struct MemoryBackend {
    schema: Components,
    state: Rc<RefCell<WorldState>>,
    airborne: u32,
    touching: Option<EntityId>,
}

impl MemoryBackend {
    /// Also returns a handle to the world, so that tests can compare it exactly.
    pub fn new() -> (Self, Rc<RefCell<WorldState>>) {
        let origin = ComponentValue::Vec3(Vec3::from([0.0; 3]));
        let state = Rc::new(RefCell::new(WorldState {
            next_id: EntityId(1),
            entities: BTreeMap::new(),
        }));
        let backend = Self {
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
                ("Player".into(), BTreeMap::new()),
                ("Transform".into(), BTreeMap::from([("pos".into(), origin)])),
            ]),
            state: Rc::clone(&state),
            airborne: 0,
            touching: None,
        };
        (backend, state)
    }

    fn find(&self, tag: &str) -> Vec<(EntityId, Vec3)> {
        let state = self.state.borrow();
        let tagged = state.entities.iter().filter(|(_, it)| it.contains_key(tag));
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
            if query.near.is_none() && query.in_aabb.is_none() {
                return true;
            }
            let Some(Vec3 { x, y, z }) = position(components) else {
                return false;
            };
            let near = query.near.is_none_or(|near| {
                let (dx, dy, dz) = (x - near.at.x, y - near.at.y, z - near.at.z);
                dx * dx + dy * dy + dz * dz <= near.radius * near.radius
            });
            let in_aabb = query.in_aabb.is_none_or(|aabb| {
                (aabb.min.x..=aabb.max.x).contains(&x)
                    && (aabb.min.y..=aabb.max.y).contains(&y)
                    && (aabb.min.z..=aabb.max.z).contains(&z)
            });
            near && in_aabb
        };
        let state = self.state.borrow();
        let matches = state.entities.iter().filter(|(_, components)| {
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

    fn read(&self, id: EntityId) -> Option<Components> {
        self.state.borrow().entities.get(&id).cloned()
    }

    fn spawn(&mut self, components: &Components) -> Result<EntityId, RejectedValue> {
        accept(components)?;
        let mut state = self.state.borrow_mut();
        let id = state.next_id;
        state.next_id = EntityId(id.0 + 1);
        state.entities.insert(id, components.clone());
        Ok(id)
    }

    fn write(&mut self, id: EntityId, components: &Components) -> Result<(), RejectedValue> {
        accept(components)?;
        self.state
            .borrow_mut()
            .entities
            .insert(id, components.clone());
        Ok(())
    }

    fn despawn(&mut self, id: EntityId) {
        self.state.borrow_mut().entities.remove(&id);
    }

    fn capture(&self) -> WorldState {
        self.state.borrow().clone()
    }

    fn restore(&mut self, state: &WorldState) -> Result<(), RejectedValue> {
        *self.state.borrow_mut() = state.clone();
        Ok(())
    }
}

impl SimulationRunner for MemoryBackend {
    fn begin(&mut self, _seed: u64) {
        self.airborne = 0;
        self.touching = None;
    }

    fn step(&mut self, held: &BTreeSet<&str>) -> Vec<Event> {
        let Some(&(player, Vec3 { x, y, z })) = self.find("Player").first() else {
            return vec![];
        };
        self.airborne = if held.contains("Jump") && self.airborne == 0 {
            JUMP_FRAMES
        } else {
            self.airborne.saturating_sub(1)
        };
        if !held.contains("MoveRight") {
            return vec![];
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
            return started
                .map(|id| Event::Collision(player, id))
                .into_iter()
                .collect();
        }
        if let Some(components) = self.state.borrow_mut().entities.get_mut(&player) {
            let moved = ComponentValue::Vec3(Vec3 { x: target, y, z });
            components.insert("Transform".into(), BTreeMap::from([("pos".into(), moved)]));
        }
        let goals = self.find("Goal").into_iter();
        goals
            .filter(|(_, at)| x < at.x && target >= at.x)
            .map(|_| Event::Signal {
                name: "Reached".into(),
                argument: "Goal".into(),
            })
            .collect()
    }
}
