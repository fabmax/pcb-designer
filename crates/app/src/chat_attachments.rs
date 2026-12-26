//! Images and files of chat messages in the panel ([`crate::chat_ui`]): taken in from the
//! file dialog, a drop or a paste, and drawn as chips.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use chat::Attachment;
use chat::attachment::{Content, thumbnail};
use egui::{Color32, Rect, Sense, Ui, pos2, vec2};

use crate::background::{Job, spawn};
use crate::icons::{self, Icon};
use crate::theme;

/// Attachments being read, for a chat each (`T`).
pub struct Loading<T> {
    jobs: Vec<(T, Job<Result<Attachment, String>>)>,
}

impl<T> Default for Loading<T> {
    fn default() -> Self {
        Loading { jobs: Vec::new() }
    }
}

impl<T: PartialEq + Copy> Loading<T> {
    fn start(
        &mut self,
        ctx: &egui::Context,
        to: T,
        read: impl FnOnce() -> Result<Attachment, String> + Send + 'static,
    ) {
        self.jobs.push((to, spawn(waking(ctx, read))));
    }

    pub fn file(&mut self, ctx: &egui::Context, to: T, path: PathBuf) {
        self.start(ctx, to, move || Attachment::open(&path));
    }

    pub fn image(&mut self, ctx: &egui::Context, to: T, image: Arc<egui::ColorImage>) {
        self.start(ctx, to, move || {
            let [w, h] = image.resolution();
            let rgba = image.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            Attachment::pasted(w as u32, h as u32, rgba)
        });
    }

    pub fn any(&self, to: T) -> bool {
        self.jobs.iter().any(|j| j.0 == to)
    }

    /// The ones read by now, in the order they were added.
    pub fn done(&mut self) -> Vec<(T, Result<Attachment, String>)> {
        let ready = self.jobs.iter().take_while(|j| j.1.is_finished()).count();
        let done = self.jobs.drain(..ready);
        done.map(|(to, job)| (to, job.join().unwrap_or_else(|_| Err("Couldn't read the attachment".into())))).collect()
    }
}

/// `work`, then a new frame of the window that asks.
fn waking<R, F: FnOnce() -> R>(ctx: &egui::Context, work: F) -> impl FnOnce() -> R + use<R, F> {
    struct Wake(egui::Context, egui::ViewportId);
    impl Drop for Wake {
        fn drop(&mut self) {
            // The job's thread ends a moment after this.
            self.0.request_repaint_after_for(std::time::Duration::from_millis(10), self.1);
        }
    }
    let wake = Wake(ctx.clone(), ctx.viewport_id());
    move || {
        let _wake = wake;
        work()
    }
}

/// How big thumbnails are read (the preview under the pointer is up to half of it, in points).
const THUMB: u32 = 800;

enum Thumb {
    Loading(Job<Option<egui::ColorImage>>),
    Ready(egui::TextureHandle),
    Failed,
}

/// Images as textures, by the address of their data (held, so that it stays theirs).
#[derive(Default)]
pub struct Thumbs(HashMap<usize, (Arc<[u8]>, Thumb)>);

impl Thumbs {
    /// Forgets images nothing else has any more.
    pub fn tidy(&mut self) {
        self.0.retain(|_, (data, _)| Arc::strong_count(data) > 1);
    }

    fn get(&mut self, ctx: &egui::Context, data: &Arc<[u8]>) -> Option<&egui::TextureHandle> {
        let (_, thumb) = self.0.entry(data.as_ptr() as usize).or_insert_with(|| {
            let copy = data.clone();
            let read = move || {
                let (size, rgba) = thumbnail(&copy, THUMB)?;
                Some(egui::ColorImage::from_rgba_unmultiplied(size, &rgba))
            };
            (data.clone(), Thumb::Loading(spawn(waking(ctx, read))))
        });
        if matches!(thumb, Thumb::Loading(job) if job.is_finished())
            && let Thumb::Loading(job) = std::mem::replace(thumb, Thumb::Failed)
            && let Ok(Some(image)) = job.join()
        {
            let options = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
            *thumb = Thumb::Ready(ctx.load_texture("chat image", image, options));
        }
        match thumb {
            Thumb::Ready(t) => Some(t),
            _ => None,
        }
    }
}

const GAP: f32 = 6.0;

