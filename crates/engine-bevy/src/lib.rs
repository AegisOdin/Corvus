//! Bevy adapter for the `engine-core` ports. Its public API must not expose Bevy types.

mod components;
mod files;
mod models;
mod render;
mod simulation;
mod sounds;
#[cfg_attr(all(target_os = "linux", not(feature = "alsa")), path = "silence.rs")]
mod speakers;
mod stage;
mod window;

use std::collections::{BTreeMap, BTreeSet};

use avian3d::prelude::{Collider, Sensor};
use bevy::prelude::{App, Entity, EntityRef, Transform};
use engine_core::{
    AssetError, AssetStore, Breakdown, RejectedEntity, RejectedValue, RenderError, Renderer,
    SimulationRunner, WorldBackend, WorldState,
};
use engine_protocol::{
    Capture, ComponentValue, Components, EntityId, Event, FieldPath, Hit, Query, Ray, Row,
};

use components::{Stored, neutral, vector};
use render::Studio;

pub use window::{Keys, WindowError, show};

pub struct BevyBackend {
    schema: Components,
    app: App,
    entities: BTreeMap<EntityId, Entity>,
    next_id: EntityId,
    /// Exists from the first capture on.
    studio: Option<Studio>,
}

impl Default for BevyBackend {
    fn default() -> Self {
        Self {
            schema: components::schema(),
            app: simulation::app(),
            entities: BTreeMap::new(),
            next_id: EntityId(1),
            studio: None,
        }
    }
}

impl BevyBackend {
    fn entity(&self, id: EntityId) -> Option<EntityRef<'_>> {
        self.app.world().get_entity(*self.entities.get(&id)?).ok()
    }

    fn iter(&self) -> impl Iterator<Item = (EntityId, EntityRef<'_>)> {
        let world = self.app.world();
        let entities = self.entities.iter();
        entities.filter_map(|(&id, &entity)| Some((id, world.get_entity(entity).ok()?)))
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
            .chain(
                entity
                    .get::<Stored>()
                    .into_iter()
                    .flat_map(|it| it.0.clone()),
            )
            .collect()
    }
}

impl WorldBackend for BevyBackend {
    fn schema(&self) -> &Components {
        &self.schema
    }

    fn query(&self, query: &Query) -> Vec<Row> {
        let matches = self.iter().filter(|(_, entity)| {
            let at = || entity.get::<Transform>().map(|it| neutral(it.translation));
            let has = |name: &String| components::has(*entity, name);
            query.with.iter().all(has)
                && !query.without.iter().any(has)
                && query
                    .near
                    .is_none_or(|near| at().is_some_and(|at| near.contains(at)))
                && query
                    .in_aabb
                    .is_none_or(|aabb| at().is_some_and(|at| aabb.contains(at)))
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
            if ray.ignore == Some(id) || entity.contains::<Sensor>() {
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

    fn has(&self, id: EntityId, component: &str) -> bool {
        let entity = self.entity(id);
        entity.is_some_and(|it| components::has(it, component))
    }

    fn read_field(&self, id: EntityId, path: &FieldPath) -> Option<ComponentValue> {
        components::field(self.entity(id)?, &path.component, &path.field)
    }

    fn next_id(&self) -> EntityId {
        self.next_id
    }

    fn spawn(&mut self, components: &Components) -> Result<EntityId, RejectedValue> {
        components::check_bounds(&self.schema, Some(&Components::new()), components)?;
        let id = self.next_id;
        let entity = components::spawn(self.app.world_mut(), &self.schema, id, components)?;
        self.entities.insert(id, entity);
        self.next_id = EntityId(id.0 + 1);
        Ok(id)
    }

    fn write(&mut self, id: EntityId, components: &Components) -> Result<(), RejectedValue> {
        let before = self.read(id).unwrap_or_default();
        components::check_bounds(&self.schema, Some(&before), components)?;
        let world = self.app.world_mut();
        if let Some(&entity) = self.entities.get(&id)
            && let Ok(mut entity) = world.get_entity_mut(entity)
            && components::update(&mut entity, &self.schema, &before, components)
        {
            return Ok(());
        }
        let entity = components::spawn(world, &self.schema, id, components)?;
        if let Some(previous) = self.entities.insert(id, entity) {
            self.app.world_mut().despawn(previous);
        }
        Ok(())
    }

    fn write_field(
        &mut self,
        id: EntityId,
        path: &FieldPath,
        value: &ComponentValue,
    ) -> Result<(), RejectedValue> {
        if let Some(&entity) = self.entities.get(&id)
            && let Ok(mut entity) = self.app.world_mut().get_entity_mut(entity)
            && components::update_field(&mut entity, path, value)?
        {
            return Ok(());
        }
        let mut components = self.read(id).unwrap_or_default();
        let fields = components.entry(path.component.clone()).or_default();
        fields.insert(path.field.clone(), value.clone());
        self.write(id, &components)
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
    fn restore(&mut self, state: &WorldState) -> Result<(), RejectedEntity> {
        let mut app = simulation::app();
        let mut entities = BTreeMap::new();
        for (&id, components) in &state.entities {
            let entity = components::check_bounds(&self.schema, None, components)
                .and_then(|()| components::spawn(app.world_mut(), &self.schema, id, components))
                .map_err(|value| RejectedEntity { id, value })?;
            entities.insert(id, entity);
        }
        self.app = app;
        self.entities = entities;
        self.next_id = state.next_id;
        Ok(())
    }
}

impl SimulationRunner for BevyBackend {
    fn begin(&mut self, world: &WorldState) -> Result<(), RejectedEntity> {
        self.restore(world)
    }

    fn step(&mut self, held: &BTreeSet<&str>) -> Result<Vec<Event>, Breakdown> {
        simulation::step(&mut self.app, held)
    }
}

impl Renderer for BevyBackend {
    fn draw(&mut self, world: &WorldState, capture: &Capture) -> Result<(), RenderError> {
        let mut studio = match self.studio.take() {
            Some(studio) => studio,
            None => Studio::new()?,
        };
        let pixels = studio.shoot(world, capture);
        // After the GPU failed the studio is not put back, and the next capture starts with a new one.
        if !matches!(pixels, Err(RenderError::Failed(_))) {
            self.studio = Some(studio);
        }
        render::write(capture, &pixels?)
    }
}

impl AssetStore for BevyBackend {
    fn check_model(&self, path: &str) -> Result<(), AssetError> {
        models::read(path).map(drop)
    }

    fn check_sound(&self, path: &str) -> Result<(), AssetError> {
        sounds::check(path)
    }
}
