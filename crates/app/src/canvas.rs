//! Canvas widget: hosts a GPU rendered [`Scene`] inside egui and handles navigation.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use render::gpu::{Background, GpuScene, Renderer, ViewUniform};
use render::{Camera, LayerDraw, Scene, SceneUpload};

/// Ids of dropped canvases whose GPU scenes are freed by the next `prepare`.
static RELEASED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);
/// Canvases draw a crosshair at the pointer (View → Crosshair).
static CROSSHAIR: AtomicBool = AtomicBool::new(false);

pub fn set_crosshair(on: bool) {
    CROSSHAIR.store(on, Ordering::Relaxed);
}

/// Shared GPU state, stored in egui-wgpu's callback resources.
pub struct CanvasResources {
    renderer: Renderer,
    scenes: Vec<(u64, GpuScene)>,
}

impl CanvasResources {
    pub fn install(rs: &egui_wgpu::RenderState) {
        let renderer = Renderer::new(&rs.device, rs.target_format);
        rs.renderer.write().callback_resources.insert(CanvasResources { renderer, scenes: Vec::new() });
    }
}

/// A GPU canvas. Each has its own GPU scene, freed when the canvas is dropped.
pub struct Canvas {
    id: u64,
    pub camera: Camera,
    pub background: Background,
    /// The editor whose theme it shows (the crosshair's colour; callers set the
    /// background, see [`Canvas::restyle`]).
    pub editor: view::style::Editor,
    /// Uploads not yet consumed by the GPU (applied in order during `prepare`).
    pending: Arc<Mutex<Vec<SceneUpload>>>,
    /// The scene its GPU copy is of ([`Scene::take_upload_for`]): a canvas moved to
    /// another window, or made anew for a scene another canvas showed, starts with all
    /// of it.
    fed: Option<u64>,
    fit_requested: bool,
    pub cursor_world: Option<[f64; 2]>,
    viewport: [f64; 2],
    rect: egui::Rect,
    /// Cmd+wheel (Ctrl elsewhere) steps something (the Route tool's width) instead of
    /// zooming; read them with [`Canvas::take_command_wheel`]. Set by the caller each
    /// frame before [`Canvas::ui`].
    pub command_wheel: bool,
    wheel_steps: f64,
    /// The last mouse wheel notch counted as a step: egui's time and direction.
    last_notch: Option<(f64, f64)>,
    /// A short note next to the pointer ([`Canvas::flash`]) and when it was set.
    tip: Option<(String, web_time::Instant)>,
    /// A pan drag: where the pointer was last frame, and a cursor warp to the other side
    /// of the canvas that hasn't shown up in the pointer position yet.
    pan: Option<Pan>,
}

#[derive(Clone, Copy, Debug)]
struct Pan {
    last: egui::Pos2,
    warp: Option<Warp>,
}

/// The cursor was put from `from` to `to`, but no pointer position from there has come in yet.
#[derive(Clone, Copy, Debug)]
struct Warp {
    from: egui::Pos2,
    to: egui::Pos2,
    /// When (egui's time), and how many tries that makes in a row.
    at: f64,
    tries: u32,
}

/// How long a cursor warp may take to show (seconds): until then, positions on the old side
/// are moves from before it that were still queued.
const WARP_WAIT: f64 = 0.5;
/// A pan drag gives up wrapping after this many warps in a row that never showed (Wayland
/// can't warp). The next drag tries again.
const WARP_TRIES: u32 = 3;
/// A pan drag wraps the cursor around once it is this close (points) to the canvas edge.
const WRAP_MARGIN: f32 = 3.0;

/// Where the cursor at `pos` wraps to during a pan in `rect`: the other side for a
/// pointer at or past an edge (`None` inside).
fn wrap_point(rect: egui::Rect, pos: egui::Pos2) -> Option<egui::Pos2> {
    let inner = rect.shrink(WRAP_MARGIN);
    if inner.width() < 20.0 || inner.height() < 20.0 || inner.shrink(1.0).contains(pos) {
        return None;
    }
    // Keep a point clear of the edges, so the warped cursor doesn't wrap straight back.
    let wrap = |p: f32, lo: f32, hi: f32| {
        if p <= lo {
            hi - 1.0 - (lo - p).min(hi - lo - 2.0)
        } else if p >= hi {
            lo + 1.0 + (p - hi).min(hi - lo - 2.0)
        } else {
            p
        }
    };
    Some(egui::pos2(wrap(pos.x, inner.min.x, inner.max.x), wrap(pos.y, inner.min.y, inner.max.y)))
}

impl Pan {
    /// The pointer is at `pos` in a pan over `rect`: how far that pans, and where to put
    /// the cursor if it is to wrap around now.
    fn step(&mut self, pos: egui::Pos2, rect: egui::Rect, now: f64) -> (egui::Vec2, Option<egui::Pos2>) {
        let last = std::mem::replace(&mut self.last, pos);
        let mut delta = pos - last;
        let mut tries = 0;
        if let Some(w) = self.warp {
            // A jump there from the old side, not the hand moving across.
            let across = last.distance(w.to) > w.from.distance(w.to) / 2.0;
            if across && pos.distance(w.to) < pos.distance(last) {
                // Arrived: the movement since is from where the cursor was put.
                delta = pos - w.to;
            } else if now - w.at < WARP_WAIT || w.tries >= WARP_TRIES {
                return (delta, None);
            } else {
                tries = w.tries;
            }
        }
        self.warp = wrap_point(rect, pos).map(|to| Warp { from: pos, to, at: now, tries: tries + 1 });
        (delta, self.warp.map(|w| w.to))
    }
}

