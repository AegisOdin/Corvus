//! What there is to see, in an `App` of its own, so nothing here can reach the simulation.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Display,
    mem,
    path::{Path, PathBuf},
    sync::Arc,
};

use bevy::{
    app::{Plugins, TaskPoolPlugin},
    asset::{
        AssetApp, AssetLoadError, AssetPlugin, AssetServer, LoadState,
        io::{
            AssetSourceBuilder, AssetSourceId,
            memory::{Dir, MemoryAssetReader, Value},
        },
    },
    camera::{
        CameraPlugin, ClearColorConfig, ScalingMode, primitives::Aabb,
        visibility::DynamicSkinnedMeshBounds,
    },
    core_pipeline::{CorePipelinePlugin, tonemapping::Tonemapping},
    diagnostic::FrameCountPlugin,
    ecs::entity::EntityHashMap,
    gltf::{Gltf, GltfLoaderSettings, GltfPlugin},
    image::ImagePlugin,
    light::{
        CascadeShadowConfig, CascadeShadowConfigBuilder, LightPlugin, NotShadowCaster,
        cluster::GlobalClusterSettings,
    },
    mesh::{
        MeshPlugin,
        morph::{MeshMorphWeights, MorphWeights},
        skinning::SkinnedMesh,
    },
    pbr::PbrPlugin,
    prelude::{
        AlphaMode, AmbientLight, App, Assets, Camera, Camera3d, Capsule3d, ChildOf, Color, Cuboid,
        DirectionalLight, Entity, GlobalTransform, Handle, Mesh, Mesh3d, MeshMaterial3d, Mut,
        OrthographicProjection, PerspectiveProjection, Projection, Resource, Sphere,
        StandardMaterial, Transform, TransformPlugin, Vec3, Visibility, World,
    },
    render::{
        RenderPlugin,
        error_handler::{RenderErrorHandler, RenderErrorPolicy},
        renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue},
        settings::RenderCreation,
    },
    tasks::block_on,
    time::TimePlugin,
    world_serialization::WorldAsset,
};
use engine_core::{AssetError, RenderError, WorldState};
use engine_protocol::EntityId;

use crate::{
    components::{self, Graybox, Look, Shape, ShapeKind},
    models,
};

const BACKGROUND: Color = Color::srgb(0.85, 0.89, 0.93);

/// Shadows end this far from the camera, in meters. Stretched further they would be too coarse to
/// show where a body stands.
const SHADOW_REACH: f32 = 200.0;

/// The folder of `Stage::files` with the models that are being loaded.
const LOADING: &str = "loading";

/// The world as somebody sees it. Lives next to its `App`, because only that can run the loading.
pub(crate) struct Stage {
    pub camera: Entity,
    sun: Entity,
    cube: Handle<Mesh>,
    ball: Handle<Mesh>,
    /// Where bevy finds the models that it has to load.
    files: Dir,
    /// By path.
    models: BTreeMap<String, Model>,
    /// How many models were loaded so far.
    loads: u64,
    props: BTreeMap<EntityId, Prop>,
}

struct Model {
    bytes: Arc<Vec<u8>>,
    gltf: Handle<Gltf>,
}

/// What stands for an entity of the world.
struct Prop {
    outfit: Outfit,
    entity: Entity,
}

/// All that a prop has to be made anew for. Its place may change at any time.
#[derive(PartialEq)]
enum Outfit {
    Graybox(Graybox),
    Model(Handle<Gltf>),
}

/// What wgpu complained about.
#[derive(Resource)]
pub(crate) struct Failure(pub String);

