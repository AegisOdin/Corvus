//! Draws worlds in an `App` of its own, so nothing here can reach the simulation.

use std::{
    collections::BTreeMap,
    fmt::Display,
    fs, mem,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use bevy::{
    app::TaskPoolPlugin,
    asset::{
        AssetApp, AssetLoadError, AssetPlugin, AssetServer, LoadState, RenderAssetUsages,
        io::{
            AssetSourceBuilder, AssetSourceId,
            memory::{Dir, MemoryAssetReader, Value},
        },
    },
    camera::{
        CameraPlugin, ClearColorConfig, RenderTarget, ScalingMode, primitives::Aabb,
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
        AlphaMode, AmbientLight, App, Assets, Camera, Camera3d, Capsule3d, ChildOf, Color,
        Component, Cuboid, DirectionalLight, Entity, GlobalTransform, Handle, Image, Mesh, Mesh3d,
        MeshMaterial3d, Mut, OrthographicProjection, PerspectiveProjection, Projection, Resource,
        Sphere, StandardMaterial, Transform, TransformPlugin, Vec3, Visibility, With, World,
    },
    render::{
        RenderApp, RenderPlugin,
        error_handler::{RenderErrorHandler, RenderErrorPolicy},
        render_asset::RenderAssets,
        render_resource::{CachedPipelineState, PipelineCache},
        renderer::{RenderAdapter, RenderAdapterInfo, RenderDevice, RenderInstance, RenderQueue},
        settings::RenderCreation,
        texture::GpuImage,
    },
    tasks::block_on,
    time::TimePlugin,
    window::{ExitCondition, WindowPlugin},
    world_serialization::WorldAsset,
};
use engine_core::{AssetError, RenderError, WorldState};
use engine_protocol::{Capture, EntityId};

use crate::{
    components::{self, Graybox, Look, Shape, ShapeKind, vector},
    models,
};

const BACKGROUND: Color = Color::srgb(0.85, 0.89, 0.93);

/// Shadows end this far from the camera, in meters. Stretched further they would be too coarse to
/// show where a body stands.
const SHADOW_REACH: f32 = 200.0;

/// The first picture has every shader after 4 frames, and a thousand models are ready after 1. Many
/// more mean that it will never be complete.
const MOST_FRAMES: usize = 100;

/// The folder of `Studio::files` with the models that the next picture adds.
const LOADING: &str = "loading";

/// Everything that pictures share. Setting it up is slow, so it is kept from one to the next.
pub(crate) struct Studio {
    app: App,
    camera: Entity,
    sun: Entity,
    cube: Handle<Mesh>,
    ball: Handle<Mesh>,
    /// Where bevy finds the models that it has to load.
    files: Dir,
    /// What the last picture showed, by path.
    models: BTreeMap<String, Model>,
    /// How many models were loaded so far.
    loads: u64,
}

struct Model {
    bytes: Arc<Vec<u8>>,
    gltf: Handle<Gltf>,
}

/// An entity of the world being drawn.
#[derive(Component)]
struct Prop;

/// What wgpu complained about.
#[derive(Resource)]
struct Failure(String);

impl Studio {
    pub fn new() -> Result<Self, RenderError> {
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
            WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..Default::default()
            },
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
        Ok(Self {
            app,
            camera,
            sun,
            cube,
            ball,
            files,
            models: BTreeMap::new(),
            loads: 0,
        })
    }

    /// Returns the red, green and blue of every pixel, row by row from the top.
    pub fn shoot(&mut self, state: &WorldState, shot: &Capture) -> Result<Vec<u8>, RenderError> {
        self.load(state)?;
        self.furnish(state);
        // Places and measures every mesh, which takes the whole hierarchy of a model.
        self.app.update();
        self.aim(shot);
        self.develop()?;
        self.pixels(shot.size)
    }

    /// Loads the models that `state` shows and forgets the others. Those whose files did not change
    /// stay as they are, because decoding can take longer than everything else.
    fn load(&mut self, state: &WorldState) -> Result<(), RenderError> {
        self.files.remove_dir(Path::new(LOADING));
        let mut last = mem::take(&mut self.models);
        let mut models = BTreeMap::new();
        let looks = state.entities.values().filter_map(components::look);
        for (_, look) in looks {
            let Look::Model(path) = look else {
                continue;
            };
            if models.contains_key(path) {
                continue;
            }
            let bytes = models::read(path)?;
            let model = match last.remove(path) {
                Some(model) if *model.bytes == bytes => model,
                _ => self.start_loading(bytes),
            };
            models.insert(path.to_owned(), model);
        }
        for _ in 0..MOST_FRAMES {
            let server = self.app.world().resource::<AssetServer>();
            let mut is_complete = true;
            for (path, model) in &models {
                match server.load_state(&model.gltf) {
                    LoadState::Loaded => {}
                    LoadState::Failed(error) => {
                        return Err(RenderError::Asset(AssetError {
                            path: path.clone(),
                            reason: broken(&error),
                        }));
                    }
                    _ => is_complete = false,
                }
            }
            if is_complete {
                self.models = models;
                return Ok(());
            }
            self.app.update();
        }
        Err(failed("its models are still not ready"))
    }

    fn start_loading(&mut self, bytes: Vec<u8>) -> Model {
        let bytes = Arc::new(bytes);
        // Bevy would show the old content again if a name came back.
        self.loads += 1;
        let name = PathBuf::from(format!("{LOADING}/{}.glb", self.loads));
        self.files.insert_asset(&name, Value::Vec(bytes.clone()));
        let server = self.app.world().resource::<AssetServer>();
        let gltf = server
            .load_builder()
            .with_settings(|settings: &mut GltfLoaderSettings| {
                settings.load_cameras = false;
                settings.load_lights = false;
            })
            .load(name);
        Model { bytes, gltf }
    }

    /// Replaces what the last picture showed with `state`.
    fn furnish(&mut self, state: &WorldState) {
        let world = self.app.world_mut();
        let mut props = world.query_filtered::<Entity, With<Prop>>();
        for prop in props.iter(world).collect::<Vec<_>>() {
            world.despawn(prop);
        }
        for (&id, components) in &state.entities {
            let Some((mut place, look)) = components::look(components) else {
                continue;
            };
            let graybox = match look {
                Look::Graybox(graybox) => graybox,
                Look::Model(path) => {
                    let prop = world.spawn((Prop, place, Visibility::default())).id();
                    if let Some(model) = self.models.get(path) {
                        unpack(world, &model.gltf, prop);
                    }
                    continue;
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
            if kind != ShapeKind::Capsule {
                place.scale *= size;
            }
            let material = StandardMaterial {
                base_color: color(id, &graybox),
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
            let mut prop = world.spawn((Prop, Mesh3d(mesh), MeshMaterial3d(material), place));
            if graybox.sensor {
                prop.insert(NotShadowCaster);
            }
        }
    }

    fn aim(&mut self, shot: &Capture) {
        let (from, at) = (vector(shot.from), vector(shot.at));
        let far = self.depth(from);
        // Straight up and straight down keep x to the right, as if the camera had tilted from a
        // view along -z.
        let up = if from.x == at.x && from.z == at.z {
            Vec3::Z * (at.y - from.y).signum()
        } else {
            Vec3::Y
        };
        let projection = match shot.ortho {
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
        let [width, height] = shot.size;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut picture = Image::new_target_texture(width, height, format, None);
        picture.texture_descriptor.usage |= wgpu::TextureUsages::COPY_SRC;
        picture.asset_usage = RenderAssetUsages::RENDER_WORLD;

        let world = self.app.world_mut();
        let picture = world.resource_mut::<Assets<Image>>().add(picture);
        world.entity_mut(self.camera).insert((
            Transform::from_translation(from).looking_at(at, up),
            projection,
            RenderTarget::Image(picture.into()),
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

    /// The distance from `eye` to the farthest point of what there is to see.
    fn depth(&mut self, eye: Vec3) -> f32 {
        let world = self.app.world_mut();
        let mut meshes = world.query::<(&Aabb, &GlobalTransform)>();
        let far = meshes.iter(world).map(|(aabb, place)| {
            let center = place.affine().transform_point3a(aabb.center);
            eye.distance(center.into()) + place.radius_vec3a(aabb.half_extents)
        });
        far.fold(1.0, f32::max)
    }

    /// Renders until two frames in a row had every shader they need. One is not enough, because bevy
    /// lists what a frame asked for, and wgpu reports what it did wrong, during the next one.
    fn develop(&mut self) -> Result<(), RenderError> {
        let mut was_complete = false;
        for _ in 0..MOST_FRAMES {
            self.app.update();
            if let Some(Failure(reason)) = self.app.world().get_resource() {
                return Err(failed(reason));
            }
            let shaders = self.app.sub_app(RenderApp).world();
            let shaders = shaders.resource::<PipelineCache>();
            let is_complete = shaders.waiting_pipelines().next().is_none();
            if is_complete && was_complete {
                // Before this point an error may only mean that a shader is still loading.
                let mut errors = shaders.pipelines().filter_map(|it| match &it.state {
                    CachedPipelineState::Err(error) => Some(failed(error)),
                    _ => None,
                });
                return errors.next().map_or(Ok(()), Err);
            }
            was_complete = is_complete;
        }
        Err(failed("its shaders are still not ready"))
    }

    fn pixels(&self, [width, height]: [u32; 2]) -> Result<Vec<u8>, RenderError> {
        let target = self.app.world().get::<RenderTarget>(self.camera);
        let world = self.app.sub_app(RenderApp).world();
        let picture = target
            .and_then(RenderTarget::as_image)
            .and_then(|it| world.resource::<RenderAssets<GpuImage>>().get(it))
            .ok_or_else(|| failed("the picture is missing"))?;
        let device = world.resource::<RenderDevice>();
        let line = width as usize * 4;
        let padded_line = RenderDevice::align_copy_bytes_per_row(line);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: padded_line as u64 * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            picture.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(padded_line as u32),
                    ..Default::default()
                },
            },
            picture.texture.size(),
        );
        world.resource::<RenderQueue>().submit([encoder.finish()]);

        let (sender, receiver) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            // Nobody listens any more if `poll` failed.
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(failed)?;
        receiver.recv().map_err(failed)?.map_err(failed)?;
        let bytes = buffer.get_mapped_range(..).map_err(failed)?;
        Ok(bytes
            .chunks_exact(padded_line)
            .flat_map(|padded| padded[..line].as_chunks::<4>().0)
            .flat_map(|pixel| &pixel[..3])
            .copied()
            .collect())
    }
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

fn failed(reason: impl Display) -> RenderError {
    RenderError::Failed(reason.to_string())
}

pub(crate) fn write(shot: &Capture, pixels: &[u8]) -> Result<(), RenderError> {
    let write = || {
        let [width, height] = shot.size;
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, width, height);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(pixels)?;
        writer.finish()?;
        fs::write(&shot.path, file)?;
        Ok(())
    };
    write().map_err(|error: png::EncodingError| RenderError::Unwritable {
        path: shot.path.clone(),
        reason: error.to_string(),
    })
}