/// How long a [`Canvas::flash`] note stays.
const TIP_TIME: std::time::Duration = std::time::Duration::from_millis(1200);

impl Canvas {
    /// A canvas of `editor` with a grid of `grid` world units.
    pub fn new(editor: view::style::Editor, grid: f32) -> Self {
        let background = crate::theme::style(editor).background(grid);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            camera: Camera::default(),
            background,
            editor,
            pending: Default::default(),
            fed: None,
            fit_requested: true,
            cursor_world: None,
            viewport: [1.0, 1.0],
            rect: egui::Rect::NOTHING,
            command_wheel: false,
            wheel_steps: 0.0,
            last_notch: None,
            tip: None,
            pan: None,
        }
    }

    /// Show `editor`'s theme: its background (keeping the grid).
    pub fn restyle(&mut self, editor: view::style::Editor) {
        self.editor = editor;
        self.background = crate::theme::style(editor).background(self.background.grid);
    }

    /// Whole Cmd+wheel steps since the last call (up: positive), with
    /// [`Canvas::command_wheel`] on. A trackpad's small deltas add up to steps.
    pub fn take_command_wheel(&mut self) -> i32 {
        let whole = self.wheel_steps.trunc();
        self.wheel_steps -= whole;
        whole as i32
    }

    /// Show `text` next to the pointer for a moment.
    pub fn flash(&mut self, text: String) {
        self.tip = Some((text, web_time::Instant::now()));
    }

    fn tip_ui(&mut self, ui: &egui::Ui, response: &egui::Response) {
        let Some((text, since)) = &self.tip else { return };
        let left = TIP_TIME.saturating_sub(since.elapsed());
        if left.is_zero() || !response.hovered() {
            self.tip = None;
            return;
        }
        ui.ctx().request_repaint_after(left);
        egui::Tooltip::always_open(
            ui.ctx().clone(),
            ui.layer_id(),
            crate::ids::unique("canvas_flash"),
            egui::PopupAnchor::Pointer,
        )
        .gap(14.0)
        // On one line: the tooltip keeps its last width, and a longer text would wrap.
        .show(|ui| ui.add(egui::Label::new(text.as_str()).wrap_mode(egui::TextWrapMode::Extend)));
    }

    pub fn request_fit(&mut self) {
        self.fit_requested = true;
    }

    /// Show this part of the world (a restored camera): no fit to the content.
    pub fn set_camera(&mut self, camera: Camera) {
        self.camera = camera;
        self.fit_requested = false;
    }

    /// Canvas size in points.
    pub fn viewport(&self) -> [f64; 2] {
        self.viewport
    }

    pub fn fit(&mut self, scene: &Scene) {
        if let Some(b) = scene.bounds() {
            self.camera.fit(b, self.viewport, 32.0);
        }
    }

    pub fn screen_to_world(&self, p: egui::Pos2) -> [f64; 2] {
        self.camera.screen_to_world([(p.x - self.rect.min.x) as f64, (p.y - self.rect.min.y) as f64], self.viewport)
    }

    pub fn world_to_screen(&self, w: [f64; 2]) -> egui::Pos2 {
        let [x, y] = self.camera.world_to_screen(w, self.viewport);
        egui::pos2(self.rect.min.x + x as f32, self.rect.min.y + y as f32)
    }

    /// Draw the scene and handle navigation: middle/right drag and trackpad scroll pan,
    /// mouse wheel and pinch zoom. The primary button is left to the editing tools.
    pub fn ui(&mut self, ui: &mut egui::Ui, scene: &mut Scene) -> egui::Response {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
        // A press here is work in this canvas: the keys (undo, the tools') are its, also
        // when it turns into a drag, after which egui would leave the keyboard with a
        // panel's widget (it lets go on clicks only).
        if response.hovered() && ui.input(|i| i.pointer.any_pressed()) {
            take_keyboard(ui.ctx());
        }
        self.rect = rect;
        self.viewport = [rect.width() as f64, rect.height() as f64];
        if self.fit_requested && rect.width() > 1.0 {
            self.fit(scene);
            self.fit_requested = false;
        }
        self.handle_input(ui, &response, rect);
        self.paint(ui, rect, scene);
        self.tip_ui(ui, &response);
        if CROSSHAIR.load(Ordering::Relaxed)
            && let Some(at) = response.hover_pos()
        {
            let color = crate::theme::style(self.editor).pal().crosshair;
            draw_crosshair(ui, rect, at, crate::theme::color(color));
        }
        response
    }

    /// Draw the scene into `rect` without handling input.
    pub fn paint(&mut self, ui: &egui::Ui, rect: egui::Rect, scene: &mut Scene) {
        self.rect = rect;
        self.viewport = [rect.width() as f64, rect.height() as f64];
        let upload = scene.take_upload_for(&mut self.fed);
        if !upload.is_empty() {
            self.pending.lock().unwrap().push(upload);
        }
        let ppp = ui.ctx().pixels_per_point();
        let view = ViewUniform::new(&self.camera, [rect.width(), rect.height()], ppp, &self.background);
        let callback = CanvasCallback {
            id: self.id,
            rect,
            view,
            pending: self.pending.clone(),
            layers: scene.draw_layers(self.camera.zoom),
        };
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, callback));
    }

    /// Pan by the pointer's movement. At the canvas edge the cursor wraps around to the
    /// other side (as in KiCad), so a drag pans any distance.
    fn pan_drag(&mut self, ui: &egui::Ui, response: &egui::Response, rect: egui::Rect) {
        let (pos, now) = ui.input(|i| (i.pointer.latest_pos(), i.time));
        let Some(pos) = pos else { return };
        let pan = self.pan.get_or_insert(Pan { last: pos - response.drag_delta(), warp: None });
        let (delta, warp) = pan.step(pos, rect, now);
        self.camera.pan_pixels([delta.x as f64, delta.y as f64]);
        if let Some(to) = warp {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::CursorPosition(to));
        }
    }

    fn handle_input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: egui::Rect) {
        let vp = self.viewport;
        let local = |p: egui::Pos2| [(p.x - rect.min.x) as f64, (p.y - rect.min.y) as f64];

        if response.dragged_by(egui::PointerButton::Middle) || response.dragged_by(egui::PointerButton::Secondary) {
            self.pan_drag(ui, response, rect);
        } else {
            self.pan = None;
        }
        if response.double_clicked_by(egui::PointerButton::Middle) {
            self.fit_requested = true;
        }

        let hover = response.hover_pos();
        self.cursor_world = hover.map(|p| self.camera.screen_to_world(local(p), vp));
        let Some(hover) = hover else { return };
        let anchor = local(hover);

        ui.input(|i| {
            for e in &i.events {
                if let egui::Event::MouseWheel { unit, delta, source, modifiers, .. } = e {
                    // A browser doesn't say what scrolled; the page classifies it.
                    #[cfg(target_arch = "wasm32")]
                    let source = &match source {
                        egui::MouseWheelSource::Unknown => crate::web::wheel_source(),
                        s => *s,
                    };
                    if modifiers.command && self.command_wheel {
                        self.wheel_steps += match (source, unit) {
                            // macOS sends an event per notch of a mouse wheel, but with
                            // accelerated deltas (a slow notch is a fraction of a line):
                            // count the notches.
                            (egui::MouseWheelSource::Wheel, _) => {
                                let sign = delta.y.signum() as f64;
                                if delta.y != 0.0 && notch_counts(&mut self.last_notch, i.time, sign) {
                                    sign
                                } else {
                                    0.0
                                }
                            }
                            (_, egui::MouseWheelUnit::Point) => delta.y as f64 / 50.0,
                            (_, egui::MouseWheelUnit::Line) => delta.y as f64,
                            (_, egui::MouseWheelUnit::Page) => delta.y as f64 * 10.0,
                        };
                        continue;
                    }
                    if modifiers.command || modifiers.ctrl {
                        continue; // handled as zoom_delta by egui
                    }
                    if let Some(factor) = wheel_zoom(*source, *unit, delta.y) {
                        // Mouse wheel zooms around the cursor, like most CAD tools.
                        self.camera.zoom_at(factor, anchor, vp);
                    } else {
                        // Two-finger trackpad scroll pans.
                        self.camera.pan_pixels([delta.x as f64, delta.y as f64]);
                    }
                }
            }
            // egui counts Cmd+wheel into the zoom, smoothed over the following frames:
            // while Cmd+wheel steps instead, only pinches zoom.
            let z = if self.command_wheel {
                let pinch = i.events.iter().map(|e| if let egui::Event::Zoom(f) = e { *f } else { 1.0 }).product();
                i.multi_touch().map_or(pinch, |t| t.zoom_delta)
            } else {
                i.zoom_delta()
            };
            if z != 1.0 {
                self.camera.zoom_at(z as f64, anchor, vp);
            }
        });
    }
}