impl Stage {
    /// Pictures and windows differ in `window` alone.
    pub fn new<M>(window: impl Plugins<M>) -> Result<(App, Self), RenderError> {
        let files = Dir::default();
        let reader = MemoryAssetReader {
            root: files.clone(),
        };
        let mut app = App::new();
        app.register_asset_source(
            AssetSourceId::Default,
            AssetSourceBuilder::new(move || Box::new(reader.clone())),
        )
        .add_plugins((
            TaskPoolPlugin::default(),
            FrameCountPlugin,
            TimePlugin,
            TransformPlugin,
            window,
            AssetPlugin::default(),
            RenderPlugin {
                render_creation: gpu()?,
                ..Default::default()
            },
            ImagePlugin::default(),
            MeshPlugin,
            CameraPlugin,
            LightPlugin,
            CorePipelinePlugin,
            GltfPlugin::default(),
            PbrPlugin::default(),
        ))
        // `GltfPlugin` leaves this to a plugin that also needs the features that `unpack` avoids.
        .init_asset::<WorldAsset>()
        .insert_resource(RenderErrorHandler(|error, world, _| {
            world.insert_resource(Failure(format!("{:?} {}", error.ty, error.description)));
            RenderErrorPolicy::StopRendering
        }));
        app.finish();
        app.cleanup();

        let world = app.world_mut();
        // Clusters sort many small lights, and here there is one large one. On the GPU they would take
        // shaders that DirectX 12 needs seconds to compile.
        world.resource_mut::<GlobalClusterSettings>().gpu_clustering = None;
        let mut meshes = world.resource_mut::<Assets<Mesh>>();
        let cube = meshes.add(Cuboid::default());
        let ball = meshes.add(Sphere::default());
        let camera = world.spawn((
            Camera3d::default(),
            Camera {
                clear_color: ClearColorConfig::Custom(BACKGROUND),
                ..Default::default()
            },
            Tonemapping::None,
            AmbientLight {
                brightness: 450.0,
                ..Default::default()
            },
        ));
        let camera = camera.id();
        // Comes from the upper left of a front view, so that the top, the front and the sides of a
        // box have different shades.
        let sun = world.spawn((
            DirectionalLight {
                illuminance: 2000.0,
                shadow_maps_enabled: true,
                ..Default::default()
            },
            Transform::default().looking_to(Vec3::new(0.4, -1.0, -0.6), Vec3::Y),
        ));
        let sun = sun.id();
        let stage = Self {
            camera,
            sun,
            cube,
            ball,
            files,
            models: BTreeMap::new(),
            loads: 0,
            props: BTreeMap::new(),
        };
        Ok((app, stage))
    }

    /// Forgets the models that `state` does not show, and those whose files changed. The others stay
    /// as they are, because decoding can take longer than everything else.
    pub fn refresh(&mut self, state: &WorldState) {
        self.files.remove_dir(Path::new(LOADING));
        let shown: BTreeSet<_> = paths(state).collect();
        self.models.retain(|path, model| {
            shown.contains(path.as_str()) && models::read(path).is_ok_and(|it| it == *model.bytes)
        });
    }

    /// Starts to load the models that `state` shows for the first time.
    pub fn load(&mut self, world: &World, state: &WorldState) -> Result<(), RenderError> {
        for path in paths(state) {
            if !self.models.contains_key(path) {
                let model = self.start_loading(world, models::read(path)?);
                self.models.insert(path.to_owned(), model);
            }
        }
        Ok(())
    }

    /// Whether every model can be shown.
    pub fn is_loaded(&mut self, world: &World) -> Result<bool, RenderError> {
        let server = world.resource::<AssetServer>();
        let mut is_complete = true;
        for (path, model) in &self.models {
            match server.load_state(&model.gltf) {
                LoadState::Loaded => {}
                LoadState::Failed(error) => {
                    let error = AssetError {
                        path: path.clone(),
                        reason: broken(&error),
                    };
                    self.models.clear();
                    return Err(error.into());
                }
                _ => is_complete = false,
            }
        }
        Ok(is_complete)
    }

    fn start_loading(&mut self, world: &World, bytes: Vec<u8>) -> Model {
        let bytes = Arc::new(bytes);
        // Bevy would show the old content again if a name came back.
        self.loads += 1;
        let name = PathBuf::from(format!("{LOADING}/{}.glb", self.loads));
        self.files.insert_asset(&name, Value::Vec(bytes.clone()));
        let server = world.resource::<AssetServer>();
        let gltf = server
            .load_builder()
            .with_settings(|settings: &mut GltfLoaderSettings| {
                settings.load_cameras = false;
                settings.load_lights = false;
            })
            .load(name);
        Model { bytes, gltf }
    }

