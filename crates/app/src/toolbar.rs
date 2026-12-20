//! Floating tool bars over the canvases (like Blender's): a vertical strip of icon
//! buttons in rounded groups at the top left, an optional header with the tool's
//! options next to it, view buttons (layers, grid, fit) at the bottom left and the usage
//! hint next to them.
//!
//! They are drawn in the canvas' layer after the canvas, so they win egui's hit test:
//! clicks and drags on them never reach the canvas, and the canvas isn't hovered
//! underneath them.

use egui::{
    Align, Color32, CornerRadius, Id, Layout, Popup, PopupCloseBehavior, Pos2, Rect, RectAlign, RichText, Sense,
    Stroke, Ui, UiBuilder, vec2,
};
use model::Coord;
use render::Scene;
use render::gpu::Background;
use view::LayerEntry;
use view::drawing::Draw;

use crate::icons::{self, Icon};
use crate::keymap::{Action, Keymap};
use crate::theme;
use crate::units::{self, GridKind, Unit};

/// Button size (points): a 24 pt icon 4 pt inside its fill, which is 1 pt inside the
/// button (so neighbours' fills don't touch): the side bars' buttons' look.
const BUTTON: f32 = 34.0;
/// Padding of a group around its buttons.
const PAD: f32 = 3.0;
/// Distance from the canvas edges.
const INSET: f32 = 8.0;
/// Gap between groups.
const GAP: f32 = 6.0;
const RADIUS: u8 = 8;
const SHADOW: egui::Shadow = egui::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(70) };

/// A tool button.
pub struct ToolButton<T> {
    pub tool: T,
    pub icon: Icon,
    pub name: &'static str,
    /// What the tool does (tooltip).
    pub about: &'static str,
    /// Shortcut shown in the tooltip.
    pub action: Option<Action>,
    /// A button for several tools (the drawing tools, labels and flags): it shows the one picked last (the
    /// first at first) and selects it on a click; hovering it opens these tools in a
    /// column beside it. Its own fields stand for the group and aren't shown.
    pub flyout: Vec<ToolButton<T>>,
}

impl<T> ToolButton<T> {
    /// A button for one tool.
    pub fn new(tool: T, icon: Icon, name: &'static str, about: &'static str, action: Option<Action>) -> Self {
        ToolButton { tool, icon, name, about, action, flyout: Vec::new() }
    }
}

/// The drawing tools as one flyout button: `tool` makes each editor's tool, `actions`
/// are the shortcuts of line, rectangle, circle, arc and polygon, `line` says what lines
/// are for in this editor.
pub fn draw_tools<T: Copy>(tool: impl Fn(Draw) -> T, actions: [Action; 5], line: &'static str) -> ToolButton<T> {
    let about = |d: Draw| match d {
        Draw::Line => line,
        Draw::Rect => "Draw rectangles: click two corners.",
        Draw::Circle => "Draw circles: click the centre, then a point on the circle.",
        Draw::Arc => "Draw arcs: centre, start, end (/ the other way round).",
        Draw::Polygon => "Draw polygons: click the corners, close on the first or last.",
    };
    let icon = |d: Draw| match d {
        Draw::Line => Icon::Line,
        Draw::Rect => Icon::Rect,
        Draw::Circle => Icon::Circle,
        Draw::Arc => Icon::Arc,
        Draw::Polygon => Icon::Polygon,
    };
    let flyout =
        Draw::ALL.iter().zip(actions).map(|(&d, a)| ToolButton::new(tool(d), icon(d), d.label(), about(d), Some(a)));
    group("Draw", flyout.collect())
}

/// One flyout button for `tools`, showing the first until another is picked.
pub fn group<T: Copy>(name: &'static str, tools: Vec<ToolButton<T>>) -> ToolButton<T> {
    let (tool, icon) = (tools[0].tool, tools[0].icon);
    ToolButton { flyout: tools, ..ToolButton::new(tool, icon, name, "", None) }
}

