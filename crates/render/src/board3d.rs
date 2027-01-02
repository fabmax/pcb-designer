//! Draws a manufactured board as a solid, lit object ([`BoardScene`]), seen by an
//! [`OrbitCamera`].
//!
//! The layers on its surfaces stay vector shapes: the part of the visible side that is on
//! the screen is drawn by the canvas shader into a map at the screen's resolution (again
//! when the camera leaves it), so edges are sharp at every zoom level. The surface shader
//! makes the materials and their relief from that map; the board's edge and the holes'
//! barrels are triangles.

use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use bytemuck::{Pod, Zeroable};

use crate::camera::Camera;
use crate::gpu::{Background, GpuScene, Renderer, ViewUniform};
use crate::orbit::{OrbitCamera, dot};
use crate::scene::{LayerDraw, Scene};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SAMPLES: u32 = 4;
/// Largest side of the map (64 MB, and a third more for its mip levels).
const MAX_MAP: f64 = 4096.0;
/// Map texels per screen pixel.
const MAP_DENSITY: f64 = 1.5;
/// Mip levels of the map: grazing views and wide slopes use them.
const MAP_LEVELS: u32 = 5;

/// What a wall vertex belongs to (`BoardVertex::material`).
pub const MATERIAL_EDGE: f32 = 0.0;
pub const MATERIAL_PLATED: f32 = 1.0;
pub const MATERIAL_DRILLED: f32 = 2.0;
/// Solder mask closing a hole at its far end.
pub const MATERIAL_CAP: f32 = 3.0;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct BoardVertex {
    /// Relative to [`BoardScene::origin`], Z from the middle of the board.
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub material: f32,
    /// Of the hole it lines (0: not in a hole).
    pub radius: f32,
}

/// What a map layer holds: an instance's colour says which channel it goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapChannel {
    Copper,
    /// No solder mask.
    Opening,
    Silk,
    /// Holes closed by the mask.
    Tented,
}

impl MapChannel {
    pub const ALL: [MapChannel; 4] = [MapChannel::Copper, MapChannel::Opening, MapChannel::Silk, MapChannel::Tented];

    /// What instances of this channel are coloured.
    pub fn color(self) -> crate::Color {
        match self {
            MapChannel::Copper => crate::Color::rgb(255, 0, 0),
            MapChannel::Opening => crate::Color::rgb(0, 255, 0),
            MapChannel::Silk => crate::Color::rgb(0, 0, 255),
            MapChannel::Tented => crate::Color::rgb(0, 0, 0),
        }
    }

    /// Its layer in [`BoardScene::maps`].
    pub fn layer(self, top: bool) -> crate::LayerId {
        self as u16 + if top { 0 } else { 4 }
    }
}

/// How much light the board takes from what it lies on (0 to 255 per cell).
#[derive(Clone, Debug, Default)]
pub struct ShadowMap {
    pub size: [u32; 2],
    pub data: Vec<u8>,
    /// Relative to the origin: min x, min y, width, height.
    pub rect: [f32; 4],
}

/// The geometry of a board.
pub struct BoardScene {
    id: u64,
    /// The layers of both sides ([`MapChannel::layer`]), in board coordinates.
    pub maps: Scene,
    /// The middle of the board, which the vertices are relative to.
    pub origin: [f64; 2],
    /// Half its width, height and thickness.
    pub half: [f64; 3],
    pub vertices: Vec<BoardVertex>,
    /// The vertices of the two surfaces and of everything between.
    pub top: Range<u32>,
    pub bottom: Range<u32>,
    pub walls: Range<u32>,
    pub shadow: ShadowMap,
}

impl BoardScene {
    /// An empty board: no vertices, and the map layers without shapes.
    pub fn new(origin: [f64; 2], half: [f64; 3]) -> BoardScene {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut maps = Scene::new();
        for side in ["top", "bottom"] {
            for channel in MapChannel::ALL {
                maps.add_layer(format!("{side} {channel:?}"));
            }
        }
        BoardScene {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            maps,
            origin,
            half,
            vertices: Vec::new(),
            top: 0..0,
            bottom: 0..0,
            walls: 0..0,
            shadow: ShadowMap::default(),
        }
    }