/// What a mouse wheel's event zooms by. `None`: a trackpad's two fingers, which pan.
fn wheel_zoom(source: egui::MouseWheelSource, unit: egui::MouseWheelUnit, delta: f32) -> Option<f64> {
    let is_wheel = match source {
        egui::MouseWheelSource::Wheel => true,
        egui::MouseWheelSource::Trackpad | egui::MouseWheelSource::Momentum => false,
        egui::MouseWheelSource::Unknown => unit != egui::MouseWheelUnit::Point,
    };
    let steps = match unit {
        // A browser sends an event per notch, its pixels depending on the system and
        // acceleration: a step each, as on the desktop.
        egui::MouseWheelUnit::Point if cfg!(target_arch = "wasm32") => delta.signum() as f64,
        egui::MouseWheelUnit::Point => delta as f64 / 50.0,
        egui::MouseWheelUnit::Line => delta as f64,
        egui::MouseWheelUnit::Page => delta as f64 * 10.0,
    };
    is_wheel.then(|| 1.18f64.powf(steps))
}

/// The wheel, trackpad and pinch input of this frame for a canvas under the pointer that
/// has no Cmd+wheel of its own: the zoom factor, and how far two fingers pan.
pub fn zoom_and_scroll(ui: &egui::Ui) -> (f64, egui::Vec2) {
    ui.input(|i| {
        let (mut zoom, mut pan) = (i.zoom_delta() as f64, egui::Vec2::ZERO);
        for e in &i.events {
            let egui::Event::MouseWheel { unit, delta, source, modifiers, .. } = e else { continue };
            #[cfg(target_arch = "wasm32")]
            let source = &match source {
                egui::MouseWheelSource::Unknown => crate::web::wheel_source(),
                s => *s,
            };
            if modifiers.command || modifiers.ctrl {
                continue; // in egui's zoom_delta
            }
            match wheel_zoom(*source, *unit, delta.y) {
                Some(factor) => zoom *= factor,
                None => pan += *delta,
            }
        }
        (zoom, pan)
    })
}

