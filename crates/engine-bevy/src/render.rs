//! Draws worlds in an `App` of its own, so nothing here can reach the simulation.

use std::{fmt::Display, fs, sync::mpsc};

use bevy::{
    app::TaskPoolPlugin,
    asset::{AssetPlugin, RenderAssetUsages},
    camera::{CameraPlugin, ClearColorConfig, RenderTarget, ScalingMode},
    core_pipeline::{CorePipelinePlugin, tonemapping::Tonemapping},
    diagnostic::FrameCountPlugin,
    image::ImagePlugin,
    light::{
        CascadeShadowConfig, CascadeShadowConfigBuilder, LightPlugin, NotShadowCaster,
        cluster::GlobalClusterSettings,
    },
    mesh::MeshPlugin,
    pbr::PbrPlugin,
    prelude::{
        AlphaMode, AmbientLight, App, Assets, Camera, Camera3d, Capsule3d, Color, Component,
        Cuboid, DirectionalLight, Entity, Handle, Image, Mesh, Mesh3d, MeshMaterial3d,
        OrthographicProjection, PerspectiveProjection, Projection, Resource, Sphere,
        StandardMaterial, Transform, TransformPlugin, Vec3, With,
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
};
use engine_core::{RenderError, WorldState};
use engine_protocol::{Capture, EntityId};

use crate::components::{self, Look, Shape, ShapeKind, vector};

const BACKGROUND: Color = Color::srgb(0.85, 0.89, 0.93);

/// Shadows end this far from the camera, in meters. Stretched further they would be too coarse to
/// show where a body stands.
const SHADOW_REACH: f32 = 200.0;

/// The first picture has every shader after 4 frames. Many more mean that it will never be complete.
const MOST_FRAMES: usize = 100;

/// Everything that pictures share. Setting it up is slow, so it is kept from one to the next.
pub(crate) struct Studio {
    app: App,
    camera: Entity,
    sun: Entity,
    cube: Handle<Mesh>,
    ball: Handle<Mesh>,
}

/// An entity of the world being drawn.
#[derive(Component)]
struct Prop;

/// What wgpu complained about.
#[derive(Resource)]
struct Failure(String);

impl Studio {
    pub fn new() -> Result<Self, RenderError> {
        let mut app = App::new();
        app.add_plugins((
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
            PbrPlugin::default(),
        ))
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
        })
    }

    /// Returns the red, green and blue of every pixel, row by row from the top.
    pub fn shoot(&mut self, state: &WorldState, shot: &Capture) -> Result<Vec<u8>, RenderError> {
        let far = self.furnish(state, vector(shot.from));
        self.aim(shot, far);
        self.develop()?;
        self.pixels(shot.size)
    }

    /// Replaces what the last picture showed with `state`. Returns the distance from the camera to
    /// the farthest point of it.
    fn furnish(&mut self, state: &WorldState, from: Vec3) -> f32 {
        let world = self.app.world_mut();
        let mut props = world.query_filtered::<Entity, With<Prop>>();
        for prop in props.iter(world).collect::<Vec<_>>() {
            world.despawn(prop);
        }
        let mut far: f32 = 1.0;
        for (&id, components) in &state.entities {
            let Some(look) = components::look(components) else {
                continue;
            };
            let Shape { kind, size } = look.shape;
            let mut place = look.place;
            let radius = (size * place.scale).length() / 2.0;
            far = far.max(from.distance(place.translation) + radius);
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
                base_color: color(id, &look),
                alpha_mode: if look.sensor {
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
            if look.sensor {
                prop.insert(NotShadowCaster);
            }
        }
        far
    }

    fn aim(&mut self, shot: &Capture, far: f32) {
        let (from, at) = (vector(shot.from), vector(shot.at));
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
fn color(id: EntityId, look: &Look) -> Color {
    // The golden angle keeps the hues of neighbouring ids far apart.
    let hue = (id.0 as f64 * 137.507_764) % 360.0;
    let (lightness, chroma) = if look.moves || look.sensor {
        (0.65, 0.17)
    } else {
        (0.75, 0.05)
    };
    let alpha = if look.sensor { 0.45 } else { 1.0 };
    Color::oklcha(lightness, chroma, hue as f32, alpha)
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