    /// Show all of it.
    pub fn fit(&self, camera: &mut OrbitCamera, viewport: [f64; 2]) {
        camera.fit(self.origin, self.half, viewport);
    }

    /// The height of the surface `camera` sees.
    pub fn surface(&self, camera: &OrbitCamera) -> f64 {
        if camera.sees_top() { self.half[2] } else { -self.half[2] }
    }
}

/// The materials and the backdrop; colours are linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardLook {
    /// Solder mask over bare laminate and over copper.
    pub mask_laminate: [f32; 3],
    pub mask_copper: [f32; 3],
    pub silk: [f32; 3],
    /// Reflectance of the exposed copper's finish, its roughness, and how lumpy it is.
    pub finish: [f32; 3],
    pub roughness: f32,
    pub lumpy: f32,
    /// In the middle and at the edges.
    pub backdrop: [[f32; 3]; 2],
    pub shadow: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct BoardUniform {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    cam_right: [f32; 4],
    cam_up: [f32; 4],
    cam_back: [f32; 4],
    region: [f32; 4],
    params: [f32; 4],
    shadow_rect: [f32; 4],
    mask_laminate: [f32; 4],
    mask_copper: [f32; 4],
    silk: [f32; 4],
    finish: [f32; 4],
    backdrop_center: [f32; 4],
    backdrop_edge: [f32; 4],
    viewport: [f32; 4],
}

/// The part of a surface the map shows (board coordinates) and its texels per mm.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Region {
    min: [f64; 2],
    max: [f64; 2],
    density: f64,
}