/// The vertical tool strip at the top left of `canvas`. Returns the clicked tool and
/// the strip's right edge.
pub fn strip<T: Copy + PartialEq>(
    ui: &mut Ui,
    canvas: Rect,
    id: Id,
    groups: &[&[ToolButton<T>]],
    current: T,
    keymap: &Keymap,
) -> (Option<T>, f32) {
    let mut chosen = None;
    let mut top = canvas.top() + INSET;
    let left = canvas.left() + INSET;
    let painter = ui.painter_at(canvas);
    for (g, group) in groups.iter().enumerate() {
        if group.is_empty() {
            continue;
        }
        let n = group.len() as f32;
        let rect = Rect::from_min_size(Pos2::new(left, top), vec2(BUTTON + 2.0 * PAD, n * BUTTON + 2.0 * PAD));
        // Background: catches clicks between the buttons.
        ui.interact(rect, id.with(("group", g)), Sense::click_and_drag());
        paint_block(&painter, rect);
        for (i, b) in group.iter().enumerate() {
            let r = Rect::from_min_size(rect.min + vec2(PAD, PAD + i as f32 * BUTTON), vec2(BUTTON, BUTTON));
            if !b.flyout.is_empty() {
                if let Some(t) = flyout(ui, &painter, r, id.with((g, i)), &b.flyout, current, keymap) {
                    chosen = Some(t);
                }
                continue;
            }
            let response = icon_button(ui, &painter, r, id.with((g, i)), b.icon, b.tool == current);
            // Tooltip to the right, like Blender's (not over the buttons below).
            let mut tip = egui::Tooltip::for_enabled(&response);
            tip.popup = tip.popup.align(RectAlign::RIGHT_START).gap(GAP + PAD);
            tip.show(|ui| tooltip(ui, b.name, b.about, b.action, keymap));
            if response.clicked() {
                chosen = Some(b.tool);
            }
        }
        top = rect.bottom() + GAP;
    }
    (chosen, left + BUTTON + 2.0 * PAD)
}

/// A button standing for the tools of `tools` at `r` (see [`ToolButton::flyout`]), and
/// their column beside it while it's hovered. Returns the tool clicked.
fn flyout<T: Copy + PartialEq>(
    ui: &Ui,
    painter: &egui::Painter,
    r: Rect,
    id: Id,
    tools: &[ToolButton<T>],
    current: T,
    keymap: &Keymap,
) -> Option<T> {
    let mut chosen = None;
    // The tool it shows: the active one if it's here, else the one picked last.
    let picked = id.with("picked");
    let mut pick: usize = ui.data(|d| d.get_temp(picked)).unwrap_or(0).min(tools.len() - 1);
    if let Some(k) = tools.iter().position(|t| t.tool == current) {
        pick = k;
    }
    let shown = &tools[pick];
    let active = shown.tool == current;
    let response = icon_button(ui, painter, r, id, shown.icon, active);
    // The arrow in the corner: more tools behind it.
    let color = if active { Color32::WHITE } else { ui.visuals().text_color() };
    let (x, y) = (r.right() - 4.0, r.bottom() - 4.0);
    painter.add(egui::Shape::convex_polygon(
        vec![Pos2::new(x, y - 5.0), Pos2::new(x, y), Pos2::new(x - 5.0, y)],
        color,
        Stroke::NONE,
    ));
    if response.clicked() {
        chosen = Some(shown.tool);
    }

    // The column stays open while the pointer is on the button, the column or the gap
    // between them (not on the buttons below in the strip).
    let column_key = id.with("column");
    let last: Option<Rect> = ui.data(|d| d.get_temp(column_key));
    let pointer = ui.ctx().pointer_hover_pos();
    let over_column = last.is_some_and(|column| {
        let gap = Rect::from_min_max(r.right_top(), Pos2::new(column.left(), r.bottom()));
        pointer.is_some_and(|p| column.contains(p) || gap.contains(p))
    });
    if !(response.hovered() || over_column) {
        ui.data_mut(|d| {
            d.remove::<Rect>(column_key);
            d.insert_temp(picked, pick);
        });
        return chosen;
    }
    let pos = Pos2::new(r.right() + PAD + GAP, r.top() - PAD);
    let size = vec2(BUTTON + 2.0 * PAD, tools.len() as f32 * BUTTON + 2.0 * PAD);
    let mut column = Some(Rect::from_min_size(pos, size));
    egui::Area::new(id.with("area")).order(egui::Order::Foreground).fixed_pos(pos).show(ui.ctx(), |ui| {
        let (rect, _) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter().clone();
        paint_block(&painter, rect);
        for (k, t) in tools.iter().enumerate() {
            let b = Rect::from_min_size(rect.min + vec2(PAD, PAD + k as f32 * BUTTON), vec2(BUTTON, BUTTON));
            let response = icon_button(ui, &painter, b, id.with(("tool", k)), t.icon, t.tool == current);
            // To the right, like the strip's.
            let mut tip = egui::Tooltip::for_enabled(&response);
            tip.popup = tip.popup.align(RectAlign::RIGHT_START).gap(GAP + PAD);
            tip.show(|ui| tooltip(ui, t.name, t.about, t.action, keymap));
            if response.clicked() {
                chosen = Some(t.tool);
                pick = k;
                // Closed until the pointer comes back to the button.
                column = None;
            }
        }
    });
    ui.data_mut(|d| {
        d.insert_temp(picked, pick);
        match column {
            Some(column) => {
                d.insert_temp(column_key, column);
            }
            None => d.remove::<Rect>(column_key),
        }
    });
    chosen
}