    /// Shows `state`, except for the models that are not ready.
    pub fn furnish(&mut self, world: &mut World, state: &WorldState) {
        let mut last = mem::take(&mut self.props);
        for (&id, components) in &state.entities {
            let Some((mut place, look)) = components::look(components) else {
                continue;
            };
            let outfit = match look {
                Look::Graybox(graybox) => {
                    if graybox.shape.kind != ShapeKind::Capsule {
                        place.scale *= graybox.shape.size;
                    }
                    Outfit::Graybox(graybox)
                }
                Look::Model(path) => {
                    let gltf = self.models.get(path).map(|it| &it.gltf);
                    match gltf.filter(|it| world.resource::<Assets<Gltf>>().contains(*it)) {
                        Some(gltf) => Outfit::Model(gltf.clone()),
                        None => continue,
                    }
                }
            };
            let entity = match last.remove(&id) {
                Some(prop) if prop.outfit == outfit => {
                    world.entity_mut(prop.entity).insert(place);
                    prop.entity
                }
                other => {
                    if let Some(prop) = other {
                        world.despawn(prop.entity);
                    }
                    self.dress(world, id, &outfit, place)
                }
            };
            self.props.insert(id, Prop { outfit, entity });
        }
        for prop in last.into_values() {
            world.despawn(prop.entity);
        }
    }

    fn dress(&self, world: &mut World, id: EntityId, outfit: &Outfit, place: Transform) -> Entity {
        let graybox = match outfit {
            Outfit::Graybox(graybox) => graybox,
            Outfit::Model(gltf) => {
                let prop = world.spawn((place, Visibility::default())).id();
                unpack(world, gltf, prop);
                return prop;
            }
        };
        let Shape { kind, size } = graybox.shape;
        let mesh = match kind {
            ShapeKind::Cuboid => self.cube.clone(),
            ShapeKind::Sphere => self.ball.clone(),
            ShapeKind::Capsule => {
                let capsule = Capsule3d::new(size.x / 2.0, size.y - size.x);
                world.resource_mut::<Assets<Mesh>>().add(capsule)
            }
        };
        let material = StandardMaterial {
            base_color: color(id, graybox),
            alpha_mode: if graybox.sensor {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            perceptual_roughness: 1.0,
            reflectance: 0.0,
            ..Default::default()
        };
        let material = world
            .resource_mut::<Assets<StandardMaterial>>()
            .add(material);
        let mut prop = world.spawn((Mesh3d(mesh), MeshMaterial3d(material), place));
        if graybox.sensor {
            prop.insert(NotShadowCaster);
        }
        prop.id()
    }

    /// Looks from one point towards another. `ortho` makes the view orthographic, with that height.
    pub fn aim(&mut self, world: &mut World, from: Vec3, at: Vec3, ortho: Option<f32>) {
        let far = depth(world, from);
        // Straight up and straight down keep x to the right, as if the camera had tilted from a
        // view along -z.
        let up = if from.x == at.x && from.z == at.z {
            Vec3::Z * (at.y - from.y).signum()
        } else {
            Vec3::Y
        };
        let projection = match ortho {
            Some(viewport_height) => Projection::Orthographic(OrthographicProjection {
                far,
                scaling_mode: ScalingMode::FixedVertical { viewport_height },
                ..OrthographicProjection::default_3d()
            }),
            None => Projection::Perspective(PerspectiveProjection {
                far,
                ..Default::default()
            }),
        };
        world.entity_mut(self.camera).insert((
            Transform::from_translation(from).looking_at(at, up),
            projection,
        ));
        let reach = far.min(SHADOW_REACH);
        let shadows: CascadeShadowConfig = CascadeShadowConfigBuilder {
            num_cascades: 2,
            first_cascade_far_bound: reach / 4.0,
            maximum_distance: reach,
            ..Default::default()
        }
        .build();
        world.entity_mut(self.sun).insert(shadows);
    }
}

fn paths(state: &WorldState) -> impl Iterator<Item = &str> {
    let looks = state.entities.values().filter_map(components::look);
    looks.filter_map(|(_, look)| match look {
        Look::Model(path) => Some(path),
        Look::Graybox(_) => None,
    })
}

/// The distance from `eye` to the farthest point of what there is to see.
fn depth(world: &mut World, eye: Vec3) -> f32 {
    let mut meshes = world.query::<(&Aabb, &GlobalTransform)>();
    let far = meshes.iter(world).map(|(aabb, place)| {
        let center = place.affine().transform_point3a(aabb.center);
        eye.distance(center.into()) + place.radius_vec3a(aabb.half_extents)
    });
    far.fold(1.0, f32::max)
}

/// `RenderPlugin` would look for a GPU by itself, but it panics when there is none. It would also
/// turn on every feature of the GPU, and with them twice as many shaders to compile.
fn gpu() -> Result<RenderCreation, RenderError> {
    let instance = wgpu::InstanceDescriptor::new_without_display_handle_from_env();
    let instance = wgpu::Instance::new(instance);
    let adapter = instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    });
    let adapter = block_on(adapter).map_err(|error| RenderError::NoGpu(error.to_string()))?;
    let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::default().or_worse_values_from(&adapter.limits()),
        ..Default::default()
    }))
    .map_err(|error| RenderError::NoGpu(error.to_string()))?;
    Ok(RenderCreation::manual(
        RenderDevice::new(device),
        RenderQueue::new(queue),
        RenderAdapterInfo::new(adapter.get_info()),
        RenderAdapter::new(adapter),
        RenderInstance::new(instance),
    ))
}

