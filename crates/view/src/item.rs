//! Editing one library item (a symbol or a footprint) on a canvas.
//!
//! * [`Elem`] identifies a pin, pad, graphic or text inside the item.
//! * [`edit_command`] turns generic [`Edit`]s into the commands on an item's elements
//!   (`editor_core::elements`); [`apply`] does the same to a copy of its content.
//! * [`ItemView`] draws the item with per-element hit testing and highlights.
//! * [`ItemTarget`] connects both to [`Interaction`](crate::Interaction): every change is an
//!   `update` command on the library document, so undo works as everywhere else.

use editor_core::Command;
use editor_core::clip::{Clip, ClipContent};
use model::*;
use render::{Color, Instance, Scene};
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};

use crate::draw::{Painter, mmf};
use crate::index::SpatialIndex;
use crate::interaction::{Edit, Target};
use crate::style::*;
use crate::view::LayerEntry;
use editor_core::DocCore;

/// The library item being edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Item {
    Symbol(Id),
    Footprint(Id),
}

impl Item {
    pub fn object_id(self) -> ObjectId {
        match self {
            Item::Symbol(id) => ObjectId::LibSymbol(id),
            Item::Footprint(id) => ObjectId::LibFootprint(id),
        }
    }
}

/// Which unit and variant of a part a preview shows. Indices out of range and unknown
/// variants fall back to the first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartPreview {
    pub unit: usize,
    pub variant: Option<Id>,
}

impl PartPreview {
    /// The unit index shown (0 when out of range).
    pub fn unit_index(&self, part: &Part) -> usize {
        if self.unit < part.units.len() { self.unit } else { 0 }
    }

    /// The variant shown: the chosen one if it still exists, else the first.
    pub fn variant<'a>(&self, part: &'a Part) -> Option<&'a PartVariant> {
        self.variant.and_then(|v| part.variant(v)).or(part.variants.first())
    }

    /// The symbol and footprint to show (`None`: missing from the library or unset).
    pub fn items(&self, lib: &Library, part: &Part) -> (Option<Item>, Option<Item>) {
        let symbol = part
            .units
            .get(self.unit_index(part))
            .map(|u| u.symbol)
            .filter(|&s| lib.symbols.contains(s))
            .map(Item::Symbol);
        let footprint =
            self.variant(part).and_then(|v| v.footprint).filter(|&f| lib.footprints.contains(f)).map(Item::Footprint);
        (symbol, footprint)
    }
}

pub use model::Elem;

/// Current content of the edited item.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Symbol(Symbol),
    Footprint(Footprint),
}

impl Content {
    pub fn get(project: &Project, item: Item) -> Option<Content> {
        match item {
            Item::Symbol(id) => project.library.symbols.get(id).cloned().map(Content::Symbol),
            Item::Footprint(id) => project.library.footprints.get(id).cloned().map(Content::Footprint),
        }
    }

    pub fn into_object(self) -> Object {
        match self {
            Content::Symbol(s) => Object::LibSymbol(s),
            Content::Footprint(f) => Object::LibFootprint(f),
        }
    }

    pub fn exists(&self, e: Elem) -> bool {
        match (self, e) {
            (Content::Symbol(s), Elem::Pin(id)) => s.pins.contains(id),
            (Content::Symbol(s), Elem::Graphic(i)) => s.graphics.contains(i),
            (Content::Symbol(s), Elem::Text(i)) => s.texts.contains(i),
            (Content::Footprint(f), Elem::Pad(id)) => f.pads.contains(id),
            (Content::Footprint(f), Elem::Graphic(i)) => f.graphics.contains(i),
            (Content::Footprint(f), Elem::Text(i)) => f.texts.contains(i),
            _ => false,
        }
    }

    /// The point that snaps to the grid when the element is dragged.
    pub fn anchor(&self, e: Elem) -> Option<Point> {
        match (self, e) {
            (Content::Symbol(s), Elem::Pin(id)) => s.pins.get(id).map(|p| p.pos),
            (Content::Symbol(s), Elem::Graphic(i)) => s.graphics.get(i).map(|g| shape_anchor(&g.shape)),
            (Content::Symbol(s), Elem::Text(i)) => s.texts.get(i).map(|t| t.text.pos),
            (Content::Footprint(f), Elem::Pad(id)) => f.pads.get(id).map(|p| p.pos),
            (Content::Footprint(f), Elem::Graphic(i)) => f.graphics.get(i).map(|g| shape_anchor(&g.shape)),
            (Content::Footprint(f), Elem::Text(i)) => f.texts.get(i).map(|t| t.text.pos),
            _ => None,
        }
    }

