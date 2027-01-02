//! GPU side: pipelines ([`Renderer`]) and per-canvas buffers ([`GpuScene`]).

use bytemuck::{Pod, Zeroable};

use crate::camera::Camera;
use crate::primitive::{Color, Instance};
use crate::scene::{LayerData, LayerDraw, SceneUpload};

/// Background and grid settings for a canvas.
#[derive(Clone, Copy, Debug)]
pub struct Background {
    pub color: Color,
    pub grid_color: Color,
    pub axis_color: Color,
    /// Smallest grid spacing (world units). The displayed grid is a multiple of it so that
    /// grid points stay at least `min_grid_px` apart.
    pub grid: f32,
    pub min_grid_px: f32,
    pub show_grid: bool,
}

impl Default for Background {
    fn default() -> Self {
        Self {
            color: Color::rgb(0x16, 0x18, 0x1d),
            grid_color: Color::rgba(0x5a, 0x60, 0x70, 0xb0),
            axis_color: Color::rgba(0x80, 0x88, 0x98, 0x90),
            grid: 1.0,
            min_grid_px: 14.0,
            show_grid: true,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct ViewUniform {
    center: [f32; 2],
    ndc_scale: [f32; 2],
    px: f32,
    grid: f32,
    grid_major: f32,
    /// Physical pixels per point: the grid's dots and axes keep their size in points.
    ppp: f32,
    bg: [f32; 4],
    grid_color: [f32; 4],
    axis_color: [f32; 4],
    /// The viewport in framebuffer pixels (origin, size): where the rasterizer puts it.
    origin: [f32; 2],
    size: [f32; 2],
}

impl ViewUniform {
    /// `viewport` is in logical points (the camera zoom is points per world unit);
    /// `pixels_per_point` converts to physical pixels for anti-aliasing.
    pub fn new(camera: &Camera, viewport: [f32; 2], pixels_per_point: f32, bg: &Background) -> Self {
        let zoom = camera.zoom as f32;
        let grid = if bg.show_grid { adaptive_grid(bg.grid, zoom, bg.min_grid_px) } else { 0.0 };
        Self {
            center: [camera.center[0] as f32, camera.center[1] as f32],
            ndc_scale: [2.0 * zoom / viewport[0].max(1.0), 2.0 * zoom / viewport[1].max(1.0)],
            px: 1.0 / (zoom * pixels_per_point),
            grid,
            grid_major: 10.0,
            ppp: pixels_per_point,
            bg: bg.color.to_f32(),
            grid_color: bg.grid_color.to_f32(),
            axis_color: bg.axis_color.to_f32(),
            origin: [0.0; 2],
            size: [viewport[0] * pixels_per_point, viewport[1] * pixels_per_point],
        }
    }

    /// The viewport as the render pass has it, in framebuffer pixels (default: at the
    /// origin, `viewport × pixels_per_point`). Fills cut their inner edges in these pixels.
    pub fn set_viewport_px(&mut self, origin: [f32; 2], size: [f32; 2]) {
        self.origin = origin;
        self.size = size;
    }

    /// Displayed minor grid spacing in world units (0 if hidden).
    pub fn grid(&self) -> f32 {
        self.grid
    }
}

/// Multiply `base` by 2, 5, 10, 20, … until grid points are at least `min_px` apart.
pub fn adaptive_grid(base: f32, zoom: f32, min_px: f32) -> f32 {
    let mut g = base;
    let steps = [2.0, 2.5, 2.0];
    let mut i = 0;
    while g * zoom < min_px && g < 1e7 {
        g *= steps[i % 3];
        i += 1;
    }
    g
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct LayerUniform {
    opacity: f32,
    _pad: [f32; 3],
}

/// Shared pipelines. One per wgpu device and target format.
pub struct Renderer {
    shader: wgpu::ShaderModule,
    prim_layout: wgpu::PipelineLayout,
    prim_pipeline: wgpu::RenderPipeline,
    grid_pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    layer_bind_group_layout: wgpu::BindGroupLayout,
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("canvas shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas view"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layer_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("canvas layer"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: wgpu::BufferSize::new(size_of::<LayerUniform>() as u64),
                },
                count: None,
            }],
        });
        let grid_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("canvas grid"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let prim_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("canvas"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(&layer_bind_group_layout)],
            immediate_size: 0,
        });