/// Depends on nothing but the entity, so that agents can follow it from one picture to the next.
/// What is part of the scenery has a dull color, and what moves or reacts has a vivid one.
fn color(id: EntityId, graybox: &Graybox) -> Color {
    // The golden angle keeps the hues of neighbouring ids far apart.
    let hue = (id.0 as f64 * 137.507_764) % 360.0;
    let (lightness, chroma) = if graybox.moves || graybox.sensor {
        (0.65, 0.17)
    } else {
        (0.75, 0.05)
    };
    let alpha = if graybox.sensor { 0.45 } else { 1.0 };
    Color::oklcha(lightness, chroma, hue as f32, alpha)
}

/// Puts the scene of `gltf` below `prop`. Bevy can do it too, but only with the features `serialize`
/// and `reflect_auto_register`, which would slow down every `App`, those that simulate included.
fn unpack(world: &mut World, gltf: &Handle<Gltf>, prop: Entity) {
    world.resource_scope(|world, scenes: Mut<Assets<WorldAsset>>| {
        let gltf = world.resource::<Assets<Gltf>>().get(gltf);
        let scene = gltf.and_then(|it| it.default_scene.as_ref().or(it.scenes.first()));
        let Some(scene) = scene.and_then(|it| scenes.get(it)) else {
            return;
        };
        let nodes = || {
            let all = scene.world.iter_entities();
            all.filter_map(|node| Some((node, *node.get::<Transform>()?)))
        };
        let copies: EntityHashMap<Entity> = nodes()
            .map(|(node, _)| (node.id(), world.spawn_empty().id()))
            .collect();
        let copy_of = |node: Entity| copies.get(&node).copied().unwrap_or(prop);
        for (node, place) in nodes() {
            let parent = node
                .get::<ChildOf>()
                .map_or(prop, |it| copy_of(it.parent()));
            let mut copy = world.entity_mut(copy_of(node.id()));
            copy.insert((place, Visibility::default(), ChildOf(parent)));
            if let Some(weights) = node.get::<MorphWeights>() {
                copy.insert(weights.clone());
            }
            if let Ok((mesh, material)) =
                node.get_components::<(&Mesh3d, &MeshMaterial3d<StandardMaterial>)>()
            {
                copy.insert((mesh.clone(), material.clone()));
            }
            if let Some(MeshMorphWeights::Reference(weights)) = node.get() {
                copy.insert(MeshMorphWeights::Reference(copy_of(*weights)));
            }
            if let Some(skin) = node.get::<SkinnedMesh>() {
                let skin = SkinnedMesh {
                    inverse_bindposes: skin.inverse_bindposes.clone(),
                    joints: skin.joints.iter().map(|&it| copy_of(it)).collect(),
                };
                copy.insert((skin, DynamicSkinnedMeshBounds));
            }
        }
    });
}

/// What the author of a model needs to know, without the name that bevy knows it by.
fn broken(error: &AssetLoadError) -> String {
    let AssetLoadError::AssetLoaderError(error) = error else {
        return "cannot be drawn".to_owned();
    };
    // Bevy appends a backtrace when `RUST_BACKTRACE` is set.
    let reason = error.error().to_string();
    format!(
        "cannot be drawn: {}",
        reason.lines().next().unwrap_or_default()
    )
}

pub(crate) fn failed(reason: impl Display) -> RenderError {
    RenderError::Failed(reason.to_string())
}