/// A square icon button: accent fill when `active`, highlighted on hover.
fn icon_button(ui: &Ui, painter: &egui::Painter, r: Rect, id: Id, icon: Icon, active: bool) -> egui::Response {
    let response = ui.interact(r, id, Sense::click_and_drag());
    let v = ui.visuals();
    let (fill, color) = if active {
        (theme::accent(), Color32::WHITE)
    } else if response.hovered() {
        (v.widgets.hovered.weak_bg_fill, v.strong_text_color())
    } else {
        (Color32::TRANSPARENT, v.text_color())
    };
    painter.rect_filled(r.shrink(1.0), CornerRadius::same(6), fill);
    icons::paint(painter, r.shrink(5.0), icon, color);
    response
}

fn tooltip(ui: &mut Ui, name: &str, about: &str, action: Option<Action>, keymap: &Keymap) {
    ui.set_max_width(280.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(name).strong());
        if let Some(action) = action {
            let keys = keymap.menu_text(ui.ctx(), action);
            if !keys.is_empty() {
                ui.label(RichText::new(keys).color(theme::text_dim()));
            }
        }
    });
    ui.label(about);
}

/// Background of a floating block: panel colour, a soft shadow and a faint outline so it
/// stands out against any canvas.
fn paint_block(painter: &egui::Painter, rect: Rect) {
    painter.add(SHADOW.as_shape(rect, CornerRadius::same(RADIUS)));
    painter.rect(rect, RADIUS, theme::panel(), Stroke::new(1.0, theme::border()), egui::StrokeKind::Inside);
}