    /// Points the drawing tools snap to: pin ends, pad centres and graphic vertices.
    pub fn snap_points(&self) -> Vec<Point> {
        match self {
            Content::Symbol(s) => {
                s.pins.iter().map(|p| p.pos).chain(s.shapes().flat_map(crate::measure::shape_points)).collect()
            }
            Content::Footprint(f) => crate::measure::footprint_points(f).collect(),
        }
    }

    pub fn elements(&self) -> Vec<Elem> {
        match self {
            Content::Symbol(s) => s
                .pins
                .ids()
                .map(Elem::Pin)
                .chain(s.graphics.ids().map(Elem::Graphic))
                .chain(s.texts.ids().map(Elem::Text))
                .collect(),
            Content::Footprint(f) => f
                .pads
                .ids()
                .map(Elem::Pad)
                .chain(f.graphics.ids().map(Elem::Graphic))
                .chain(f.texts.ids().map(Elem::Text))
                .collect(),
        }
    }
}

pub fn shape_anchor(s: &Shape) -> Point {
    match s {
        Shape::Line { a, .. } | Shape::Rect { a, .. } => *a,
        Shape::Arc { center, .. } | Shape::Circle { center, .. } => *center,
        Shape::Polygon { points, .. } => points.first().copied().unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------------------
// Edits

fn edit_transform<I>(edit: &Edit<I>) -> Option<Transform> {
    match edit {
        Edit::Move { delta, .. } => Some(Transform::new(*delta, Angle::ZERO, false)),
        Edit::Rotate { center, angle, .. } => Some(Transform::new(*center - center.rotated(*angle), *angle, false)),
        Edit::Mirror { axis_x, .. } | Edit::Flip { axis_x, .. } => {
            Some(Transform::new(Point::new(2 * axis_x, 0), Angle::ZERO, true))
        }
        Edit::Delete { .. } => None,
        Edit::Carry(e) => edit_transform(e),
    }
}

fn edit_ids<I: Copy>(edit: &Edit<I>) -> &[I] {
    match edit {
        Edit::Move { ids, .. }
        | Edit::Rotate { ids, .. }
        | Edit::Mirror { ids, .. }
        | Edit::Flip { ids, .. }
        | Edit::Delete { ids } => ids,
        Edit::Carry(e) => edit_ids(e),
    }
}

/// Apply `edit` to a copy of an item's content (what [`edit_command`] does to the item).
pub fn apply(content: &mut Content, edit: &Edit<Elem>) -> Result<(), String> {
    use editor_core::elements;
    let ids = edit_ids(edit);
    match (content, edit_transform(edit)) {
        (Content::Symbol(s), Some(t)) => elements::transform_symbol(s, ids, &t),
        (Content::Footprint(f), Some(t)) => elements::transform_footprint(f, ids, &t),
        (Content::Symbol(s), None) => {
            elements::remove_from_symbol(s, ids);
            Ok(())
        }
        (Content::Footprint(f), None) => {
            elements::remove_from_footprint(f, ids);
            Ok(())
        }
    }
}

/// The command for `edit` on the elements of `item`.
pub fn edit_command(item: Item, edit: &Edit<Elem>) -> Command {
    let (item, elements) = (item.object_id(), edit_ids(edit).to_vec());
    match edit_transform(edit) {
        Some(transform) => Command::TransformElements { item, elements, transform },
        None => Command::DeleteElements { item, elements },
    }
}

/// Modify an item through an `update` command (grouped for drags).
pub fn update_item<R>(
    doc: &mut DocCore,
    item: Item,
    group: Option<u64>,
    f: impl FnOnce(&mut Content) -> Result<R, String>,
) -> Result<R, String> {
    let mut content = Content::get(doc.project(), item).ok_or("the item no longer exists")?;
    let result = f(&mut content)?;
    doc.execute_grouped(Command::Update { objects: vec![content.into_object()] }, group).map_err(|e| e.to_string())?;
    Ok(result)
}

// ---------------------------------------------------------------------------------------
// Clipboard

/// A clip of elements of an item, held by `anchor`. `None` if none of them exist.
pub fn copy_elems(content: &Content, elems: &[Elem], anchor: Point) -> Option<Clip> {
    let mut elems = elems.to_vec();
    elems.sort();
    elems.dedup();
    let clip = match content {
        Content::Symbol(s) => ClipContent::Symbol {
            // In the symbol's order, so pasted pins are numbered in it.
            pins: s.pins.iter().filter(|p| elems.binary_search(&Elem::Pin(p.id)).is_ok()).cloned().collect(),
            graphics: s
                .graphics
                .iter()
                .filter(|g| elems.binary_search(&Elem::Graphic(g.id)).is_ok())
                .cloned()
                .collect(),
            texts: s.texts.iter().filter(|t| elems.binary_search(&Elem::Text(t.id)).is_ok()).cloned().collect(),
        },
        Content::Footprint(f) => ClipContent::Footprint {
            pads: f.pads.iter().filter(|p| elems.binary_search(&Elem::Pad(p.id)).is_ok()).cloned().collect(),
            graphics: f
                .graphics
                .iter()
                .filter(|g| elems.binary_search(&Elem::Graphic(g.id)).is_ok())
                .cloned()
                .collect(),
            texts: f.texts.iter().filter(|t| elems.binary_search(&Elem::Text(t.id)).is_ok()).cloned().collect(),
        },
    };
    (!clip.is_empty()).then(|| Clip::new(anchor, clip))
}

/// Add a clip's elements to the item, moved so the clip's anchor lands on `at`. Pins get
/// the next free names ([`Symbol::unique_pin_name`]), pads the next free numbers. Returns the new elements; an error if
/// the clip is of another kind.
pub fn paste_elems(content: &mut Content, clip: &Clip, at: Point) -> Result<Vec<Elem>, String> {
    let mut added = Vec::new();
    match (&mut *content, &clip.content) {
        (Content::Symbol(s), ClipContent::Symbol { pins, graphics, texts }) => {
            for pin in pins {
                let mut pin = pin.clone();
                pin.id = Id::new();
                pin.name = s.unique_pin_name(&pin.name);
                added.push(Elem::Pin(pin.id));
                s.pins.insert(pin);
            }
            // Copies are elements of their own.
            for g in graphics {
                let g = model::SymbolGraphic { id: Id::new(), ..g.clone() };
                added.push(Elem::Graphic(g.id));
                s.graphics.insert(g);
            }
            for t in texts {
                let t = model::SymbolText { id: Id::new(), ..t.clone() };
                added.push(Elem::Text(t.id));
                s.texts.insert(t);
            }
        }
        (Content::Footprint(f), ClipContent::Footprint { pads, graphics, texts }) => {
            for pad in pads {
                let mut pad = pad.clone();
                pad.id = Id::new();
                pad.name = next_number(f.pads.iter().map(|p| p.name.as_str()));
                added.push(Elem::Pad(pad.id));
                f.pads.insert(pad);
            }
            // Copies are elements of their own.
            for g in graphics {
                let g = FootprintGraphic { id: Id::new(), ..g.clone() };
                added.push(Elem::Graphic(g.id));
                f.graphics.insert(g);
            }
            for t in texts {
                let t = FootprintText { id: Id::new(), ..t.clone() };
                added.push(Elem::Text(t.id));
                f.texts.insert(t);
            }
        }
        (Content::Symbol(_), other) => {
            return Err(format!("The clipboard holds {}, not symbol pins", other.describe()));
        }
        (Content::Footprint(_), other) => {
            return Err(format!("The clipboard holds {}, not footprint pads", other.describe()));
        }
    }
    let delta = at - clip.anchor;
    if delta != Point::ZERO {
        apply(content, &Edit::Move { ids: added.clone(), delta })?;
    }
    Ok(added)
}

/// Next free numeric name ("1", "2", …) given existing names.
pub fn next_number<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let max = names.filter_map(|n| n.trim().parse::<u64>().ok()).max().unwrap_or(0);
    (max + 1).to_string()
}

// ---------------------------------------------------------------------------------------
// Drawing

type RLayer = render::LayerId;

/// Render layers (one fixed set for symbols and footprints; unused ones stay empty).
struct Layers {
    courtyard: RLayer,
    fab: RLayer,
    body_fill: RLayer,
    body: RLayer,
    silk: RLayer,
    mask: RLayer,
    copper: RLayer,
    paste: RLayer,
    holes: RLayer,
    pins: RLayer,
    names: RLayer,
    text: RLayer,
    origin: RLayer,
    preview: RLayer,
    hover: RLayer,
    selection: RLayer,
    /// The design rules' solder mask and paste margins, for pads without their own (the
    /// project's for the Project Library, the defaults elsewhere).
    rules: DesignRules,
}

/// A not-yet-placed element shown under the cursor by a creation tool.
#[derive(Clone, Debug)]
pub enum Ghost {
    Pin(Pin),
    Pad(Pad),
    Shape(Shape),
    Text(Text),
}

fn elem_key(e: Elem) -> u64 {
    let mut h = FxHasher::default();
    e.hash(&mut h);
    h.finish() & !(3 << 62)
}

fn overlay_key(e: Elem, hover: bool) -> u64 {
    elem_key(e) | if hover { 2 << 62 } else { 1 << 62 }
}

const ORIGIN_KEY: u64 = 3 << 62;
const PREVIEW_KEY: u64 = (3 << 62) | 1;
const TEXT_EDIT_KEY: u64 = (3 << 62) | 2;

pub fn footprint_layer_color(style: &crate::style::Style, layer: FootprintLayer) -> Color {
    style.board_layer_color(LayerId::for_footprint(layer, Side::Top))
}

/// Draws one symbol or footprint and answers hit tests on its elements.
pub struct ItemView {
    pub scene: Scene,
    layers: Layers,
    item: Option<Item>,
    content: Option<Content>,
    index: SpatialIndex<Elem>,
    /// The settings its colours come from ([`ItemView::set_styles`]), and what the item
    /// shown is drawn in by them: a symbol in the schematic editor's style, a footprint
    /// in the PCB editor's.
    styles: crate::style::Styles,
    style: crate::style::Style,
    /// Document revision and style drawn (`None`: needs drawing).
    drawn: Option<(u64, crate::style::Style)>,
    selection: Vec<Elem>,
    hover: Option<Elem>,
    /// The text being edited in place, as drawn.
    edit: Option<(crate::text_edit::EditGeometry, Color)>,
    /// That text's element, drawn without its text.
    editing: Option<Elem>,
}

impl Default for ItemView {
    fn default() -> Self {
        Self::new()
    }
}

impl ItemView {
    pub fn new() -> Self {
        let mut scene = Scene::new();
        let layers = Layers {
            courtyard: scene.add_layer("Courtyard"),
            fab: scene.add_layer("Fabrication"),
            body_fill: scene.add_layer("Body fill"),
            body: scene.add_layer("Body"),
            silk: scene.add_layer("Silkscreen"),
            mask: scene.add_layer("Solder mask"),
            copper: scene.add_layer("Pads"),
            paste: scene.add_layer("Paste"),
            holes: scene.add_layer("Holes"),
            pins: scene.add_layer("Pins"),
            names: scene.add_layer("Pin and pad names"),
            text: scene.add_layer("Text"),
            origin: scene.add_layer("Origin"),
            preview: scene.add_layer("Preview"),
            hover: scene.add_layer("Hover"),
            selection: scene.add_layer("Selection"),
            rules: DesignRules::default(),
        };
        ItemView {
            scene,
            layers,
            item: None,
            content: None,
            index: SpatialIndex::default(),
            styles: Default::default(),
            style: Default::default(),
            drawn: None,
            selection: Vec::new(),
            hover: None,
            edit: None,
            editing: None,
        }
    }

    pub fn item(&self) -> Option<Item> {
        self.item
    }

    /// The editor whose theme it draws in: a symbol the schematic's, a footprint the
    /// PCB's.
    pub fn editor(&self) -> crate::style::Editor {
        match self.item {
            Some(Item::Footprint(_)) => crate::style::Editor::Pcb,
            _ => crate::style::Editor::Schematic,
        }
    }

    pub fn content(&self) -> Option<&Content> {
        self.content.as_ref()
    }

    /// Switch to another item (or none).
    pub fn show(&mut self, item: Option<Item>) {
        if item != self.item {
            self.item = item;
            self.drawn = None;
            self.selection.clear();
            self.hover = None;
        }
    }

    /// The layers of the shown item for the layer menu, with their colours.
    pub fn layer_menu(&self) -> Vec<LayerEntry> {
        let (l, p) = (&self.layers, self.style.pal());
        let e = |layer, color, group| LayerEntry { layer, color, group };
        match self.item {
            None => Vec::new(),
            Some(Item::Symbol(_)) => vec![
                e(l.body_fill, Some(p.sch_body_fill), 0),
                e(l.body, Some(p.sch_body), 0),
                e(l.pins, Some(p.sch_pin), 0),
                e(l.names, Some(p.sch_pin_text), 0),
                e(l.text, Some(p.sch_text), 0),
                e(l.origin, Some(p.origin), 1),
            ],
            Some(Item::Footprint(_)) => vec![
                e(l.copper, Some(footprint_layer_color(&self.style, FootprintLayer::Copper)), 0),
                e(l.mask, Some(footprint_layer_color(&self.style, FootprintLayer::SolderMask)), 0),
                e(l.paste, Some(footprint_layer_color(&self.style, FootprintLayer::SolderPaste)), 0),
                e(l.holes, None, 0),
                e(l.names, None, 0),
                e(l.silk, Some(footprint_layer_color(&self.style, FootprintLayer::Silkscreen)), 1),
                e(l.fab, Some(footprint_layer_color(&self.style, FootprintLayer::Fabrication)), 1),
                e(l.courtyard, Some(footprint_layer_color(&self.style, FootprintLayer::Courtyard)), 1),
                e(l.text, None, 1),
                e(l.origin, Some(p.origin), 2),
            ],
        }
    }

    /// Draw by these settings from now on (redrawn at the next [`ItemView::sync`] if
    /// they changed what the item is drawn in).
    pub fn set_styles(&mut self, styles: &crate::style::Styles) {
        if self.styles != *styles {
            self.styles = styles.clone();
        }
    }

    /// What the item shown is drawn in (as of the last [`ItemView::sync`]).
    pub fn style(&self) -> &crate::style::Style {
        &self.style
    }

    /// Redraw if the document changed since the last call.
    pub fn sync(&mut self, doc: &DocCore) {
        self.style = self.styles.of(self.editor());
        let key = (doc.revision, self.style.clone());
        if self.drawn.as_ref() == Some(&key) {
            return;
        }
        self.drawn = Some(key);
        self.content = self.item.and_then(|item| Content::get(doc.project(), item));
        self.layers.rules = doc.project().board.rules.clone();
        if self.content.is_none() {
            self.item = None;
        }
        self.redraw();
    }

    /// Bounds of everything drawn (for fitting the camera).
    pub fn bounds(&self) -> Option<Rect> {
        let r = self.index.total();
        // Always include the origin.
        Some(r.map_or(Rect::around(Point::ZERO, mm(5.0)), |r| r.union(Rect::around(Point::ZERO, mm(1.0)))))
    }

    /// Bounds of the item's elements, without the origin (`None`: nothing drawn).
    pub fn content_bounds(&self) -> Option<Rect> {
        self.index.total()
    }

    /// Show or hide the origin cross (hidden in previews).
    pub fn set_origin_visible(&mut self, visible: bool) {
        self.scene.layer_mut(self.layers.origin).visible = visible;
    }

    fn redraw(&mut self) {
        self.scene.clear();
        self.index.clear();
        let l = &self.layers;
        // Origin cross.
        let s = 1.0;
        let origin = vec![
            (l.origin, Instance::line([-s, 0.0], [s, 0.0], 0.03, self.style.pal().origin)),
            (l.origin, Instance::line([0.0, -s], [0.0, s], 0.03, self.style.pal().origin)),
            (l.origin, Instance::circle_outline([0.0, 0.0], 0.3 * s, 0.03, self.style.pal().origin)),
        ];
        self.scene.set_item(ORIGIN_KEY, origin);
        let Some(content) = &self.content else { return };
        for e in content.elements() {
            let mut p = Painter { hide_text: self.editing == Some(e), ..Painter::new(&self.style) };
            draw_elem(&self.layers, content, e, &mut p, None);
            if let Some(b) = p.bounds {
                self.index.set(e, b);
            }
            self.scene.set_item(elem_key(e), p.out);
        }
        let sel = std::mem::take(&mut self.selection);
        let hover = self.hover.take();
        self.set_highlight(&sel, hover);
        let edit = self.edit.take();
        self.set_text_edit(edit);
    }

    /// Show the text being edited in place (`None`: no edit). Redrawn only if it changed.
    pub fn set_text_edit(&mut self, edit: Option<(crate::text_edit::EditGeometry, Color)>) {
        if edit == self.edit {
            return;
        }
        match &edit {
            Some((g, color)) => {
                let mut p = Painter::new(&self.style);
                crate::text_edit::draw(&mut p, self.layers.selection, g, *color);
                self.scene.set_item(TEXT_EDIT_KEY, p.out);
            }
            None => self.scene.remove_item(TEXT_EDIT_KEY),
        }
        self.edit = edit;
    }

    /// Draw element `e` without its text, which is being edited in place (`None`: none
    /// is).
    pub fn hide_text_of(&mut self, e: Option<Elem>) {
        let old = std::mem::replace(&mut self.editing, e);
        if old == e {
            return;
        }
        let Some(content) = &self.content else { return };
        for e in [old, e].into_iter().flatten() {
            let mut p = Painter { hide_text: self.editing == Some(e), ..Painter::new(&self.style) };
            draw_elem(&self.layers, content, e, &mut p, None);
            self.scene.set_item(elem_key(e), p.out);
        }
    }

    pub fn set_highlight(&mut self, selection: &[Elem], hover: Option<Elem>) {
        for &e in &self.selection {
            if !selection.contains(&e) {
                self.scene.remove_item(overlay_key(e, false));
            }
        }
        for &e in selection {
            if !self.selection.contains(&e) {
                self.draw_overlay(e, false);
            }
        }
        self.selection = selection.to_vec();
        if hover != self.hover {
            if let Some(h) = self.hover {
                self.scene.remove_item(overlay_key(h, true));
            }
            self.hover = hover;
            if let Some(h) = hover {
                self.draw_overlay(h, true);
            }
        }
    }

    fn draw_overlay(&mut self, e: Elem, hover: bool) {
        let Some(content) = &self.content else { return };
        if !content.exists(e) {
            return;
        }
        let (layer, color) = if hover {
            (self.layers.hover, self.style.pal().hover)
        } else {
            (self.layers.selection, self.style.pal().selection)
        };
        let mut p = Painter::new(&self.style);
        draw_elem(&self.layers, content, e, &mut p, Some(color));
        let out: Vec<_> = p.out.into_iter().map(|(_, i)| (layer, i)).collect();
        self.scene.set_item(overlay_key(e, hover), out);
    }

    /// Show creation-tool ghosts (empty slice clears).
    pub fn set_preview(&mut self, ghosts: &[Ghost]) {
        if ghosts.is_empty() {
            self.scene.remove_item(PREVIEW_KEY);
            return;
        }
        let l = &self.layers;
        let mut p = Painter::new(&self.style);
        for g in ghosts {
            match g {
                Ghost::Pin(pin) => draw_pin(l, pin, &mut p, Some(self.style.pal().preview)),
                Ghost::Pad(pad) => draw_pad(l, pad, &mut p, Some(self.style.pal().preview)),
                Ghost::Shape(s) => p.shape(l.preview, s, self.style.pal().preview, None),
                Ghost::Text(t) => p.text(l.preview, t, self.style.pal().preview, &|s| s.to_string(), false),
            }
        }
        let out: Vec<_> = p.out.into_iter().map(|(_, i)| (l.preview, i)).collect();
        self.scene.set_item(PREVIEW_KEY, out);
    }

    // -------------------------------------------------------------------------------------
    // Hit testing

    pub fn hit(&self, p: Point, tol: Coord) -> Option<Elem> {
        self.hits(p, tol).into_iter().next()
    }

    /// Every element at `p` within `tol`, topmost first.
    pub fn hits(&self, p: Point, tol: Coord) -> Vec<Elem> {
        let Some(content) = self.content.as_ref() else { return Vec::new() };
        let mut found: Vec<((u8, f64), Elem)> = Vec::new();
        for e in self.index.near(p, tol) {
            let Some(b) = self.index.bounds(e) else { continue };
            let inside = Rect { min: b.min - Point::new(tol, tol), max: b.max + Point::new(tol, tol) }.contains(p);
            let area = b.width() as f64 * b.height() as f64;
            let score = match (content, e) {
                (Content::Symbol(s), Elem::Pin(id)) => s
                    .pins
                    .get(id)
                    .map(|pin| seg_dist(p, pin.pos, pin.inner_end()))
                    .filter(|&d| d <= tol as f64 + WIRE_WIDTH as f64)
                    .map(|d| (0, d)),
                (Content::Footprint(_), Elem::Pad(_)) => inside.then_some((0, area)),
                (Content::Symbol(s), Elem::Graphic(i)) => {
                    s.graphics.get(i).and_then(|g| shape_score(&g.shape, p, tol, inside, area))
                }
                (Content::Footprint(f), Elem::Graphic(i)) => {
                    f.graphics.get(i).and_then(|g| shape_score(&g.shape, p, tol, inside, area))
                }
                _ => inside.then_some((2, area)),
            };
            found.extend(score.map(|s| (s, e)));
        }
        crate::view::rank(found)
    }

    pub fn in_rect(&self, r: Rect, crossing: bool) -> Vec<Elem> {
        self.index.in_rect(r, crossing)
    }

    pub fn elem_bounds(&self, e: Elem) -> Option<Rect> {
        self.index.bounds(e)
    }

    pub fn elements(&self) -> Vec<Elem> {
        self.content.as_ref().map(Content::elements).unwrap_or_default()
    }
}

/// Outline hits (class 1, by distance) beat area hits (class 2, by size).
fn shape_score(s: &Shape, p: Point, tol: Coord, inside: bool, area: f64) -> Option<(u8, f64)> {
    let tol = tol as f64;
    match crate::view::stroke_dist(s, p) {
        Some(d) if d <= tol => Some((1, d)),
        Some(_) => None,
        None => inside.then_some((2, area)),
    }
}

fn seg_dist(p: Point, a: Point, b: Point) -> f64 {
    let (ax, ay, bx, by, px, py) = (a.x as f64, a.y as f64, b.x as f64, b.y as f64, p.x as f64, p.y as f64);
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0) };
    ((ax + t * dx - px).powi(2) + (ay + t * dy - py).powi(2)).sqrt()
}