/// Some mouse drivers send a burst of events per wheel notch: in one direction, a notch
/// counts at most every [`NOTCH_GAP`] seconds (still 25 steps a second when spun fast).
/// `last` is the last counted notch's time and direction.
fn notch_counts(last: &mut Option<(f64, f64)>, time: f64, sign: f64) -> bool {
    const NOTCH_GAP: f64 = 0.04;
    let counts = last.is_none_or(|(t, s)| s != sign || time - t >= NOTCH_GAP);
    if counts {
        *last = Some((time, sign));
    }
    counts
}

impl Drop for Canvas {
    fn drop(&mut self) {
        RELEASED.lock().unwrap().push(self.id);
    }
}

struct CanvasCallback {
    id: u64,
    /// Where it paints, in points (egui rounds it to the pass's viewport).
    rect: egui::Rect,
    view: ViewUniform,
    pending: Arc<Mutex<Vec<SceneUpload>>>,
    layers: Vec<LayerDraw>,
}

impl CallbackTrait for CanvasCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let res: &mut CanvasResources = resources.get_mut().expect("canvas resources installed");
        let released = std::mem::take(&mut *RELEASED.lock().unwrap());
        if !released.is_empty() {
            res.scenes.retain(|(id, _)| !released.contains(id));
        }
        let idx = match res.scenes.iter().position(|(id, _)| *id == self.id) {
            Some(i) => i,
            None => {
                res.scenes.push((self.id, GpuScene::new(device, &res.renderer)));
                res.scenes.len() - 1
            }
        };
        let gpu = &mut res.scenes[idx].1;
        for upload in self.pending.lock().unwrap().drain(..) {
            gpu.upload(device, queue, &upload);
        }
        // The viewport egui_wgpu sets for the paint callback.
        let vp =
            egui::epaint::ViewportInPixels::from_points(&self.rect, screen.pixels_per_point, screen.size_in_pixels);
        let mut view = self.view;
        view.set_viewport_px([vp.left_px as f32, vp.top_px as f32], [vp.width_px as f32, vp.height_px as f32]);
        gpu.set_view(queue, &view);
        gpu.set_layers(device, queue, &res.renderer, &self.layers);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        let res: &CanvasResources = resources.get().expect("canvas resources installed");
        if let Some((_, gpu)) = res.scenes.iter().find(|(id, _)| *id == self.id) {
            gpu.draw(&res.renderer, pass, &self.layers);
        }
    }
}