/// A floating header at the top of `canvas`, starting at `left`, holding `add` (combo
/// boxes, labels). Its height matches a tool button group.
pub fn header<R>(ui: &mut Ui, canvas: Rect, left: f32, id: Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    // The size is only known after the contents: block clicks on last frame's rect.
    let last: Option<Rect> = ui.data(|d| d.get_temp(id));
    if let Some(r) = last {
        ui.interact(r, id.with("bg"), Sense::click_and_drag());
    }
    let max = Rect::from_min_max(Pos2::new(left + GAP, canvas.top() + INSET), canvas.max - vec2(INSET, INSET));
    let mut child = ui.new_child(UiBuilder::new().max_rect(max).layout(Layout::left_to_right(Align::Min)));
    child.set_clip_rect(canvas.intersect(ui.clip_rect()));
    let frame = egui::Frame::NONE
        .fill(theme::panel())
        .stroke(Stroke::new(1.0, theme::border()))
        .shadow(SHADOW)
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(10, 0));
    let shown = frame.show(&mut child, |ui| {
        let height = BUTTON + 2.0 * PAD - 2.0;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), height), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_height(height);
            add(ui)
        })
        .inner
    });
    let rect = shown.response.rect;
    if last != Some(rect) {
        ui.data_mut(|d| d.insert_temp(id, rect));
        ui.ctx().request_repaint();
    }
    shown.inner
}

/// Width of the view buttons block at the bottom left.
const VIEW_BUTTONS_WIDTH: f32 = 3.0 * BUTTON + 2.0 * PAD;

/// What a popup shows.
type Content<'a> = Box<dyn FnOnce(&mut Ui) + 'a>;

/// A button of [`view_row`].
pub struct ViewButton<'a> {
    pub icon: Icon,
    pub name: &'static str,
    pub about: &'static str,
    pub action: Option<Action>,
    /// What it opens in a popup (else it is clicked).
    pub popup: Option<Content<'a>>,
}

/// The view buttons at the bottom left of `canvas`: the layer and grid buttons open
/// `layers` and `grid` in popups, fit view is returned as clicked.
pub fn view_buttons(
    ui: &mut Ui,
    canvas: Rect,
    id: Id,
    keymap: &Keymap,
    layers: impl FnOnce(&mut Ui),
    grid: impl FnOnce(&mut Ui),
) -> bool {
    let popup = |icon, name, about, content| ViewButton { icon, name, about, action: None, popup: Some(content) };
    let buttons = vec![
        popup(Icon::Layers, "Layers", "Show or hide layers.", Box::new(layers) as Content),
        popup(Icon::Grid, "Grid", "Grid size, units and visibility.", Box::new(grid)),
        fit_button(),
    ];
    view_row(ui, canvas, id, keymap, buttons) == Some(2)
}

pub fn fit_button<'a>() -> ViewButton<'a> {
    ViewButton {
        icon: Icon::Fit,
        name: "Fit view",
        about: "Zoom to show everything.",
        action: Some(Action::FitView),
        popup: None,
    }
}

/// A row of buttons at the bottom left of `canvas`. Returns the one clicked.
pub fn view_row(ui: &mut Ui, canvas: Rect, id: Id, keymap: &Keymap, buttons: Vec<ViewButton>) -> Option<usize> {
    let size = vec2(buttons.len() as f32 * BUTTON + 2.0 * PAD, BUTTON + 2.0 * PAD);
    let rect = Rect::from_min_size(Pos2::new(canvas.left() + INSET, canvas.bottom() - INSET - size.y), size);
    if canvas.width() < size.x + 2.0 * INSET || canvas.height() < 3.0 * size.y {
        return None;
    }
    ui.interact(rect, id.with("bg"), Sense::click_and_drag());
    let painter = ui.painter_at(canvas);
    paint_block(&painter, rect);
    let mut chosen = None;
    for (i, b) in buttons.into_iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(PAD + i as f32 * BUTTON, PAD), vec2(BUTTON, BUTTON));
        let bid = id.with(b.name);
        let was_open = b.popup.is_some() && Popup::is_id_open(ui.ctx(), bid.with("popup"));
        // Clicks toggle the popup this frame; show the state it will have.
        let clicked = b.popup.is_some() && ui.ctx().read_response(bid).is_some_and(|r| r.clicked());
        let response = icon_button(ui, &painter, r, bid, b.icon, was_open != clicked);
        if !was_open {
            let mut tip = egui::Tooltip::for_enabled(&response);
            tip.popup = tip.popup.align(RectAlign::TOP_START).gap(GAP + PAD);
            tip.show(|ui| tooltip(ui, b.name, b.about, b.action, keymap));
        }
        match b.popup {
            Some(content) => {
                Popup::menu(&response)
                    .id(bid.with("popup"))
                    .align(RectAlign::TOP_START)
                    .gap(GAP + PAD)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                    .show(|ui| {
                        ui.set_min_width(180.0);
                        ui.set_max_width(220.0);
                        content(ui)
                    });
            }
            None if response.clicked() => chosen = Some(i),
            None => {}
        }
    }
    chosen
}