        let target = wgpu::ColorTargetState {
            format,
            blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            write_mask: wgpu::ColorWrites::ALL,
        };
        let prim_pipeline = prim_pipeline(device, &shader, &prim_layout, target);

        let grid_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("canvas grid"),
            layout: Some(&grid_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_grid"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_grid"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        });

        Self { shader, prim_layout, prim_pipeline, grid_pipeline, bind_group_layout, layer_bind_group_layout }
    }

    /// A pipeline that draws a scene's primitives into another kind of `target`
    /// ([`GpuScene::draw_layer`]).
    pub(crate) fn primitives(&self, device: &wgpu::Device, target: wgpu::ColorTargetState) -> wgpu::RenderPipeline {
        prim_pipeline(device, &self.shader, &self.prim_layout, target)
    }
}

fn prim_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    target: wgpu::ColorTargetState,
) -> wgpu::RenderPipeline {
    let instance_attrs = wgpu::vertex_attr_array![
        0 => Float32x2,
        1 => Float32x2,
        2 => Float32,
        3 => Float32,
        4 => Uint32,
        5 => Unorm8x4,
    ];

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("canvas primitives"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_prim"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<Instance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &instance_attrs,
            })],
        },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_prim"),
            compilation_options: Default::default(),
            targets: &[Some(target)],
        }),
        multiview_mask: None,
        cache: None,
    })
}

struct GpuLayer {
    buffer: Option<wgpu::Buffer>,
    capacity: usize,
    len: usize,
}

/// GPU copy of one [`crate::Scene`] plus its view uniform.
pub struct GpuScene {
    layers: Vec<GpuLayer>,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    layer_stride: u32,
    layer_uniform: wgpu::Buffer,
    layer_bind_group: wgpu::BindGroup,
    layer_uniform_capacity: usize,
    /// Opacities currently uploaded to `layer_uniform` (avoids redundant per-frame uploads).
    layer_opacities: Vec<f32>,
}

fn create_layer_uniform(
    device: &wgpu::Device,
    renderer: &Renderer,
    stride: u32,
    capacity: usize,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("canvas layer uniforms"),
        size: (capacity.max(1) as u64) * stride as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("canvas layer uniforms"),
        layout: &renderer.layer_bind_group_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &buffer,
                offset: 0,
                size: wgpu::BufferSize::new(size_of::<LayerUniform>() as u64),
            }),
        }],
    });
    (buffer, bind_group)
}

impl GpuScene {
    pub fn new(device: &wgpu::Device, renderer: &Renderer) -> Self {
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("canvas view uniform"),
            size: size_of::<ViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("canvas view"),
            layout: &renderer.bind_group_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        let layer_stride = device.limits().min_uniform_buffer_offset_alignment.max(size_of::<LayerUniform>() as u32);
        let layer_uniform_capacity = 32;
        let (layer_uniform, layer_bind_group) =
            create_layer_uniform(device, renderer, layer_stride, layer_uniform_capacity);
        Self {
            layers: Vec::new(),
            uniform,
            bind_group,
            layer_stride,
            layer_uniform,
            layer_bind_group,
            layer_uniform_capacity,
            layer_opacities: Vec::new(),
        }
    }

