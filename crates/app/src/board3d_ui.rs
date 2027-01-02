//! The finished board in the Gerber tab: the export as a solid in the job file's colours,
//! turned, moved and zoomed with the pointer ([`render::board3d`] draws it).

use std::sync::{Arc, Mutex};

use egui::{Color32, RichText, Sense, Stroke, vec2};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use model::{Finish, MaskColor, SilkColor, Stackup};
use render::board3d::{BoardRenderer, GpuBoard};
use render::{BoardLook, BoardScene, OrbitCamera};
use view::GerberView;

use crate::icons::Icon;
use crate::keymap::{Action, Keymap};
use crate::toolbar::{self, ViewButton};
use crate::{canvas, theme};

/// The status bar's hint.
pub const HINT: &str = "Drag to turn the board, right-drag to move it, scroll to zoom";

/// How long turning the board over takes (seconds).
const FLIP_TIME: f64 = 0.55;

/// Ids of dropped panes whose GPU copies are freed by the next `prepare`.
static RELEASED: Mutex<Vec<egui::Id>> = Mutex::new(Vec::new());

struct Resources {
    target: wgpu::TextureFormat,
    /// Made when the first board shows.
    renderer: Option<BoardRenderer>,
    boards: Vec<(egui::Id, GpuBoard)>,
}

pub fn install(rs: &egui_wgpu::RenderState) {
    let resources = Resources { target: rs.target_format, renderer: None, boards: Vec::new() };
    rs.renderer.write().callback_resources.insert(resources);
}

/// The finished board's view.
pub struct BoardPane {
    id: egui::Id,
    /// Made from the files when it first shows; `Some(None)`: they make no board.
    scene: Option<Option<Arc<BoardScene>>>,
    camera: OrbitCamera,
    /// Shows the whole board, also in a resized tab, until it is moved or zoomed.
    fit: bool,
    /// The size it was fitted to.
    fitted: [f64; 2],
    /// Turning over since then.
    flip: Option<web_time::Instant>,
    /// Colours and finish tried out instead of the job file's.
    trial: Option<Stackup>,
}

impl Default for BoardPane {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        BoardPane {
            id: egui::Id::NULL.with(("board3d", n)),
            scene: None,
            camera: OrbitCamera::angled(),
            fit: true,
            fitted: [0.0; 2],
            flip: None,
            trial: None,
        }
    }
}

impl Drop for BoardPane {
    fn drop(&mut self) {
        RELEASED.lock().unwrap().push(self.id);
    }
}

impl BoardPane {
    /// The files were read again.
    pub fn reset(&mut self) {
        self.scene = None;
    }

    pub fn request_fit(&mut self) {
        self.fit = true;
        self.fitted = [0.0; 2];
    }

    /// Turn the board over.
    pub fn flip(&mut self) {
        // Again on its way: finish the last one first.
        if self.flip.take().is_some() {
            self.camera = self.camera.flipped();
        }
        self.flip = Some(web_time::Instant::now());
    }

    /// The board of `view` in `rect`, with its buttons. `None`: the files make none.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        view: &GerberView,
        keymap: &Keymap,
    ) -> Option<egui::Response> {
        let scene = self.scene.get_or_insert_with(|| view.board().map(Arc::new)).clone()?;
        let response = ui.interact(rect, self.id.with("canvas"), Sense::click_and_drag());
        if response.hovered() && ui.input(|i| i.pointer.any_pressed()) {
            canvas::take_keyboard(ui.ctx());
        }
        let viewport = [rect.width() as f64, rect.height() as f64];
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return Some(response);
        }
        if self.fit && self.fitted != viewport {
            self.fitted = viewport;
            scene.fit(&mut self.camera, viewport);
        }
        self.navigate(ui, &response, &scene, viewport);
        self.animate(ui);

        let stackup = self.trial.as_ref().unwrap_or(&view.stackup);
        let look = view::board3d::look(stackup, theme::style(view::style::Editor::Pcb).theme());
        let callback = BoardCallback { id: self.id, rect, scene: scene.clone(), look, camera: self.camera };
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, callback));

        self.buttons(ui, rect, view, keymap);

        // What is under a resting pointer.
        if self.flip.is_none()
            && !ui.input(|i| i.pointer.any_down())
            && let Some(p) = response.hover_pos()
            && let Some(at) = self.camera.pick(local(rect, p), viewport, scene.surface(&self.camera))
            && let Some(text) = view.describe_side(at, self.camera.sees_top())
        {
            response.clone().on_hover_text_at_pointer(text);
        }
        Some(response)
    }

    fn navigate(&mut self, ui: &egui::Ui, response: &egui::Response, scene: &BoardScene, viewport: [f64; 2]) {
        let drag = response.drag_delta();
        let drag = [drag.x as f64, drag.y as f64];
        if response.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
            if self.flip.take().is_some() {
                self.camera = self.camera.flipped();
            }
            self.camera.turn = 0.0;
            self.camera.orbit(drag);
        } else if response.dragged() {
            self.fit = false;
            self.camera.pan(drag, viewport);
        }
        if response.double_clicked_by(egui::PointerButton::Middle) {
            self.request_fit();
            ui.ctx().request_repaint();
        }
        let Some(hover) = response.hover_pos() else { return };
        let (zoom, scroll) = canvas::zoom_and_scroll(ui);
        if zoom != 1.0 {
            self.fit = false;
            let z = scene.surface(&self.camera);
            self.camera.zoom_at(zoom, local(response.rect, hover), viewport, z);
        }
        if scroll != egui::Vec2::ZERO {
            self.fit = false;
            self.camera.pan([scroll.x as f64, scroll.y as f64], viewport);
        }
    }

    fn animate(&mut self, ui: &egui::Ui) {
        let Some(since) = self.flip else { return };
        let t = since.elapsed().as_secs_f64() / FLIP_TIME;
        if t >= 1.0 {
            self.flip = None;
            self.camera = self.camera.flipped();
        } else {
            self.camera.turn = std::f64::consts::PI * t * t * (3.0 - 2.0 * t);
        }
        ui.ctx().request_repaint();
    }

    fn buttons(&mut self, ui: &mut egui::Ui, rect: egui::Rect, view: &GerberView, keymap: &Keymap) {
        let trial = &mut self.trial;
        let button = |icon, name, about, action| ViewButton { icon, name, about, action, popup: None };
        let buttons = vec![
            ViewButton {
                popup: Some(Box::new(|ui: &mut egui::Ui| look_menu(ui, trial, &view.stackup))),
                ..button(Icon::Palette, "Colours", "Try out mask, silkscreen and finish.", None)
            },
            button(Icon::TurnOver, "Turn over", "Look at the other side.", Some(Action::Flip)),
            button(Icon::Board, "Straight on", "Look straight at this side.", None),
            toolbar::fit_button(),
        ];
        match toolbar::view_row(ui, rect, crate::ids::unique("board3d_buttons"), keymap, buttons) {
            Some(1) => self.flip(),
            Some(2) => {
                let (target, distance) = (self.camera.target, self.camera.distance);
                let straight = if self.camera.sees_top() { OrbitCamera::top() } else { OrbitCamera::bottom() };
                self.flip = None;
                self.camera = OrbitCamera { target, distance, ..straight };
            }
            Some(3) => self.request_fit(),
            _ => return,
        }
        ui.ctx().request_repaint();
    }
}