fn placeholder(s: &str) -> String {
    if s.contains("${") { s.replace("${REF}", "REF").replace("${VALUE}", "VALUE") } else { s.to_string() }
}

/// Draw one element. With `color`, everything is drawn in that color (overlays).
fn draw_elem(l: &Layers, content: &Content, e: Elem, p: &mut Painter, color: Option<Color>) {
    let c = |default: Color| color.unwrap_or(default);
    match (content, e) {
        (Content::Symbol(s), Elem::Pin(id)) => {
            if let Some(pin) = s.pins.get(id) {
                draw_pin(l, pin, p, color);
            }
        }
        (Content::Symbol(s), Elem::Graphic(i)) => {
            if let Some(g) = s.graphics.get(i) {
                let fill = if color.is_some() { None } else { Some((l.body_fill, p.style.pal().sch_body_fill)) };
                p.shape(l.body, &g.shape, c(p.style.pal().sch_body), fill);
            }
        }
        (Content::Symbol(s), Elem::Text(i)) => {
            if let Some(t) = s.texts.get(i) {
                p.text(l.text, &t.text, c(p.style.pal().sch_text), &placeholder, true);
            }
        }
        (Content::Footprint(f), Elem::Pad(id)) => {
            if let Some(pad) = f.pads.get(id) {
                draw_pad(l, pad, p, color);
            }
        }
        (Content::Footprint(f), Elem::Graphic(i)) => {
            if let Some(g) = f.graphics.get(i) {
                let layer = match g.layer {
                    FootprintLayer::Courtyard => l.courtyard,
                    FootprintLayer::Fabrication => l.fab,
                    FootprintLayer::Copper => l.copper,
                    _ => l.silk,
                };
                p.shape(layer, &g.shape, c(p.style.board_layer_color(g.board_layer(Side::Top))), None);
            }
        }
        (Content::Footprint(f), Elem::Text(i)) => {
            if let Some(t) = f.texts.get(i) {
                let layer = t.board_layer(Side::Top);
                p.board_text(l.text, layer, &t.text, c(p.style.board_layer_color(layer)), &placeholder, true);
            }
        }
        _ => {}
    }
}