    pub fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, upload: &SceneUpload) {
        // A replaced scene may have fewer layers.
        self.layers.truncate(upload.layers.len());
        if self.layers.len() < upload.layers.len() {
            self.layers.resize_with(upload.layers.len(), || GpuLayer { buffer: None, capacity: 0, len: 0 });
        }
        for (layer, up) in self.layers.iter_mut().zip(&upload.layers) {
            match &up.data {
                LayerData::Unchanged => {}
                LayerData::Full { capacity, instances } => {
                    if layer.capacity < *capacity || layer.buffer.is_none() {
                        layer.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("canvas layer"),
                            size: (*capacity * size_of::<Instance>()) as u64,
                            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        }));
                        layer.capacity = *capacity;
                    }
                    if !instances.is_empty() {
                        queue.write_buffer(layer.buffer.as_ref().unwrap(), 0, bytemuck::cast_slice(instances));
                    }
                }
                LayerData::Partial(ranges) => {
                    if let Some(buffer) = &layer.buffer {
                        for (offset, instances) in ranges.iter().filter(|(_, i)| !i.is_empty()) {
                            let byte_offset = (*offset * size_of::<Instance>()) as u64;
                            queue.write_buffer(buffer, byte_offset, bytemuck::cast_slice(instances));
                        }
                    }
                }
            }
            layer.len = up.len;
        }
    }

    pub fn set_view(&self, queue: &wgpu::Queue, view: &ViewUniform) {
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(view));
    }

    /// Upload the per-layer opacities for the next [`Self::draw`] call.
    pub fn set_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &Renderer,
        layers: &[LayerDraw],
    ) {
        if layers.is_empty() {
            return;
        }
        if self.layer_opacities.len() == layers.len()
            && self.layer_opacities.iter().zip(layers).all(|(&a, d)| a.to_bits() == d.opacity.to_bits())
        {
            return;
        }
        if layers.len() > self.layer_uniform_capacity {
            let capacity = layers.len().next_power_of_two();
            let (buf, bg) = create_layer_uniform(device, renderer, self.layer_stride, capacity);
            self.layer_uniform = buf;
            self.layer_bind_group = bg;
            self.layer_uniform_capacity = capacity;
        }
        self.layer_opacities.clear();
        self.layer_opacities.extend(layers.iter().map(|d| d.opacity));
        let stride = self.layer_stride as usize;
        let mut data = vec![0u8; layers.len() * stride];
        for (slot, d) in layers.iter().enumerate() {
            let u = LayerUniform { opacity: d.opacity, _pad: [0.0; 3] };
            let bytes = bytemuck::bytes_of(&u);
            data[slot * stride..slot * stride + bytes.len()].copy_from_slice(bytes);
        }
        queue.write_buffer(&self.layer_uniform, 0, &data);
    }

    /// Draw background, grid and all listed layers into `pass` (in order, with their
    /// opacities uploaded by [`Self::set_layers`]).
    pub fn draw(&self, renderer: &Renderer, pass: &mut wgpu::RenderPass<'_>, layers: &[LayerDraw]) {
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_pipeline(&renderer.grid_pipeline);
        pass.draw(0..3, 0..1);

        pass.set_pipeline(&renderer.prim_pipeline);
        for (slot, d) in layers.iter().enumerate() {
            let Some(layer) = self.layers.get(d.layer as usize) else { continue };
            if layer.len == 0 || d.opacity <= 0.0 || slot >= self.layer_uniform_capacity {
                continue;
            }
            if let Some(buffer) = &layer.buffer {
                pass.set_bind_group(1, &self.layer_bind_group, &[slot as u32 * self.layer_stride]);
                let bytes = (layer.len * size_of::<Instance>()) as u64;
                pass.set_vertex_buffer(0, buffer.slice(0..bytes));
                pass.draw(0..4, 0..layer.len as u32);
            }
        }
    }

    /// Draw one layer with `pipeline` (of [`Renderer::primitives`]), without background.
    /// [`Self::set_layers`] listed all layers in their order.
    pub(crate) fn draw_layer(&self, pass: &mut wgpu::RenderPass<'_>, pipeline: &wgpu::RenderPipeline, layer: u16) {
        let Some(GpuLayer { buffer: Some(buffer), len: len @ 1.., .. }) = self.layers.get(layer as usize) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, &self.layer_bind_group, &[layer as u32 * self.layer_stride]);
        pass.set_vertex_buffer(0, buffer.slice(0..(len * size_of::<Instance>()) as u64));
        pass.draw(0..4, 0..*len as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_grid_keeps_spacing() {
        assert_eq!(adaptive_grid(1.0, 20.0, 14.0), 1.0);
        let g = adaptive_grid(1.0, 1.0, 14.0);
        assert!((14.0..=50.0).contains(&g), "{g}");
    }
}
