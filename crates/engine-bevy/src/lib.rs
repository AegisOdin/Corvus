//! Bevy adapter for the `engine-core` ports. Its public API must not expose Bevy types.

mod components;
mod simulation;

use std::collections::{BTreeMap, BTreeSet};

use avian3d::prelude::{Collider, Sensor};
use bevy::prelude::{App, Entity, EntityRef, Transform};
use engine_core::{RejectedValue, SimulationRunner, WorldBackend, WorldState};
use engine_protocol::{Components, EntityId, Event, Hit, Query, Ray, Row};

use components::{neutral, vector};

pub struct BevyBackend {
    schema: Components,
    app: App,
    entities: BTreeMap<EntityId, Entity>,
    next_id: EntityId,
}

impl Default for BevyBackend {
    fn default() -> Self {
        Self {
            schema: components::schema(),
            app: simulation::app(),
            entities: BTreeMap::new(),
            next_id: EntityId(1),
        }
    }
}

impl BevyBackend {
    fn entity(&self, id: EntityId) -> Option<EntityRef<'_>> {
        self.app.world().get_entity(*self.entities.get(&id)?).ok()
    }

    fn iter(&self) -> impl Iterator<Item = (EntityId, EntityRef<'_>)> {
        self.entities
            .keys()
            .filter_map(|&id| Some((id, self.entity(id)?)))
    }

    fn components(&self, entity: EntityRef) -> Components {
        let present = self
            .schema
            .iter()
            .filter(|(name, _)| components::has(entity, name));
        present
            .map(|(name, fields)| {
                let values = fields.keys().filter_map(|field| {
                    let value = components::field(entity, name, field)?;
                    Some((field.clone(), value))
                });
                (name.clone(), values.collect())
            })
            .collect()
    }
}

impl WorldBackend for BevyBackend {
    fn schema(&self) -> &Components {
        &self.schema
    }

    fn query(&self, query: &Query) -> Vec<Row> {
        let matches = self.iter().filter(|(_, entity)| {
            let at = entity.get::<Transform>().map(|it| neutral(it.translation));
            let has = |name: &String| components::has(*entity, name);
            query.with.iter().all(has)
                && !query.without.iter().any(has)
                && query
                    .near
                    .is_none_or(|near| at.is_some_and(|at| near.contains(at)))
                && query
                    .in_aabb
                    .is_none_or(|aabb| at.is_some_and(|at| aabb.contains(at)))
        });
        matches
            .filter_map(|(id, entity)| {
                let values = query
                    .select
                    .iter()
                    .map(|path| components::field(entity, &path.component, &path.field));
                Some(Row {
                    id,
                    values: values.collect::<Option<_>>()?,
                })
            })
            .collect()
    }

    // Walks the colliders instead of using avian's `SpatialQuery`, whose trees only catch up with
    // edits on the next step.
    fn raycast(&self, ray: &Ray) -> Option<Hit> {
        let from = vector(ray.from);
        let dir = vector(ray.dir).normalize();
        let max = ray.max.unwrap_or(f32::MAX);
        let hits = self.iter().filter_map(|(id, entity)| {
            if entity.contains::<Sensor>() {
                return None;
            }
            let (transform, collider) = entity.get_components::<(&Transform, &Collider)>().ok()?;
            let (distance, _) = collider.cast_ray(
                transform.translation,
                transform.rotation,
                from,
                dir,
                max,
                true,
            )?;
            Some(Hit {
                id,
                distance,
                point: neutral(from + dir * distance),
            })
        });
        hits.min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    fn read(&self, id: EntityId) -> Option<Components> {
        Some(self.components(self.entity(id)?))
    }

    fn spawn(&mut self, components: &Components) -> Result<EntityId, RejectedValue> {
        components::check_bounds(components)?;
        let id = self.next_id;
        let entity = components::spawn(self.app.world_mut(), id, components)?;
        self.entities.insert(id, entity);
        self.next_id = EntityId(id.0 + 1);
        Ok(id)
    }

    fn write(&mut self, id: EntityId, components: &Components) -> Result<(), RejectedValue> {
        components::check_bounds(components)?;
        let entity = components::spawn(self.app.world_mut(), id, components)?;
        if let Some(previous) = self.entities.insert(id, entity) {
            self.app.world_mut().despawn(previous);
        }
        Ok(())
    }

    fn despawn(&mut self, id: EntityId) {
        if let Some(entity) = self.entities.remove(&id) {
            self.app.world_mut().despawn(entity);
        }
    }

    fn capture(&self) -> WorldState {
        WorldState {
            next_id: self.next_id,
            entities: self
                .iter()
                .map(|(id, entity)| (id, self.components(entity)))
                .collect(),
        }
    }

    // A fresh `App` is the only cheap way to be sure that nothing survives: avian3d keeps contacts,
    // impulses, sleep timers and search trees in private resources.
    fn restore(&mut self, state: &WorldState) -> Result<(), RejectedValue> {
        let mut app = simulation::app();
        let mut entities = BTreeMap::new();
        for (&id, components) in &state.entities {
            entities.insert(id, components::spawn(app.world_mut(), id, components)?);
        }
        self.app = app;
        self.entities = entities;
        self.next_id = state.next_id;
        Ok(())
    }
}

impl SimulationRunner for BevyBackend {
    // Physics draws no random numbers, so the seed has nothing to do here.
    fn begin(&mut self, _seed: u64) -> Result<(), RejectedValue> {
        self.restore(&self.capture())
    }

    fn step(&mut self, held: &BTreeSet<&str>) -> Vec<Event> {
        simulation::step(&mut self.app, held)
    }
}