fn draw_pin(l: &Layers, pin: &Pin, p: &mut Painter, color: Option<Color>) {
    let (a, b) = (pin.pos, pin.inner_end());
    p.line(l.pins, a, b, WIRE_WIDTH, color.unwrap_or(p.style.pal().sch_pin));
    // Connection point marker.
    p.push(l.pins, Instance::circle_outline(mmf(a), 0.35, 0.05, color.unwrap_or(p.style.pal().sch_pin)));
    let d = b - a;
    let horizontal = d.x.abs() >= d.y.abs();
    let rotation = if horizontal { Angle::ZERO } else { Angle::DEG90 };
    // The name where it shows; a hidden one faded, so the pin can still be identified.
    // (Pads are shown on placed components only: a symbol serves several footprints.)
    let inward = if horizontal { d.x > 0 } else { d.y > 0 };
    let step = if horizontal { Point::new(d.x.signum() * 500_000, 0) } else { Point::new(0, d.y.signum() * 500_000) };
    let mut t = Text::new(pin.name.clone(), b + step, 1_270_000)
        .aligned(if inward { HAlign::Left } else { HAlign::Right }, VAlign::Center);
    t.rotation = rotation;
    let name = color.unwrap_or(p.style.pal().sch_body);
    let name = if pin.show_name { name } else { name.with_alpha(name.0[3] / 2) };
    p.text(l.names, &t, name, &|s| s.to_string(), false);
}

