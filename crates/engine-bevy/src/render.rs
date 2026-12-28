//! Takes pictures of worlds.

use std::{fs, sync::mpsc};

use bevy::{
    asset::RenderAssetUsages,
    camera::RenderTarget,
    prelude::{App, Assets, Image},
    render::{
        RenderApp,
        render_asset::RenderAssets,
        render_resource::{CachedPipelineState, PipelineCache},
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
    },
    window::{ExitCondition, WindowPlugin},
};
use engine_core::{RenderError, WorldState};
use engine_protocol::Capture;

use crate::{
    components::vector,
    stage::{Failure, Stage, failed},
};

/// The first picture has every shader after 4 frames, and a thousand models are ready after 1. Many
/// more mean that it will never be complete.
const MOST_FRAMES: usize = 100;

/// Everything that pictures share. Setting it up is slow, so it is kept from one to the next.
pub(crate) struct Studio {
    app: App,
    stage: Stage,
}

impl Studio {
    pub fn new() -> Result<Self, RenderError> {
        let (app, stage) = Stage::new(WindowPlugin {
            primary_window: None,
            exit_condition: ExitCondition::DontExit,
            ..Default::default()
        })?;
        Ok(Self { app, stage })
    }

    /// Returns the red, green and blue of every pixel, row by row from the top.
    pub fn shoot(&mut self, state: &WorldState, shot: &Capture) -> Result<Vec<u8>, RenderError> {
        self.load(state)?;
        self.stage.furnish(self.app.world_mut(), state);
        // Places and measures every mesh, which takes the whole hierarchy of a model.
        self.app.update();
        self.aim(shot);
        self.develop()?;
        self.pixels(shot.size)
    }

    fn load(&mut self, state: &WorldState) -> Result<(), RenderError> {
        self.stage.refresh(state);
        self.stage.load(self.app.world(), state)?;
        for _ in 0..MOST_FRAMES {
            if self.stage.is_loaded(self.app.world())? {
                return Ok(());
            }
            self.app.update();
        }
        Err(failed("its models are still not ready"))
    }

    fn aim(&mut self, shot: &Capture) {
        let [width, height] = shot.size;
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let mut picture = Image::new_target_texture(width, height, format, None);
        picture.texture_descriptor.usage |= wgpu::TextureUsages::COPY_SRC;
        picture.asset_usage = RenderAssetUsages::RENDER_WORLD;

        let world = self.app.world_mut();
        let picture = world.resource_mut::<Assets<Image>>().add(picture);
        world
            .entity_mut(self.stage.camera)
            .insert(RenderTarget::Image(picture.into()));
        let (from, at) = (vector(shot.from), vector(shot.at));
        self.stage.aim(world, from, at, shot.ortho);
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
        let target = self.app.world().get::<RenderTarget>(self.stage.camera);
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