/// The part of the surface seen that is on the screen, and the pixels per mm where it is
/// closest. `None`: nothing of it.
fn visible_region(scene: &BoardScene, camera: &OrbitCamera, viewport: [f64; 2]) -> Option<Region> {
    let z = scene.surface(camera);
    let ([cx, cy], [hx, hy, _]) = (scene.origin, scene.half);
    let mut poly: Vec<[f64; 2]> = vec![[cx - hx, cy - hy], [cx + hx, cy - hy], [cx + hx, cy + hy], [cx - hx, cy + hy]];
    let eye = camera.eye();
    let [right, up, back] = camera.axes();
    let ty = (OrbitCamera::FOV * 0.5).tan();
    let tx = ty * viewport[0] / viewport[1];
    let near = camera.distance * 0.02;
    // Distances to the planes of the view: the sides, then the near one.
    let plane = |i: usize, p: [f64; 2]| {
        let q = [p[0] - eye[0], p[1] - eye[1], z - eye[2]];
        let (x, y, depth) = (dot(q, right), dot(q, up), -dot(q, back));
        match i {
            0 => depth * tx - x,
            1 => depth * tx + x,
            2 => depth * ty - y,
            3 => depth * ty + y,
            _ => depth - near,
        }
    };
    for i in 0..5 {
        let mut out = Vec::with_capacity(poly.len() + 1);
        for (k, &a) in poly.iter().enumerate() {
            let b = poly[(k + 1) % poly.len()];
            let (da, db) = (plane(i, a), plane(i, b));
            if da >= 0.0 {
                out.push(a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                let t = da / (da - db);
                out.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
            }
        }
        poly = out;
    }
    let first = *poly.first()?;
    let mut r = Region { min: first, max: first, density: 0.0 };
    for &p in &poly {
        for (k, v) in p.into_iter().enumerate() {
            r.min[k] = r.min[k].min(v);
            r.max[k] = r.max[k].max(v);
        }
        r.density = r.density.max(OrbitCamera::scale_at(plane(4, p) + near, viewport));
    }
    Some(r)
}

/// The map for `seen`: with a margin for moving on, at the density it needs or the most
/// that fits.
fn map_region(scene: &BoardScene, seen: Region) -> (Region, [u32; 2]) {
    let mut r = seen;
    for k in 0..2 {
        // The surface's edge has a little around it: slopes are sampled past it.
        let (lo, hi) = (scene.origin[k] - scene.half[k] - 0.5, scene.origin[k] + scene.half[k] + 0.5);
        let margin = (seen.max[k] - seen.min[k]) * 0.12 + 0.05;
        r.min[k] = (seen.min[k] - margin).max(lo);
        r.max[k] = (seen.max[k] + margin).min(hi);
    }
    let size = [r.max[0] - r.min[0], r.max[1] - r.min[1]];
    r.density = (seen.density * MAP_DENSITY).min(MAX_MAP / size[0].max(size[1]).max(1e-6));
    let px = size.map(|s| ((s * r.density).ceil() as u32).clamp(16, MAX_MAP as u32));
    for k in 0..2 {
        r.max[k] = r.min[k] + px[k] as f64 / r.density;
    }
    (r, px)
}

impl Region {
    /// Does a map of this still do for `seen`?
    fn serves(&self, seen: &Region, wanted: &Region) -> bool {
        (0..2).all(|k| self.min[k] <= seen.min[k] + 1e-6 && self.max[k] >= seen.max[k] - 1e-6)
            && self.density >= wanted.density * 0.8
            && self.density <= wanted.density * 2.0
    }
}

/// Shared pipelines, one per device and window format.
pub struct BoardRenderer {
    canvas: Renderer,
    /// Copper, openings and silkscreen go to a colour each, tented holes to alpha.
    map_color: wgpu::RenderPipeline,
    map_alpha: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    backdrop: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    surface: wgpu::RenderPipeline,
    walls: wgpu::RenderPipeline,
    halve_layout: wgpu::BindGroupLayout,
    halve: wgpu::RenderPipeline,
    copy_layout: wgpu::BindGroupLayout,
    copy: wgpu::RenderPipeline,
    map_sampler: wgpu::Sampler,
    linear: wgpu::Sampler,
}

impl BoardRenderer {
    /// `target`: the format of what [`GpuBoard::paint`] draws into.
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat) -> BoardRenderer {
        let canvas = Renderer::new(device, FORMAT);
        let max = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let map = |write_mask| {
            canvas.primitives(
                device,
                wgpu::ColorTargetState {
                    format: FORMAT,
                    blend: Some(wgpu::BlendState { color: max, alpha: max }),
                    write_mask,
                },
            )
        };
        let map_color = map(wgpu::ColorWrites::COLOR);
        let map_alpha = map(wgpu::ColorWrites::ALPHA);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("board shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("board3d.wgsl").into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let uniform = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let group = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let layout = group("board", &[uniform, texture(1), sampler(2), texture(3), sampler(4)]);
        let halve_layout = group("board map level", &[texture(0)]);
        let copy_layout = group("board picture", &[texture(0), sampler(1)]);

        let attributes = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32, 3 => Float32];
        let solid = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<BoardVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &attributes,
        })];
        // In the scene (with depth and samples; whether it writes depth) or a plain copy.
        let pipeline = |layout: &wgpu::BindGroupLayout,
                        vertex: &str,
                        fragment: &str,
                        buffers: &[Option<wgpu::VertexBufferLayout>],
                        strip: bool,
                        scene: Option<bool>,
                        format| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("board"),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fragment),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology: if strip {
                        wgpu::PrimitiveTopology::TriangleStrip
                    } else {
                        wgpu::PrimitiveTopology::TriangleList
                    },
                    ..Default::default()
                },
                depth_stencil: scene.map(|write| wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: if scene.is_some() { SAMPLES } else { 1 },
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let linear = wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        };
        BoardRenderer {
            backdrop: pipeline(&layout, "vs_full", "fs_backdrop", &[], false, Some(false), FORMAT),
            shadow: pipeline(&layout, "vs_shadow", "fs_shadow", &[], true, Some(false), FORMAT),
            surface: pipeline(&layout, "vs_solid", "fs_surface", &solid, false, Some(true), FORMAT),
            walls: pipeline(&layout, "vs_solid", "fs_wall", &solid, false, Some(true), FORMAT),
            halve: pipeline(&halve_layout, "vs_full", "fs_halve", &[], false, None, FORMAT),
            copy: pipeline(&copy_layout, "vs_full", "fs_copy", &[], false, None, target),
            map_sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp: 8,
                ..linear.clone()
            }),
            linear: device.create_sampler(&linear),
            canvas,
            map_color,
            map_alpha,
            layout,
            halve_layout,
            copy_layout,
        }
    }
}