fn draw_pad(l: &Layers, pad: &Pad, p: &mut Painter, color: Option<Color>) {
    let side = if pad.back { LayerId::BOTTOM_COPPER } else { LayerId::TOP_COPPER };
    let copper = color.unwrap_or(p.style.board_layer_color(side));
    let c = mmf(pad.pos);
    let has_copper = !matches!(pad.kind, PadKind::NonPlatedHole { .. });
    // Mask and paste openings (not in overlays and ghosts).
    if color.is_none() {
        let t = Transform::IDENTITY;
        let side = if pad.back { Side::Bottom } else { Side::Top };
        if pad.mask
            && let Some(o) = editor_core::fab::pad_outline(pad, &t, editor_core::fab::mask_margin(pad, &l.rules))
        {
            crate::view::push_pad(p, l.mask, &o, footprint_layer_color(&p.style, FootprintLayer::SolderMask));
        }
        if editor_core::fab::pad_paste_layer(pad, side).is_some()
            && let Some(o) = editor_core::fab::pad_outline(pad, &t, editor_core::fab::paste_margin(pad, &l.rules))
        {
            crate::view::push_pad(p, l.paste, &o, footprint_layer_color(&p.style, FootprintLayer::SolderPaste));
        }
    }
    // The same outline as on the board and in the Gerber files.
    if has_copper && let Some(o) = editor_core::fab::pad_outline(pad, &Transform::IDENTITY, 0) {
        crate::view::push_pad(p, l.copper, &o, copper);
    }
    if let Some(h) = editor_core::fab::pad_hole(pad, &Transform::IDENTITY) {
        let hole = if color.is_some() && !has_copper { copper } else { p.style.pal().hole };
        let r = (h.diameter as f64 * 0.5e-6) as f32;
        if h.is_slot() {
            // A non-plated slot gets a thin rim in the copper colour, like a round hole.
            if !has_copper {
                p.line(l.holes, h.a, h.b, h.diameter + 100_000, copper);
            }
            p.line(l.holes, h.a, h.b, h.diameter, hole);
        } else {
            p.push(l.holes, Instance::circle(c, r, hole));
            if !has_copper {
                p.push(l.holes, Instance::circle_outline(c, r, 0.05, copper));
            }
        }
    }
    // Bounds of the rotated pad.
    let r = pad.size.w.max(pad.size.h) / 2;
    let half = if pad.rotation.quarter_turns().is_some_and(|q| q % 2 == 1) {
        Point::new(pad.size.h / 2, pad.size.w / 2)
    } else if pad.rotation.quarter_turns().is_some() {
        Point::new(pad.size.w / 2, pad.size.h / 2)
    } else {
        Point::new(r, r)
    };
    p.grow(Rect { min: pad.pos - half, max: pad.pos + half });
    if color.is_none() {
        let size = (pad.size.w.min(pad.size.h) as f64 * 0.5) as Coord;
        let t = Text::new(pad.name.clone(), pad.pos, size).aligned(HAlign::Center, VAlign::Center);
        p.text(l.names, &t, p.style.pal().pad_text, &|s| s.to_string(), false);
    }
}