/// The keyboard leaves whichever widget has it (a list, a field): keys go to the
/// canvases and the keymap again.
pub fn take_keyboard(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// The pointer at `hover` (screen; `None`: off the canvas) for the active placing tool
/// `tool` on `canvas`, snapped to the grid by `grid` with the snapping keys `keys`; then
/// a press if `press`. Returns what the press did. `last_press` remembers presses: a
/// second one soon after at the same spot is a double click.
#[allow(clippy::too_many_arguments)]
pub fn drive_tool<T: view::canvas_tool::CanvasTool>(
    ui: &egui::Ui,
    hover: Option<egui::Pos2>,
    canvas: &Canvas,
    (grid, keys): (impl Fn(model::Point) -> model::Point, view::SnapKeys),
    tool: &mut T,
    target: &mut T::Target<'_>,
    press: bool,
    last_press: &mut Option<(f64, egui::Pos2)>,
) -> Option<Result<view::canvas_tool::Clicked, String>> {
    let pixel = 1e6 / canvas.camera.zoom;
    let pointer = hover.map(|h| {
        let [x, y] = canvas.screen_to_world(h);
        let raw = model::Point::mm(x, y);
        view::canvas_tool::Pointer { raw, grid: grid(raw), pixel, keys }
    });
    tool.pointer(target, pointer);
    if pointer.is_none() || !press {
        return None;
    }
    let (now, at) = ui.input(|i| (i.time, i.pointer.interact_pos()));
    let opts = ui.ctx().options(|o| o.input_options);
    let again = matches!((*last_press, at), (Some((t, q)), Some(p))
        if now - t < opts.max_double_click_delay && q.distance(p) <= opts.max_click_dist);
    *last_press = at.map(|p| (now, p));
    Some(tool.press(target, again))
}

/// Primary-button pointer state over a canvas, in world coordinates, for the editing
/// interaction. `engaged`: an interaction is in progress (keeps receiving input when the
/// pointer leaves the canvas). `None` when there is nothing to report.
pub fn pointer_input(
    ui: &egui::Ui,
    response: &egui::Response,
    canvas: &Canvas,
    engaged: bool,
    hovering: bool,
) -> Option<view::PointerInput> {
    use model::{Coord, Point};
    if !(response.hovered() || engaged || hovering) {
        return None;
    }
    let px_to_nm = |px: f64| (px / canvas.camera.zoom * 1e6) as Coord;
    Some(ui.input(|i| {
        let pos = i.pointer.latest_pos().filter(|_| response.hovered() || engaged);
        view::PointerInput {
            world: pos.map(|p| {
                let [x, y] = canvas.screen_to_world(p);
                Point::mm(x, y)
            }),
            pressed: response.hovered() && i.pointer.primary_pressed(),
            released: i.pointer.primary_released(),
            down: i.pointer.primary_down(),
            shift: i.modifiers.shift,
            command: i.modifiers.command,
            alt: i.modifiers.alt,
            tolerance: px_to_nm(5.0),
            drag_threshold: px_to_nm(4.0),
            screen: pos.map(|p| [p.x as f64, p.y as f64]),
            nm_per_point: 1e6 / canvas.camera.zoom,
        }
    }))
}

/// The crosshair's look (screen points): the hole around the pointer, and the dashes.
const CROSSHAIR_HOLE: f32 = 24.0;
const CROSSHAIR_DASH: f32 = 16.0;
const CROSSHAIR_GAP: f32 = 24.0;

/// Crosshair through `at` across `clip`: dashed horizontal and vertical lines, and
/// fainter 45° ones, leaving a hole around the pointer.
fn draw_crosshair(ui: &egui::Ui, clip: egui::Rect, at: egui::Pos2, color: egui::Color32) {
    use egui::{Shape, Stroke, vec2};
    let painter = ui.painter_at(clip);
    // One physical pixel wide.
    let width = 1.0 / ui.ctx().pixels_per_point();
    let stroke = Stroke::new(width, color);
    let faint = Stroke::new(width, color.gamma_multiply(0.5));
    // Long enough to cross the canvas from anywhere; the painter clips.
    let reach = clip.width() + clip.height();
    let diagonal = std::f32::consts::FRAC_1_SQRT_2;
    let rays = [
        (vec2(1.0, 0.0), stroke),
        (vec2(-1.0, 0.0), stroke),
        (vec2(0.0, 1.0), stroke),
        (vec2(0.0, -1.0), stroke),
        (vec2(diagonal, diagonal), faint),
        (vec2(-diagonal, diagonal), faint),
        (vec2(diagonal, -diagonal), faint),
        (vec2(-diagonal, -diagonal), faint),
    ];
    for (dir, stroke) in rays {
        // Each ray starts its dashes at the hole, so they don't crawl as the pointer moves.
        let line = [at + dir * CROSSHAIR_HOLE, at + dir * reach];
        painter.extend(Shape::dashed_line(&line, stroke, CROSSHAIR_DASH, CROSSHAIR_GAP));
    }
}

/// Draw the interaction's selection box: solid blue for "inside", dashed green for
/// "crossing".
pub fn draw_box(ui: &egui::Ui, canvas: &Canvas, clip: egui::Rect, r: model::Rect, crossing: bool) {
    use crate::theme;
    let a = canvas.world_to_screen(r.min.to_mm());
    let b = canvas.world_to_screen(r.max.to_mm());
    let rect = egui::Rect::from_two_pos(a, b);
    let color = if crossing { theme::success() } else { theme::accent() };
    let painter = ui.painter_at(clip);
    painter.rect_filled(rect, 0.0, color.gamma_multiply(0.12));
    if crossing {
        let pts = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom(), rect.left_top()];
        painter.extend(egui::Shape::dashed_line(&pts, egui::Stroke::new(1.0, color), 6.0, 4.0));
    } else {
        painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0, color), egui::StrokeKind::Inside);
    }
}

/// The pointer over `canvas`, for the handles of what is selected ([`view::grips`]).
pub fn grip_input(
    ui: &egui::Ui,
    response: &egui::Response,
    canvas: &Canvas,
    keys: view::SnapKeys,
) -> view::grips::GripInput {
    let (pos, pressed, down) =
        ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_pressed(), i.pointer.primary_down()));
    let at = pos.map(|p| {
        let [x, y] = canvas.screen_to_world(p);
        ([p.x, p.y], model::Point::mm(x, y))
    });
    view::grips::GripInput {
        at,
        over: response.hovered(),
        pressed,
        down,
        double_clicked: response.double_clicked(),
        tol: (6.0 / canvas.camera.zoom * 1e6) as model::Coord,
        keys,
    }
}