/// The map texture: a view per level, and how each is halved into the next.
struct Map {
    size: [u32; 2],
    levels: Vec<wgpu::TextureView>,
    halve: Vec<wgpu::BindGroup>,
    bind_group: wgpu::BindGroup,
    region: Region,
    top: bool,
}

/// The picture: what is drawn into, and the finished one.
struct Target {
    size: [u32; 2],
    samples: wgpu::TextureView,
    depth: wgpu::TextureView,
    texture: wgpu::Texture,
    picture: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// GPU copy of a [`BoardScene`] and the last picture of it.
#[derive(Default)]
pub struct GpuBoard {
    /// The scene everything below is of.
    scene: Option<u64>,
    maps: Option<GpuScene>,
    vertices: Option<wgpu::Buffer>,
    shadow: Option<wgpu::TextureView>,
    uniform: Option<wgpu::Buffer>,
    map: Option<Map>,
    target: Option<Target>,
    drawn: Option<BoardUniform>,
}

impl GpuBoard {
    /// Record the drawing of the picture, `size` pixels large, unless the last one is
    /// still right.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &BoardRenderer,
        scene: &BoardScene,
        look: &BoardLook,
        camera: &OrbitCamera,
        size: [u32; 2],
    ) {
        let size = size.map(|s| s.max(1));
        if self.scene != Some(scene.id) {
            self.upload(device, queue, renderer, scene);
        }
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            self.target = Some(Target::new(device, renderer, size));
            self.drawn = None;
        }
        let viewport = size.map(|s| s as f64);
        self.update_map(device, queue, encoder, renderer, scene, camera, viewport);
        let map = self.map.as_ref().expect("made above");

        let local = |p: [f64; 2]| [(p[0] - scene.origin[0]) as f32, (p[1] - scene.origin[1]) as f32];
        let vec4 = |v: [f64; 3], w: f64| [v[0] as f32, v[1] as f32, v[2] as f32, w as f32];
        let color = |c: [f32; 3], w: f32| [c[0], c[1], c[2], w];
        let [right, up, back] = camera.axes();
        let eye = camera.eye();
        let radius = scene.half[0].hypot(scene.half[1]) * 1.3 + scene.half[2];
        let [x, y] = local(map.region.min);
        let side = if camera.sees_top() { 1.0 } else { -1.0 };
        let uniform = BoardUniform {
            view_proj: camera.matrix(scene.origin, radius, viewport),
            eye: vec4([eye[0] - scene.origin[0], eye[1] - scene.origin[1], eye[2]], side),
            cam_right: vec4(right, 0.0),
            cam_up: vec4(up, 0.0),
            cam_back: vec4(back, 0.0),
            region: [
                x,
                y,
                (map.region.max[0] - map.region.min[0]) as f32,
                (map.region.max[1] - map.region.min[1]) as f32,
            ],
            params: [
                scene.half[2] as f32,
                (1.0 / map.region.density) as f32,
                // What it lies on isn't seen edge-on.
                look.shadow * ((back[2].abs() as f32 - 0.06) / 0.3).clamp(0.0, 1.0),
                look.lumpy,
            ],
            shadow_rect: scene.shadow.rect,
            mask_laminate: color(look.mask_laminate, 0.0),
            mask_copper: color(look.mask_copper, 0.0),
            silk: color(look.silk, 0.0),
            finish: color(look.finish, look.roughness),
            backdrop_center: color(look.backdrop[0], 0.0),
            backdrop_edge: color(look.backdrop[1], 0.0),
            viewport: [size[0] as f32, size[1] as f32, 0.0, 0.0],
        };
        if self.drawn == Some(uniform) {
            return;
        }
        self.drawn = Some(uniform);
        queue.write_buffer(self.uniform.as_ref().expect("uploaded"), 0, bytemuck::bytes_of(&uniform));

