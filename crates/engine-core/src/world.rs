use std::collections::BTreeMap;

use engine_protocol::{Change, ComponentValue, Components, EntityId, FieldPath};

/// Everything that defines a world between two steps. Snapshots are values of this type.
#[derive(Debug, Clone, PartialEq)]
pub struct WorldState {
    /// Part of the state so that entities spawned after a rollback get the same ids again.
    pub next_id: EntityId,
    pub entities: BTreeMap<EntityId, Components>,
}

/// Lists what turned `before` into `after`, ordered by entity id.
pub fn diff(before: &WorldState, after: &WorldState) -> Vec<Change> {
    let mut changes = BTreeMap::new();
    for (&id, components) in &before.entities {
        match after.entities.get(&id) {
            Some(now) => {
                if let Some(change) = entity_diff(id, components, now) {
                    changes.insert(id, change);
                }
            }
            None => {
                changes.insert(id, Change::Despawned { id });
            }
        }
    }
    for (&id, components) in &after.entities {
        if !before.entities.contains_key(&id) {
            changes.insert(id, spawned(id, components));
        }
    }
    changes.into_values().collect()
}

pub(crate) fn spawned(id: EntityId, components: &Components) -> Change {
    Change::Spawned {
        id,
        components: components.keys().cloned().collect(),
    }
}

pub(crate) fn entity_diff(id: EntityId, before: &Components, after: &Components) -> Option<Change> {
    let missing_from = |other: &Components, components: &Components| -> Vec<String> {
        components
            .keys()
            .filter(|name| !other.contains_key(*name))
            .cloned()
            .collect()
    };
    let added = missing_from(before, after);
    let removed = missing_from(after, before);
    let mut fields = Vec::new();
    for (component, now) in after {
        let Some(then) = before.get(component) else {
            continue;
        };
        for (field, value) in now {
            if then
                .get(field)
                .is_none_or(|old| looks_different(old, value))
            {
                let path = FieldPath {
                    component: component.clone(),
                    field: field.clone(),
                };
                fields.push((path, value.clone()));
            }
        }
    }
    let unchanged = added.is_empty() && removed.is_empty() && fields.is_empty();
    (!unchanged).then_some(Change::Modified {
        id,
        added,
        removed,
        fields,
    })
}

/// Physics leaves resting bodies jittering far below what the protocol prints. Reporting them would
/// spend tokens on lines that repeat what the agent already knows.
fn looks_different(old: &ComponentValue, new: &ComponentValue) -> bool {
    old != new && old.to_string() != new.to_string()
}