/// Layer menu: a checkbox per layer with its colour, groups separated, and buttons to
/// show or hide all.
pub fn layer_menu(ui: &mut Ui, scene: &mut Scene, entries: &[LayerEntry]) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Layers").strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // The app's own button look: a menu draws its buttons without a background.
            *ui.style_mut() = (*ui.ctx().global_style()).clone();
            for (label, visible) in [("None", false), ("All", true)] {
                if ui.button(label).clicked() {
                    for e in entries {
                        scene.layer_mut(e.layer).visible = visible;
                    }
                }
            }
        });
    });
    ui.separator();
    let mut group = entries.first().map_or(0, |e| e.group);
    for e in entries {
        if e.group != group {
            group = e.group;
            ui.separator();
        }
        let layer = scene.layer_mut(e.layer);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.checkbox(&mut layer.visible, "");
            let (r, swatch) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::click());
            if let Some(c) = e.color {
                let [red, g, b, _] = c.0;
                let color = Color32::from_rgb(red, g, b);
                let color = if layer.visible { color } else { color.gamma_multiply(0.35) };
                ui.painter().rect_filled(r, 3.0, color);
            }
            let text = RichText::new(&layer.name);
            let text = if layer.visible { text } else { text.color(theme::text_dim()) };
            let name = ui.add(egui::Label::new(text).sense(Sense::click()).selectable(false));
            if swatch.clicked() || name.clicked() {
                layer.visible = !layer.visible;
            }
        });
    }
}

/// Grid menu: grid size (presets for `kind` or any value), the fine grid (Shift),
/// snapping and visibility. The display unit is in the status bar.
pub fn grid_menu(
    ui: &mut Ui,
    grid: &mut Coord,
    fine: &mut Coord,
    snap: &mut bool,
    background: &mut Background,
    kind: GridKind,
) {
    let mut set = |grid: &mut Coord, g: Coord| {
        *grid = g;
        background.grid = Unit::Mm.value(g) as f32;
    };
    let dim = |ui: &mut Ui, text: &str| ui.label(RichText::new(text).color(theme::text_dim()));
    // A size field right-aligned in the menu.
    let field = |ui: &mut Ui, label: &str, value: Coord| {
        ui.horizontal(|ui| {
            dim(ui, label);
            // Main align Max: the value is right-aligned in its field (shown and edited).
            ui.with_layout(Layout::right_to_left(Align::Center).with_main_align(Align::Max), |ui| {
                // Menus use tight padding; the size field gets more room.
                ui.spacing_mut().button_padding = vec2(8.0, 3.0);
                ui.spacing_mut().interact_size.x = 84.0;
                // Menus draw widgets without a frame: give the field one.
                let v = &mut ui.visuals_mut().widgets;
                for w in [&mut v.inactive, &mut v.hovered, &mut v.active] {
                    w.weak_bg_fill = theme::panel_dark();
                    w.bg_stroke = Stroke::new(1.0, theme::border());
                }
                units::drag(ui, value, 1_000, 100_000_000).1
            })
            .inner
        })
        .inner
    };
    if let Some(g) = field(ui, "Grid size", *grid) {
        set(grid, g);
    }
    for g in kind.presets(units::unit()) {
        if ui.selectable_label(*grid == g, units::fmt(g)).clicked() {
            set(grid, g);
        }
    }
    ui.separator();
    let r = ui.scope(|ui| field(ui, "Fine grid", *fine));
    if let Some(g) = r.inner {
        *fine = g;
    }
    r.response.on_hover_text("Hold Shift to snap to the fine grid (Shift+Alt: to it only)");
    ui.separator();
    ui.checkbox(snap, "Snap to grid").on_hover_text("Off: place and move freely, to the nanometre (Alt still snaps)");
    ui.checkbox(&mut background.show_grid, "Show grid");
}