/// Show what the handles did this frame: the handles, the cursor, and frames while one
/// is dragged.
pub fn show_grips<T>(ui: &egui::Ui, canvas: &Canvas, clip: egui::Rect, out: &view::grips::GripOutcome<T>) {
    use view::grips::GripCursor;
    if !out.handles.is_empty() {
        draw_handles(ui, canvas, clip, &out.handles, out.hot);
    }
    match out.cursor {
        Some(GripCursor::Grab) => ui.ctx().set_cursor_icon(egui::CursorIcon::Grab),
        Some(GripCursor::Grabbing) => {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            ui.ctx().request_repaint();
        }
        None => {}
    }
}

/// A loose wire or track end a drag moves along its line: a cursor along it and, before the
/// drag, a handle.
pub fn show_loose_end(
    ui: &egui::Ui,
    canvas: &Canvas,
    clip: egui::Rect,
    end: &editor_core::loose_end::LooseEnd,
    handle: bool,
) {
    use egui::CursorIcon;
    let d = end.far - end.at;
    let (w, h) = (d.x.abs(), d.y.abs());
    ui.ctx().set_cursor_icon(if w > 2 * h {
        CursorIcon::ResizeHorizontal
    } else if h > 2 * w {
        CursorIcon::ResizeVertical
    } else if (d.x > 0) == (d.y > 0) {
        CursorIcon::ResizeNeSw
    } else {
        CursorIcon::ResizeNwSe
    });
    if handle {
        let grip = view::handles::Grip::LineEnd(0);
        draw_handles(ui, canvas, clip, &[view::handles::Handle { grip, pos: end.at }], Some(grip));
    }
}

/// Live preview of the Straighten tool: proposed new paths in accent blue with corner
/// dots, and dangling stubs / redundant bypass loops to delete in dashed warning red
/// with an `×` mark.
pub fn draw_straighten_preview(
    ui: &egui::Ui,
    canvas: &Canvas,
    clip: egui::Rect,
    preview: &view::straighten_tool::StraightenPreview,
) {
    use egui::{Stroke, vec2};
    if !preview.has_changes() {
        return;
    }
    let painter = ui.painter_at(clip);
    let accent = crate::theme::accent();
    let warn = crate::theme::warn();
    let screen = |p: model::Point| canvas.world_to_screen(p.to_mm());
    let px_width = |w: model::Coord| -> f32 {
        if w <= 0 { 4.0 } else { (w as f64 * 1e-6 * canvas.camera.zoom).clamp(3.0, 20.0) as f32 }
    };

    let quiet = crate::theme::text_dim();
    for (i, &(a, b, w)) in preview.remove.iter().enumerate() {
        let (sa, sb) = (screen(a), screen(b));
        if preview.remove_group.get(i).is_some_and(|&g| preview.is_skipped(g)) {
            painter.extend(egui::Shape::dashed_line(&[sa, sb], Stroke::new(1.5, quiet), 4.0, 4.0));
            continue;
        }
        let halo = px_width(w) + 4.0;
        painter.line_segment([sa, sb], Stroke::new(halo, warn.gamma_multiply(0.28)));
        painter.extend(egui::Shape::dashed_line(&[sa, sb], Stroke::new(2.0, warn), 6.0, 4.0));
        if sa.distance(sb) >= 10.0 {
            let mid = sa + (sb - sa) * 0.5;
            let cross = Stroke::new(1.8, warn);
            painter.line_segment([mid - vec2(4.0, 4.0), mid + vec2(4.0, 4.0)], cross);
            painter.line_segment([mid - vec2(4.0, -4.0), mid + vec2(4.0, -4.0)], cross);
        }
    }

    for (i, (path, w)) in preview.paths.iter().enumerate() {
        if path.len() < 2 {
            continue;
        }
        let pts: Vec<egui::Pos2> = path.iter().copied().map(screen).collect();
        if preview.path_group.get(i).is_some_and(|&g| preview.is_skipped(g)) {
            painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5, quiet), 4.0, 4.0));
            continue;
        }
        let halo = px_width(*w).max(5.0);
        painter.add(egui::Shape::line(pts.clone(), Stroke::new(halo, accent.gamma_multiply(0.28))));
        painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.0, accent)));
        for &corner in &pts[1..pts.len() - 1] {
            painter.circle_filled(corner, 2.5, accent);
        }
    }
}

/// A one-line hint on a pill at the bottom of the canvas (the Straighten review).
pub fn draw_review_hint(ui: &egui::Ui, clip: egui::Rect, text: &str) {
    let painter = ui.painter_at(clip);
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), ui.visuals().text_color());
    let size = galley.size() + egui::vec2(20.0, 10.0);
    let rect = egui::Rect::from_center_size(clip.center_bottom() - egui::vec2(0.0, 64.0), size);
    painter.rect(
        rect,
        size.y / 2.0,
        crate::theme::panel(),
        egui::Stroke::new(1.0, crate::theme::accent()),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + egui::vec2(10.0, 5.0), galley, ui.visuals().text_color());
}

