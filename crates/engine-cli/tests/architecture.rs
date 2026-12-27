//! Fails when a manifest crosses one of the crate boundaries described in ARCHITECTURE.md.

#![allow(clippy::unwrap_used)]

use std::{collections::BTreeMap, process::Command};

const WORKSPACE_EDGES: [(&str, &[&str]); 5] = [
    ("engine-bevy", &["engine-core", "engine-protocol"]),
    (
        "engine-cli",
        &[
            "engine-bevy",
            "engine-core",
            "engine-protocol",
            "engine-scripting",
        ],
    ),
    ("engine-core", &["engine-protocol"]),
    ("engine-protocol", &[]),
    ("engine-scripting", &["engine-core", "engine-protocol"]),
];

const BACKEND_PREFIXES: [&str; 3] = ["avian", "bevy", "wgpu"];

/// Direct dependencies of every workspace crate, of any kind and for any target.
fn direct_dependencies() -> BTreeMap<String, Vec<String>> {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let name = |value: &serde_json::Value| value["name"].as_str().unwrap().to_owned();
    metadata["packages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|package| {
            let mut dependencies: Vec<_> = package["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .map(name)
                .collect();
            dependencies.sort();
            dependencies.dedup();
            (name(package), dependencies)
        })
        .collect()
}

#[test]
fn workspace_edges_match_the_architecture() {
    let mut actual = direct_dependencies();
    for dependencies in actual.values_mut() {
        dependencies.retain(|name| name.starts_with("engine-"));
    }
    let expected = WORKSPACE_EDGES
        .map(|(name, edges)| {
            (
                name.to_owned(),
                edges.iter().map(|&edge| edge.to_owned()).collect(),
            )
        })
        .into();
    assert_eq!(actual, expected);
}

#[test]
fn only_engine_bevy_depends_on_the_backend() {
    let mut dependencies = direct_dependencies();
    dependencies.remove("engine-bevy");
    for (name, dependencies) in dependencies {
        let leaked: Vec<_> = dependencies
            .iter()
            .filter(|dependency| {
                BACKEND_PREFIXES
                    .iter()
                    .any(|prefix| dependency.starts_with(prefix))
            })
            .collect();
        assert!(leaked.is_empty(), "{name} depends on {leaked:?}");
    }
}