fn local(rect: egui::Rect, p: egui::Pos2) -> [f64; 2] {
    [(p.x - rect.min.x) as f64, (p.y - rect.min.y) as f64]
}

/// Mask, silkscreen and finish to look at; only the view's, the job file keeps its own.
fn look_menu(ui: &mut egui::Ui, trial: &mut Option<Stackup>, file: &Stackup) {
    let mut s = trial.as_ref().unwrap_or(file).clone();
    let swatch = |ui: &mut egui::Ui, color: [f32; 3], name: &str, chosen: bool| {
        let (r, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
        let [x, y, z] = color;
        let fill: Color32 = egui::Rgba::from_rgb(x, y, z).into();
        ui.painter().circle(r.center(), 8.5, fill, Stroke::new(1.0, theme::border()));
        if chosen || response.hovered() {
            let color = if chosen { theme::accent() } else { theme::text_dim() };
            ui.painter().circle_stroke(r.center(), 11.0, Stroke::new(2.0, color));
        }
        response.on_hover_text(name).clicked()
    };
    let look = |s: &Stackup| view::board3d::look(s, view::style::Theme::Dark);
    ui.label(RichText::new("Solder mask").strong());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for c in MaskColor::ALL {
            let color = look(&Stackup { mask_color: c, ..s.clone() }).mask_copper;
            if swatch(ui, color, c.label(), s.mask_color == c) {
                s.mask_color = c;
            }
        }
    });
    ui.label(RichText::new("Silkscreen").strong());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for c in SilkColor::ALL {
            let color = look(&Stackup { silk_color: c, ..s.clone() }).silk;
            if swatch(ui, color, c.label(), s.silk_color == c) {
                s.silk_color = c;
            }
        }
    });
    ui.label(RichText::new("Surface finish").strong());
    for f in Finish::ALL {
        if ui.selectable_label(s.finish == f, f.label()).clicked() {
            s.finish = f;
        }
    }
    ui.separator();
    ui.label(
        RichText::new("Only for this view: order colours are in Board setup › Stack-up.").color(theme::text_dim()),
    );
    if trial.is_some() && ui.selectable_label(false, "As exported").clicked() {
        *trial = None;
    } else if s != *trial.as_ref().unwrap_or(file) {
        *trial = (s != *file).then_some(s);
    }
}

struct BoardCallback {
    id: egui::Id,
    rect: egui::Rect,
    scene: Arc<BoardScene>,
    look: BoardLook,
    camera: OrbitCamera,
}

impl CallbackTrait for BoardCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let res: &mut Resources = resources.get_mut().expect("board resources installed");
        let released = std::mem::take(&mut *RELEASED.lock().unwrap());
        res.boards.retain(|(id, _)| !released.contains(id));
        let renderer = res.renderer.get_or_insert_with(|| BoardRenderer::new(device, res.target));
        let i = res.boards.iter().position(|(id, _)| *id == self.id).unwrap_or_else(|| {
            res.boards.push((self.id, GpuBoard::default()));
            res.boards.len() - 1
        });
        let vp =
            egui::epaint::ViewportInPixels::from_points(&self.rect, screen.pixels_per_point, screen.size_in_pixels);
        let size = [vp.width_px.max(1) as u32, vp.height_px.max(1) as u32];
        res.boards[i].1.draw(device, queue, encoder, renderer, &self.scene, &self.look, &self.camera, size);
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        let res: &Resources = resources.get().expect("board resources installed");
        if let (Some(renderer), Some((_, board))) = (&res.renderer, res.boards.iter().find(|(id, _)| *id == self.id)) {
            board.paint(renderer, pass);
        }
    }
}