/// The pointer's position (`cursor` in mm; `None`: the pointer is elsewhere), or while
/// dragging the dragged object's or handle's (`dragged`), and the grid at the bottom
/// right of `canvas`, in the active unit. Not interactive.
pub fn canvas_readout(
    ui: &Ui,
    canvas: Rect,
    cursor: Option<[f64; 2]>,
    dragged: Option<model::Point>,
    grid: Coord,
    snap: bool,
) {
    let galley = |text: String, color: Color32| {
        egui::WidgetText::from(RichText::new(text).color(color)).into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        )
    };
    let dim = theme::text_dim();
    // While dragging: where the dragged object or handle is (snapped), brighter.
    let position = match dragged {
        Some(p) => {
            let mm = [p.x as f64 / 1e6, p.y as f64 / 1e6];
            Some(galley(units::unit().fmt_cursor(mm), ui.visuals().strong_text_color()))
        }
        None => cursor.map(|c| galley(units::unit().fmt_cursor(c), dim)),
    };
    let mut grid_text = vec![galley(format!("Grid {}", units::fmt(grid)), dim)];
    if !snap {
        grid_text.push(galley("no snap".into(), theme::warn()));
    }
    // Text, the gap between words, the separator's room.
    const WORD: f32 = 6.0;
    const SEP: f32 = 17.0;
    let words: f32 = grid_text.iter().map(|g| g.size().x).sum::<f32>() + WORD * (grid_text.len() - 1) as f32;
    let width = words + position.as_ref().map_or(0.0, |p| p.size().x + SEP);
    let height = grid_text[0].size().y;
    let size = vec2(width + 20.0, height + 10.0);
    // Clear of the view buttons at the bottom left.
    if canvas.width() < 2.0 * INSET + VIEW_BUTTONS_WIDTH + GAP + size.x {
        return;
    }
    // Centred on the view buttons' height.
    let center_y = canvas.bottom() - INSET - (BUTTON + 2.0 * PAD) / 2.0;
    let rect = Rect::from_min_size(Pos2::new(canvas.right() - INSET - size.x, center_y - size.y / 2.0), size);
    let painter = ui.painter_at(canvas);
    painter.rect_filled(rect, RADIUS, theme::panel().gamma_multiply(0.85));
    let mut x = rect.min.x + 10.0;
    let y = rect.min.y + 5.0;
    if let Some(p) = position {
        x += p.size().x;
        painter.galley(Pos2::new(x - p.size().x, y), p, dim);
        text_separator_at(&painter, x + SEP / 2.0, y, height);
        x += SEP;
    }
    for g in grid_text {
        let w = g.size().x;
        painter.galley(Pos2::new(x, y), g, dim);
        x += w + WORD;
    }
}

/// A short, faint `|` between texts on one line, at `x`, for text at `y` that is `height`
/// tall (the canvas readout, the status bar).
fn text_separator_at(painter: &egui::Painter, x: f32, y: f32, height: f32) {
    let x = x.round() + 0.5;
    painter.line_segment(
        [Pos2::new(x, y + 2.0), Pos2::new(x, y + height - 2.0)],
        Stroke::new(1.0, theme::text_dim().gamma_multiply(0.4)),
    );
}

/// [`text_separator_at`] as the next item of `ui`'s line.
pub fn text_separator(ui: &mut Ui) {
    let height = ui.text_style_height(&egui::TextStyle::Body);
    let (rect, _) = ui.allocate_exact_size(vec2(5.0, height), Sense::hover());
    text_separator_at(ui.painter(), rect.center().x, rect.min.y, height);
}