// ---------------------------------------------------------------------------------------
// Interaction target

/// The edited item of a library document, as an interaction [`Target`].
pub struct ItemTarget<'a> {
    pub doc: &'a mut DocCore,
    pub view: &'a mut ItemView,
}

impl Target for ItemTarget<'_> {
    type Id = Elem;

    fn hits(&self, p: Point, tol: Coord) -> Vec<Elem> {
        self.view.hits(p, tol)
    }

    fn in_rect(&self, r: Rect, crossing: bool) -> Vec<Elem> {
        self.view.in_rect(r, crossing)
    }

    fn all(&self) -> Vec<Elem> {
        self.view.elements()
    }

    fn bounds(&self, e: Elem) -> Option<Rect> {
        self.view.elem_bounds(e)
    }

    fn exists(&self, e: Elem) -> bool {
        self.view.content().is_some_and(|c| c.exists(e))
    }

    fn anchor(&self, e: Elem) -> Option<Point> {
        self.view.content()?.anchor(e)
    }

    fn edit(&mut self, edit: Edit<Elem>, group: Option<u64>) -> Result<Option<String>, String> {
        let item = self.view.item().ok_or("nothing is being edited")?;
        self.doc.execute_grouped(edit_command(item, &edit), group).map_err(|e| e.to_string())?;
        self.view.sync(self.doc);
        Ok(None)
    }

    fn close_group(&mut self) {
        self.doc.close_group();
    }

    fn undo(&mut self) {
        self.doc.undo();
        self.view.sync(self.doc);
    }

    fn retract(&mut self, group: u64) {
        self.doc.retract(group);
        self.view.sync(self.doc);
    }

    fn highlight(&mut self, selection: &[Elem], hover: Option<Elem>) {
        self.view.sync(self.doc);
        self.view.set_highlight(selection, hover);
    }
}