        let target = self.target.as_ref().expect("made above");
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("board"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.samples,
                depth_slice: None,
                resolve_target: Some(&target.picture),
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Discard },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &target.depth,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_bind_group(0, &map.bind_group, &[]);
        pass.set_pipeline(&renderer.backdrop);
        pass.draw(0..3, 0..1);
        pass.set_pipeline(&renderer.shadow);
        pass.draw(0..4, 0..1);
        if let Some(buffer) = &self.vertices {
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.set_pipeline(&renderer.walls);
            pass.draw(scene.walls.clone(), 0..1);
            pass.set_pipeline(&renderer.surface);
            pass.draw(if side > 0.0 { scene.top.clone() } else { scene.bottom.clone() }, 0..1);
        }
    }

    /// Copy the last picture into `pass`, over its viewport.
    pub fn paint(&self, renderer: &BoardRenderer, pass: &mut wgpu::RenderPass<'_>) {
        if let Some(t) = &self.target {
            pass.set_pipeline(&renderer.copy);
            pass.set_bind_group(0, &t.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// The last picture.
    pub(crate) fn picture(&self) -> Option<&wgpu::Texture> {
        self.target.as_ref().map(|t| &t.texture)
    }

    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, renderer: &BoardRenderer, scene: &BoardScene) {
        let mut maps = GpuScene::new(device, &renderer.canvas);
        maps.upload(device, queue, &scene.maps.snapshot());
        let layers: Vec<LayerDraw> =
            (0..scene.maps.layer_count() as u16).map(|layer| LayerDraw { layer, opacity: 1.0 }).collect();
        maps.set_layers(device, queue, &renderer.canvas, &layers);
        self.maps = Some(maps);
        self.vertices = (!scene.vertices.is_empty()).then(|| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("board vertices"),
                size: size_of_val(&scene.vertices[..]) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&scene.vertices));
            buffer
        });
        let [width, height] = scene.shadow.size.map(|s| s.max(1));
        let shadow = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("board shadow"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        if scene.shadow.data.len() == (width * height) as usize {
            queue.write_texture(
                shadow.as_image_copy(),
                &scene.shadow.data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width), rows_per_image: None },
                wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            );
        }
        self.shadow = Some(shadow.create_view(&Default::default()));
        self.uniform.get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("board uniform"),
                size: size_of::<BoardUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        self.map = None;
        self.drawn = None;
        self.scene = Some(scene.id);
    }

    /// Draw the layers of the side seen into the map, unless it still serves.
    #[allow(clippy::too_many_arguments)]
    fn update_map(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        renderer: &BoardRenderer,
        scene: &BoardScene,
        camera: &OrbitCamera,
        viewport: [f64; 2],
    ) {
        let top = camera.sees_top();
        let seen = visible_region(scene, camera, viewport);
        let seen = match (seen, &self.map) {
            (Some(s), _) => s,
            // Nothing on the screen: any map will do.
            (None, Some(_)) => return,
            (None, None) => Region { min: scene.origin, max: scene.origin, density: 1.0 },
        };
        let (region, size) = map_region(scene, seen);
        if self.map.as_ref().is_some_and(|m| m.top == top && m.region.serves(&seen, &region)) {
            return;
        }
        let mut map = match self.map.take() {
            Some(m) if m.size == size => m,
            _ => self.new_map(device, renderer, size),
        };
        (map.region, map.top) = (region, top);
        let view = Camera {
            center: [(region.min[0] + region.max[0]) * 0.5, (region.min[1] + region.max[1]) * 0.5],
            zoom: region.density,
        };
        let background = Background { show_grid: false, ..Default::default() };
        let maps = self.maps.as_ref().expect("uploaded");
        maps.set_view(queue, &ViewUniform::new(&view, [size[0] as f32, size[1] as f32], 1.0, &background));
        let mut pass = begin(encoder, &map.levels[0]);
        for channel in MapChannel::ALL {
            let pipeline = if channel == MapChannel::Tented { &renderer.map_alpha } else { &renderer.map_color };
            maps.draw_layer(&mut pass, pipeline, channel.layer(top));
        }
        drop(pass);
        for (from, to) in map.halve.iter().zip(&map.levels[1..]) {
            let mut pass = begin(encoder, to);
            pass.set_pipeline(&renderer.halve);
            pass.set_bind_group(0, from, &[]);
            pass.draw(0..3, 0..1);
        }
        self.map = Some(map);
    }

    fn new_map(&self, device: &wgpu::Device, renderer: &BoardRenderer, size: [u32; 2]) -> Map {
        let levels = MAP_LEVELS.min(size[0].min(size[1]).ilog2() + 1);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("board map"),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let levels: Vec<wgpu::TextureView> = (0..levels)
            .map(|l| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    base_mip_level: l,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        let halve = levels[..levels.len() - 1]
            .iter()
            .map(|v| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("board map level"),
                    layout: &renderer.halve_layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(v) }],
                })
            })
            .collect();
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("board"),
            layout: &renderer.layout,
            entries: &[
                entry(0, self.uniform.as_ref().expect("uploaded").as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(&texture.create_view(&Default::default()))),
                entry(2, wgpu::BindingResource::Sampler(&renderer.map_sampler)),
                entry(3, wgpu::BindingResource::TextureView(self.shadow.as_ref().expect("uploaded"))),
                entry(4, wgpu::BindingResource::Sampler(&renderer.linear)),
            ],
        });
        let region = Region { min: [0.0; 2], max: [0.0; 2], density: 0.0 };
        Map { size, levels, halve, bind_group, region, top: true }
    }
}