/// The attachments next to each other, in rows. `image`: how high images are. With
/// `remove` they have a × (returned: the one clicked), else they stand at the right.
pub fn show(ui: &mut Ui, all: &[Attachment], thumbs: &mut Thumbs, image: f32, remove: bool) -> Option<usize> {
    let width = ui.available_width();
    let font = egui::FontId::proportional(13.0);
    let close = if remove { 20.0 } else { 0.0 };
    // Their sizes, then their places.
    let size = |a: &Attachment, thumbs: &mut Thumbs| match &a.content {
        Content::Image { data, .. } => {
            let aspect = thumbs.get(ui.ctx(), data).map_or(1.0, |t| t.aspect_ratio());
            vec2((image * aspect).clamp(image * 0.6, image * 2.2).min(width), image)
        }
        Content::File(_) => {
            let g = ui.painter().layout_no_wrap(a.name.clone(), font.clone(), Color32::PLACEHOLDER);
            vec2((g.size().x + 1.0).min(180.0) + 34.0 + close, 28.0)
        }
    };
    let sizes: Vec<egui::Vec2> = all.iter().map(|a| size(a, thumbs)).collect();
    let mut rows: Vec<(std::ops::Range<usize>, egui::Vec2)> = Vec::new();
    for (i, s) in sizes.iter().enumerate() {
        match rows.last_mut() {
            Some((range, row)) if row.x + GAP + s.x <= width => {
                range.end = i + 1;
                *row = vec2(row.x + GAP + s.x, row.y.max(s.y));
            }
            _ => rows.push((i..i + 1, *s)),
        }
    }
    let mut removed = None;
    ui.spacing_mut().item_spacing.y = GAP;
    for (range, row) in rows {
        let (area, _) = ui.allocate_exact_size(vec2(width, row.y), Sense::hover());
        let mut x = if remove { area.left() } else { area.right() - row.x };
        for i in range {
            let rect = Rect::from_min_size(pos2(x, area.center().y - sizes[i].y / 2.0), sizes[i]);
            x += sizes[i].x + GAP;
            if chip(ui, rect, i, &all[i], thumbs, remove) {
                removed = Some(i);
            }
        }
    }
    removed
}

/// One attachment; true when its × was clicked.
fn chip(ui: &mut Ui, rect: Rect, i: usize, a: &Attachment, thumbs: &mut Thumbs, remove: bool) -> bool {
    let id = ui.scope_id().with(("attachment", i));
    let r = ui.interact(rect, id, Sense::hover());
    let fill = ui.visuals().widgets.inactive.weak_bg_fill;
    let (dim, color) = (theme::text_dim(), ui.visuals().widgets.inactive.text_color());
    let mut close = Rect::from_center_size(pos2(rect.right() - 13.0, rect.center().y), vec2(16.0, 16.0));
    match &a.content {
        Content::Image { data, .. } => {
            close = Rect::from_center_size(rect.right_top() + vec2(-10.0, 10.0), vec2(16.0, 16.0));
            ui.painter().rect_filled(rect, 6.0, fill);
            if let Some(t) = thumbs.get(ui.ctx(), data) {
                // Fills the chip, cut off at the longer sides.
                let part = vec2(
                    (rect.aspect_ratio() / t.aspect_ratio()).min(1.0),
                    (t.aspect_ratio() / rect.aspect_ratio()).min(1.0),
                );
                let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
                let shape = egui::epaint::RectShape::filled(rect, 6.0, Color32::WHITE).with_texture(t.id(), uv);
                ui.painter().add(shape);
                let (id, size) = (t.id(), t.resolution_vec2());
                let size = size * (THUMB as f32 / 2.0 / size.max_elem()).min(1.0);
                r.on_hover_ui(|ui| {
                    ui.image((id, size));
                    ui.label(&a.name);
                });
            } else {
                let at = Rect::from_center_size(rect.center(), vec2(18.0, 18.0));
                icons::paint(ui.painter(), at, Icon::Image, dim);
                r.on_hover_text(&a.name);
            }
            let stroke = egui::Stroke::new(1.0, theme::border());
            ui.painter().rect_stroke(rect, 6.0, stroke, egui::StrokeKind::Inside);
        }
        Content::File(uri) => {
            ui.painter().rect_filled(rect, 6.0, fill);
            let at = Rect::from_center_size(pos2(rect.left() + 15.0, rect.center().y), vec2(16.0, 16.0));
            icons::paint(ui.painter(), at, Icon::File, dim);
            let room = rect.right() - (rect.left() + 27.0) - if remove { 24.0 } else { 6.0 };
            let g = crate::chat_ui::one_line(ui, &a.name, egui::FontId::proportional(13.0), color, room);
            ui.painter().galley(pos2(rect.left() + 27.0, rect.center().y - g.size().y / 2.0), g, color);
            r.on_hover_text(uri);
        }
    }
    if !remove {
        return false;
    }
    let c = ui.interact(close, id.with("remove"), Sense::click());
    ui.painter().circle_filled(close.center(), 8.0, if c.hovered() { theme::accent() } else { theme::panel() });
    let x = close.shrink(5.0);
    let stroke = egui::Stroke::new(1.2, if c.hovered() { Color32::WHITE } else { color });
    ui.painter().line_segment([x.left_top(), x.right_bottom()], stroke);
    ui.painter().line_segment([x.right_top(), x.left_bottom()], stroke);
    c.on_hover_text("Remove").clicked()
}