/// Handles of the selected drawing, zone or keepout: corners as squares, the others as
/// small circles; the one under the pointer filled.
pub fn draw_handles(
    ui: &egui::Ui,
    canvas: &Canvas,
    clip: egui::Rect,
    handles: &[view::handles::Handle],
    hot: Option<view::handles::Grip>,
) {
    let painter = ui.painter_at(clip);
    let accent = crate::theme::accent();
    let bg = crate::theme::panel();
    for h in handles {
        let c = canvas.world_to_screen([h.pos.x as f64 * 1e-6, h.pos.y as f64 * 1e-6]);
        let fill = if hot == Some(h.grip) { accent } else { bg };
        let stroke = egui::Stroke::new(1.5, accent);
        if h.is_minor() {
            painter.circle(c, 3.5, fill, stroke);
        } else {
            let r = egui::Rect::from_center_size(c, egui::vec2(8.0, 8.0));
            painter.rect(r, 1.0, fill, stroke, egui::StrokeKind::Middle);
        }
    }
}

/// The Measure tool's Clearance overlay: the picked objects' outlines (and the hovered
/// one's, thinner), the gap as a ruler between the nearest points, and its reading with
/// the rule (in the warning colour when the gap is too small).
pub fn draw_clearance(
    ui: &egui::Ui,
    canvas: &Canvas,
    clip: egui::Rect,
    picked: &[editor_core::copper::Geo],
    hover: &[editor_core::copper::Geo],
    gap: Option<&editor_core::clearance::Gap>,
) {
    use egui::{FontId, Stroke, vec2};
    let painter = ui.painter_at(clip);
    let accent = crate::theme::accent();
    let screen = |p: model::Point| canvas.world_to_screen([p.x as f64 * 1e-6, p.y as f64 * 1e-6]);
    let outline = |g: &editor_core::copper::Geo, stroke: Stroke| {
        for line in view::measure::geo_outlines(g) {
            painter.add(egui::Shape::line(line.into_iter().map(screen).collect(), stroke));
        }
    };
    for g in hover {
        outline(g, Stroke::new(1.0, accent.gamma_multiply(0.7)));
    }
    for g in picked {
        outline(g, Stroke::new(2.0, accent));
    }
    let Some(gap) = gap else { return };
    let color = if gap.violates() { crate::theme::warn() } else { accent };
    let (sa, sb) = (screen(gap.a), screen(gap.b));
    let stroke = Stroke::new(2.0, color);
    painter.line_segment([sa, sb], stroke);
    for c in [sa, sb] {
        painter.circle_filled(c, 3.0, color);
    }
    let text = view::measure::gap_text(gap, crate::units::fmt);
    let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), ui.visuals().text_color());
    let centre = sa + (sb - sa) / 2.0;
    let inner = clip.shrink(8.0);
    let mut pos = centre + vec2(12.0, 10.0);
    let size = galley.size();
    if pos.x + size.x > inner.right() {
        pos.x = centre.x - 12.0 - size.x;
    }
    if pos.y + size.y > inner.bottom() {
        pos.y = centre.y - 10.0 - size.y;
    }
    pos = pos.max(inner.min);
    let bg = egui::Rect::from_min_size(pos, size).expand(5.0);
    painter.rect(bg, 4.0, crate::theme::panel(), Stroke::new(1.0, color), egui::StrokeKind::Inside);
    painter.galley(pos, galley, ui.visuals().text_color());
}

/// The measure tool's overlay: the snap target ring, the ruler with crosses at its ends
/// and a label with length, ΔX, ΔY and angle in the current unit.
pub fn draw_measure(ui: &egui::Ui, canvas: &Canvas, clip: egui::Rect, m: &view::measure::Measure) {
    use egui::{FontId, Stroke, vec2};
    let painter = ui.painter_at(clip);
    let accent = crate::theme::accent();
    let screen = |p: model::Point| canvas.world_to_screen([p.x as f64 * 1e-6, p.y as f64 * 1e-6]);
    if let Some(t) = m.target {
        painter.circle_stroke(screen(t), 6.0, Stroke::new(1.5, accent));
    }
    let (Some((a, b)), Some(r)) = (m.segment(), m.reading()) else { return };
    let (sa, sb) = (screen(a), screen(b));
    let stroke = Stroke::new(2.0, accent);
    painter.line_segment([sa, sb], stroke);
    for c in [sa, sb] {
        painter.line_segment([c - vec2(5.0, 5.0), c + vec2(5.0, 5.0)], stroke);
        painter.line_segment([c - vec2(5.0, -5.0), c + vec2(5.0, -5.0)], stroke);
    }
    let text = format!(
        "{}\nΔX {}   ΔY {}   {:.1}°",
        crate::units::fmt(r.length.round() as model::Coord),
        crate::units::fmt(r.dx),
        crate::units::fmt(r.dy),
        r.angle
    );
    let font = FontId::proportional(12.0);
    let galley = painter.layout_no_wrap(text, font, ui.visuals().text_color());
    // Beside the end, away from the ruler.
    let away = if sb.x >= sa.x { 14.0 } else { -14.0 - galley.size().x };
    let mut pos = sb + vec2(away, 10.0);
    // Kept inside the canvas.
    let size = galley.size();
    let inner = clip.shrink(8.0);
    if pos.x + size.x > inner.right() {
        pos.x = sb.x - 14.0 - size.x;
    }
    if pos.y + size.y > inner.bottom() {
        pos.y = sb.y - 10.0 - size.y;
    }
    pos = pos.max(inner.min);
    let bg = egui::Rect::from_min_size(pos, galley.size()).expand(5.0);
    painter.rect(bg, 4.0, crate::theme::panel(), Stroke::new(1.0, accent), egui::StrokeKind::Inside);
    painter.galley(pos, galley, ui.visuals().text_color());
}