/// A pass that clears `view` and draws into it.
fn begin<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &wgpu::TextureView) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("board map"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
        })],
        ..Default::default()
    })
}

impl Target {
    fn new(device: &wgpu::Device, renderer: &BoardRenderer, size: [u32; 2]) -> Target {
        let texture = |label, sample_count, format, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let picture = texture(
            "board picture",
            1,
            FORMAT,
            attachment | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        );
        let view = picture.create_view(&Default::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("board picture"),
            layout: &renderer.copy_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&renderer.linear) },
            ],
        });
        Target {
            size,
            samples: texture("board samples", SAMPLES, FORMAT, attachment).create_view(&Default::default()),
            depth: texture("board depth", SAMPLES, DEPTH, attachment).create_view(&Default::default()),
            texture: picture,
            picture: view,
            bind_group,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: [f64; 2] = [800.0, 600.0];

    #[test]
    fn the_map_covers_what_is_seen() {
        let scene = BoardScene::new([100.0, 50.0], [40.0, 30.0, 0.8]);
        let mut camera = OrbitCamera::top();
        scene.fit(&mut camera, VP);
        let seen = visible_region(&scene, &camera, VP).unwrap();
        assert_eq!((seen.min, seen.max), ([60.0, 20.0], [140.0, 80.0]), "the whole board");
        let (region, size) = map_region(&scene, seen);
        assert!(region.serves(&seen, &region));
        assert!(size[0] > 800 && size[0] <= 4096, "{size:?}");
        // Close up: a small part at a higher density, which the first map can't serve.
        camera.zoom_at(50.0, [400.0, 300.0], VP, 0.8);
        let close = visible_region(&scene, &camera, VP).unwrap();
        assert!(close.max[0] - close.min[0] < 3.0);
        let (wanted, size) = map_region(&scene, close);
        assert!(size.iter().all(|&s| s <= 4096));
        assert!(!region.serves(&close, &wanted));
        // Looking elsewhere.
        camera.target = [1000.0, 50.0, 0.0];
        assert!(visible_region(&scene, &camera, VP).is_none());
    }

    #[test]
    fn grazing_views_stay_within_bounds() {
        let scene = BoardScene::new([0.0, 0.0], [200.0, 150.0, 0.8]);
        let mut camera = OrbitCamera::new(0.3, 0.05);
        scene.fit(&mut camera, VP);
        camera.distance = 5.0;
        let seen = visible_region(&scene, &camera, VP).unwrap();
        assert!(seen.density.is_finite() && seen.max[0] <= 200.0 && seen.min[0] >= -200.0);
    }
}
