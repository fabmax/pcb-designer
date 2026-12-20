//! Headless rendering of a scene to an RGBA image / PNG file.
//! Used by tests, development snapshots and (later) the MCP screenshot tool.

use std::path::Path;

use crate::board3d::{BoardLook, BoardRenderer, BoardScene, GpuBoard};
use crate::camera::Camera;
use crate::gpu::{Background, GpuScene, Renderer, ViewUniform};
use crate::orbit::OrbitCamera;
use crate::scene::Scene;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub struct Offscreen {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    /// Made for the first board drawn.
    boards: std::cell::OnceCell<BoardRenderer>,
}

#[derive(Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Offscreen {
    pub fn new() -> Result<Self, String> {
        pollster::block_on(async {
            // Without debug labels: the Vulkan loader's vkSetDebugUtilsObjectNameEXT crashes
            // (SIGSEGV) when threads create devices at once, as parallel tests do on Linux.
            let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
            desc.flags.remove(wgpu::InstanceFlags::DEBUG);
            let instance = wgpu::Instance::new(desc);
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                })
                .await
                .map_err(|e| format!("no GPU adapter: {e}"))?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor::default())
                .await
                .map_err(|e| format!("no GPU device: {e}"))?;
            let renderer = Renderer::new(&device, FORMAT);
            Ok(Self { device, queue, renderer, boards: Default::default() })
        })
    }

    pub fn render(&self, scene: &Scene, camera: &Camera, bg: &Background, width: u32, height: u32) -> Image {
        let device = &self.device;
        let mut gpu = GpuScene::new(device, &self.renderer);
        gpu.upload(device, &self.queue, &scene.snapshot());
        gpu.set_view(&self.queue, &ViewUniform::new(camera, [width as f32, height as f32], 1.0, bg));
        let layers = scene.draw_layers(camera.zoom);
        gpu.set_layers(device, &self.queue, &self.renderer, &layers);

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("offscreen target"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());

        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("offscreen"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            gpu.draw(&self.renderer, &mut pass, &layers);
        }
        self.read(encoder, &texture)
    }

    /// A picture of a board as a solid object.
    pub fn render_board(
        &self,
        scene: &BoardScene,
        look: &BoardLook,
        camera: &OrbitCamera,
        width: u32,
        height: u32,
    ) -> Image {
        let renderer = self.boards.get_or_init(|| BoardRenderer::new(&self.device, FORMAT));
        let mut board = GpuBoard::default();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        board.draw(&self.device, &self.queue, &mut encoder, renderer, scene, look, camera, [width, height]);
        self.read(encoder, board.picture().expect("drawn"))
    }

    /// Run `encoder`'s commands and read `texture` back.
    fn read(&self, mut encoder: wgpu::CommandEncoder, texture: &wgpu::Texture) -> Image {
        let device = &self.device;
        let (width, height) = (texture.width(), texture.height());
        let padded_row = (width * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("offscreen readback"),
            size: (padded_row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);

        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback buffer"));
        device.poll(wgpu::PollType::wait_indefinitely()).expect("device poll");
        let data = slice.get_mapped_range().expect("mapped readback range");
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for row in 0..height {
            let start = (row * padded_row) as usize;
            rgba.extend_from_slice(&data[start..start + (width * 4) as usize]);
        }
        drop(data);
        readback.unmap();
        Image { width, height, rgba }
    }
}

impl Image {
    /// PNG file contents.
    pub fn encode_png(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().expect("png header to memory");
        writer.write_image_data(&self.rgba).expect("png data to memory");
        drop(writer);
        out
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let file = std::io::BufWriter::new(std::fs::File::create(path)?);
        let mut enc = png::Encoder::new(file, self.width, self.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().map_err(std::io::Error::other)?;
        writer.write_image_data(&self.rgba).map_err(std::io::Error::other)?;
        Ok(())
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * self.width + x) * 4) as usize;
        [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2], self.rgba[i + 3]]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Renderers made in parallel threads (each its own instance and device), as parallel
    /// tests and MCP screenshots do.
    #[test]
    fn renderers_are_made_in_parallel() {
        let threads: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    let Ok(off) = Offscreen::new() else { return };
                    let img = off.render(&Scene::new(), &Camera::default(), &Background::default(), 16, 16);
                    assert_eq!(img.rgba.len(), 16 * 16 * 4);
                })
            })
            .collect();
        for t in threads {
            t.join().expect("no panic");
        }
    }

    /// A translucent fill tessellated into slivers is one even colour inside: no pixel
    /// left out between two triangles (a pinhole) and none drawn by both (darker).
    #[test]
    fn fills_have_no_seams() {
        let Ok(off) = Offscreen::new() else { return };
        let center = [100.0f32, 100.0];
        let ring = |r: f32, n: usize| -> Vec<[f32; 2]> {
            (0..n)
                .map(|i| {
                    let a = i as f32 / n as f32 * std::f32::consts::TAU;
                    [center[0] + r * a.cos(), center[1] + r * a.sin()]
                })
                .collect()
        };
        let color = crate::primitive::Color::rgba(200, 60, 40, 128);
        let mut scene = Scene::new();
        let layer = scene.add_layer("fill");
        let tris = crate::tess::fill_region(&[ring(40.0, 400), ring(9.0, 37)], color);
        scene.set_item(1, tris.into_iter().map(|t| (layer, t)));
        let size = 256;
        let camera = Camera { center: [100.0, 100.0], zoom: 2.9 };
        let bg = Background { show_grid: false, ..Background::default() };
        let img = off.render(&scene, &camera, &bg, size, size);
        let mut inside = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let w = camera.screen_to_world([x as f64 + 0.5, y as f64 + 0.5], [size as f64; 2]);
                let r = (w[0] - 100.0).hypot(w[1] - 100.0);
                // Well inside the ring, away from both outlines' anti-aliasing.
                if r > 9.0 + 1.0 && r < 40.0 * 0.999 - 1.0 {
                    let i = ((y * size + x) * 4) as usize;
                    inside.push((x, y, &img.rgba[i..i + 3]));
                }
            }
        }
        // A pinhole shows the background, a doubled pixel is tens of levels off; a
        // coverage of 0.999 instead of 1 may round one level differently.
        let fill = inside[inside.len() / 2].2;
        let odd: Vec<_> =
            inside.iter().filter(|(_, _, c)| c.iter().zip(fill).any(|(a, b)| a.abs_diff(*b) > 1)).collect();
        assert!(odd.is_empty(), "fill {fill:?}, but {odd:?}");
    }
}