/// The snapping keys held: Shift the fine grid, Alt the grid only, Ctrl no snapping (on
/// every platform the Control key; Cmd stays for selection and shortcuts on macOS).
pub fn snap_keys(ui: &egui::Ui) -> view::SnapKeys {
    ui.input(|i| view::SnapKeys { fine: i.modifiers.shift, grid_only: i.modifiers.alt, free: i.modifiers.ctrl })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pan_at_the_edge_wraps_to_the_other_side() {
        let rect = egui::Rect::from_min_max(egui::pos2(100.0, 50.0), egui::pos2(500.0, 350.0));
        assert_eq!(wrap_point(rect, egui::pos2(300.0, 200.0)), None);
        // Past the right edge by 5: 5 in from the left one (plus the clearance).
        assert_eq!(wrap_point(rect, egui::pos2(502.0, 200.0)), Some(egui::pos2(103.0 + 1.0 + 5.0, 200.0)));
        // At the top edge: to the bottom, x kept.
        assert_eq!(wrap_point(rect, egui::pos2(300.0, 53.0)), Some(egui::pos2(300.0, 346.0)));
        // A corner wraps both ways, and lands inside where it doesn't wrap again.
        let to = wrap_point(rect, egui::pos2(90.0, 40.0)).unwrap();
        assert!(to.x > 400.0 && to.y > 250.0);
        assert_eq!(wrap_point(rect, to), None);
        // Far outside: still lands inside.
        let to = wrap_point(rect, egui::pos2(-5000.0, 200.0)).unwrap();
        assert!(rect.shrink(WRAP_MARGIN).contains(to));
        assert_eq!(wrap_point(rect, to), None);
    }

    #[test]
    fn a_pan_keeps_wrapping_while_old_moves_come_in() {
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 300.0));
        let at = |x: f32| egui::pos2(x, 100.0);
        let mut pan = Pan { last: at(390.0), warp: None };
        let (mut now, mut panned) = (0.0, 0.0);
        let mut step = |pan: &mut Pan, x: f32, dt: f64| {
            now += dt;
            let (delta, warp) = pan.step(at(x), rect, now);
            panned += delta.x;
            (panned, warp.map(|p| p.x))
        };
        // Many rounds: each time a few moves at the old edge are still queued.
        for round in 0..10 {
            let start = round as f32 * 30.0;
            let (_, to) = step(&mut pan, 398.0, 0.01);
            let to = to.expect("wraps");
            assert!(to < 10.0);
            for x in [399.0, 400.0, 401.0, 402.0] {
                assert_eq!(step(&mut pan, x, 0.01).1, None, "waits for the warp");
            }
            // From 390 to 402, then 18 from where the cursor was put.
            assert_eq!(step(&mut pan, to + 18.0, 0.01), (start + 30.0, None));
            pan.last = at(390.0);
        }
    }

    #[test]
    fn a_cursor_that_cannot_wrap_is_tried_again_by_the_next_pan() {
        let rect = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 300.0));
        let at = |x: f32| egui::pos2(x, 100.0);
        let tries = |pan: &mut Pan| (0..100).filter(|&i| pan.step(at(399.0), rect, i as f64 * 0.1).1.is_some()).count();
        let mut pan = Pan { last: at(390.0), warp: None };
        assert_eq!(tries(&mut pan), WARP_TRIES as usize);
        // Then moving across by hand pans as far as the pointer goes.
        let panned: f32 = (0..39).map(|i| pan.step(at(389.0 - 10.0 * i as f32), rect, 20.0).0.x).sum();
        assert_eq!(panned, 9.0 - 399.0);
        assert_eq!(tries(&mut Pan { last: at(390.0), warp: None }), WARP_TRIES as usize);
    }

    #[test]
    fn a_burst_of_wheel_events_is_one_notch() {
        let mut last = None;
        let counted: Vec<bool> =
            [(0.0, 1.0), (0.005, 1.0), (0.02, 1.0), (0.05, 1.0), (0.06, -1.0), (0.07, 1.0), (0.071, 1.0)]
                .into_iter()
                .map(|(t, s)| notch_counts(&mut last, t, s))
                .collect();
        // A burst counts once; the next notch 50 ms on does; turning back counts at once.
        assert_eq!(counted, [true, false, false, true, true, true, false]);
    }
}
