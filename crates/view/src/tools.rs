//! Creation tools of the symbol and footprint editors: place pins, pads, lines,
//! rectangles, circles and texts with a ghost preview under the cursor.

use model::*;

use crate::drawing::{Draw, Drawing, Style};
use crate::item::{Content, Elem, Ghost, Item, ItemView, update_item};
use crate::step_back;
use editor_core::DocCore;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tool {
    Select,
    Pin,
    Pad,
    Line,
    Rect,
    Circle,
    /// Centre, start, end.
    Arc,
    /// Click corners; the first or last again closes it.
    Polygon,
    Text,
    /// Footprints only.
    Measure,
}

impl Tool {
    /// Usage of the tool, for the status bar.
    pub fn hint(self) -> &'static str {
        match self {
            Tool::Select => "Click/box to select · drag to move · R rotate · X mirror · Del delete",
            Tool::Line | Tool::Rect | Tool::Circle | Tool::Arc | Tool::Polygon => {
                self.draw().expect("a drawing tool").hint()
            }
            Tool::Measure => crate::measure::HINT,
            Tool::Pin | Tool::Pad | Tool::Text => "Click to place · R rotate · Esc done",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Pin => "Pin",
            Tool::Pad => "Pad",
            Tool::Line => "Line",
            Tool::Rect => "Rectangle",
            Tool::Circle => "Circle",
            Tool::Arc => "Arc",
            Tool::Polygon => "Polygon",
            Tool::Text => "Text",
            Tool::Measure => "Measure",
        }
    }

    /// What a drawing tool draws (`None` for the others).
    pub fn draw(self) -> Option<Draw> {
        Some(match self {
            Tool::Line => Draw::Line,
            Tool::Rect => Draw::Rect,
            Tool::Circle => Draw::Circle,
            Tool::Arc => Draw::Arc,
            Tool::Polygon => Draw::Polygon,
            _ => return None,
        })
    }

    /// Tools available for an item kind.
    pub fn for_item(item: Item) -> &'static [Tool] {
        match item {
            Item::Symbol(_) => {
                &[Tool::Select, Tool::Pin, Tool::Line, Tool::Rect, Tool::Circle, Tool::Arc, Tool::Polygon, Tool::Text]
            }
            Item::Footprint(_) => &[
                Tool::Select,
                Tool::Pad,
                Tool::Line,
                Tool::Rect,
                Tool::Circle,
                Tool::Arc,
                Tool::Polygon,
                Tool::Text,
                Tool::Measure,
            ],
        }
    }
}

/// The style of new lines: solid or dashed. The dash lengths stay while it's solid.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LineStyle {
    pub dashed: bool,
    pub dash: Dash,
}

impl LineStyle {
    /// The dash of a new line, `None`: solid.
    pub fn dash(&self) -> Option<Dash> {
        self.dashed.then_some(self.dash)
    }

    /// A new line from `a` to `b` in this style.
    pub fn line(&self, a: Point, b: Point, width: Coord) -> Shape {
        Shape::Line { a, b, width, dash: self.dash() }
    }
}

/// Properties of newly placed elements (editable in the tool's side panel). The style
/// choices are remembered across sessions ([`crate::tool_memory`]); skipped fields are not.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Rotation of pins (direction toward the body), pads and texts.
    #[serde(skip)]
    pub rotation: Angle,
    /// Name of the next pin or pad; auto-incremented after each placement.
    #[serde(skip)]
    pub name: String,
    pub pin_length: Coord,
    pub pin_kind: PinKind,
    pub pad_size: Size,
    pub pad_shape: PadShape,
    pub pad_kind: PadKind,
    /// Footprint layer for graphics and texts.
    pub layer: FootprintLayer,
    pub symbol_width: Coord,
    pub footprint_width: Coord,
    pub fill: bool,
    /// Corner radius of new rectangles (0: square corners).
    pub rect_radius: Coord,
    /// Solid or dashed lines (the Line tool).
    pub line: LineStyle,
    #[serde(skip)]
    pub text: String,
    pub text_size: Coord,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            rotation: Angle::ZERO,
            name: "1".into(),
            pin_length: 2_540_000,
            pin_kind: PinKind::Passive,
            pad_size: Size::mm(1.5, 1.5),
            pad_shape: PadShape::RoundRect { ratio: 0.25 },
            pad_kind: PadKind::Smd,
            layer: FootprintLayer::Silkscreen,
            symbol_width: 254_000,
            footprint_width: 150_000,
            fill: false,
            rect_radius: 0,
            line: LineStyle::default(),
            text: "${REF}".into(),
            text_size: 1_000_000,
        }
    }
}

/// "3" → "4", "A9" → "A10", "007" → "008", "GND" → "GND".
pub fn increment_name(name: &str) -> String {
    let digits = name.chars().rev().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return name.to_string();
    }
    let (prefix, number) = name.split_at(name.len() - digits);
    match number.parse::<u64>() {
        Ok(n) => format!("{prefix}{:0digits$}", n + 1),
        Err(_) => name.to_string(),
    }
}

/// Active creation tool and its in-progress geometry.
#[derive(Clone, Debug)]
pub struct Placer {
    pub tool: Tool,
    pub settings: Settings,
    /// The shape being drawn (drawing tools).
    drawing: Drawing,
    cursor: Option<Point>,
    pub measure: crate::measure::Measure,
}

impl Default for Placer {
    fn default() -> Self {
        Placer {
            tool: Tool::Select,
            settings: Settings::default(),
            drawing: Drawing::default(),
            cursor: None,
            measure: Default::default(),
        }
    }
}

impl Placer {
    pub fn is_placing(&self) -> bool {
        self.tool != Tool::Select
    }

    /// A shape is half-done (between clicks).
    pub fn in_progress(&self) -> bool {
        self.drawing.in_progress()
    }

    /// Switch tools; picks the next free pin/pad number from the item.
    pub fn set_tool(&mut self, tool: Tool, content: Option<&Content>) {
        self.tool = tool;
        self.drawing.clear();
        self.measure.clear();
        if let Some(c) = content
            && matches!(tool, Tool::Pin | Tool::Pad)
        {
            self.settings.name = next_name(c);
            self.settings.rotation = Angle::ZERO;
        }
    }

    pub fn rotate(&mut self) {
        self.rotate_by(Angle::DEG90);
    }

    pub fn rotate_by(&mut self, angle: Angle) {
        self.settings.rotation = self.settings.rotation.rotated_by(angle);
    }

    /// Escape: abort the current shape, or leave the tool. Returns true if the tool was left.
    pub fn escape(&mut self) -> bool {
        if self.tool == Tool::Measure && self.measure.escape() {
            return false;
        }
        if self.drawing.in_progress() {
            self.drawing.clear();
            false
        } else {
            self.tool = Tool::Select;
            true
        }
    }

    /// Backspace: take back the last point of the shape being drawn, of a line chain with
    /// its line. False when nothing is being drawn.
    pub fn step_back(&mut self, doc: &mut DocCore, view: &mut ItemView) -> Result<bool, String> {
        let stepped = self.drawing.step_back(doc)?;
        view.sync(doc);
        Ok(stepped)
    }

    /// Where the next click goes (snapped: a pin or pad being placed, a drawing's next
    /// point), for the position readout; `None` for the Select tool.
    pub fn position(&self) -> Option<Point> {
        (self.tool != Tool::Select).then_some(self.cursor).flatten()
    }

    /// Track the (snapped) cursor.
    pub fn hover(&mut self, p: Option<Point>) {
        if let Some(d) = self.tool.draw() {
            self.drawing.hover(d, p);
        }
        self.cursor = p;
    }

    /// `/`: the arc being drawn goes the other way round.
    pub fn flip_arc(&mut self) {
        if let Some(d) = self.tool.draw() {
            self.drawing.flip_arc(d);
        }
    }

    /// How new shapes look in `item`.
    fn style(&self, item: Item) -> Style {
        let s = &self.settings;
        Style { width: self.width(item), line: s.line, fill: s.fill, radius: s.rect_radius }
    }

    /// A click at the snapped point `p`. Returns the element created, if any.
    pub fn click(&mut self, doc: &mut DocCore, view: &mut ItemView, p: Point) -> Result<Option<Elem>, String> {
        let Some(item) = view.item() else { return Ok(None) };
        self.cursor = Some(p);
        let layer = self.settings.layer;
        let created = match self.tool {
            Tool::Select => None,
            Tool::Measure => {
                self.measure.click(p);
                None
            }
            Tool::Pin | Tool::Pad | Tool::Text => {
                let ghost = self.ghost_at(item, p).expect("single-click tools have a ghost");
                Some(add(doc, item, ghost, layer)?)
            }
            Tool::Line | Tool::Rect | Tool::Circle | Tool::Arc | Tool::Polygon => {
                let draw = self.tool.draw().expect("a drawing tool");
                let style = self.style(item);
                match self.drawing.click(draw, p, &style)? {
                    Some(shape) => {
                        let before = doc.editor().history().top_serial();
                        let elem = add(doc, item, Ghost::Shape(shape), layer)?;
                        self.drawing.added(step_back::added(doc, before));
                        Some(elem)
                    }
                    None => None,
                }
            }
        };
        if created.is_some() && matches!(self.tool, Tool::Pin | Tool::Pad) {
            self.settings.name = increment_name(&self.settings.name);
        }
        view.sync(doc);
        Ok(created)
    }

    fn width(&self, item: Item) -> Coord {
        match item {
            Item::Symbol(_) => self.settings.symbol_width,
            Item::Footprint(_) => self.settings.footprint_width,
        }
    }

    fn ghost_at(&self, item: Item, p: Point) -> Option<Ghost> {
        let s = &self.settings;
        Some(match self.tool {
            Tool::Pin => Ghost::Pin(Pin {
                id: Id::new(),
                name: s.name.clone(),
                pos: p,
                direction: s.rotation,
                length: s.pin_length,
                kind: s.pin_kind,
                show_name: true,
                show_pad: true,
            }),
            Tool::Pad => Ghost::Pad(Pad {
                back: false,
                mask: true,
                paste: true,
                mask_margin: None,
                paste_margin: None,
                id: Id::new(),
                name: s.name.clone(),
                pos: p,
                rotation: s.rotation,
                size: s.pad_size,
                shape: s.pad_shape.clone(),
                kind: s.pad_kind.clone(),
            }),
            Tool::Text => {
                let mut t = Text::new(s.text.clone(), p, s.text_size);
                t.rotation = s.rotation;
                // Footprint texts are bold, like board texts.
                t.bold = matches!(item, Item::Footprint(_));
                Ghost::Text(t)
            }
            Tool::Line | Tool::Rect | Tool::Circle | Tool::Arc | Tool::Polygon => {
                Ghost::Shape(self.drawing.ghost(self.tool.draw()?, p, &self.style(item))?)
            }
            Tool::Select | Tool::Measure => return None,
        })
    }

    /// What to preview at the cursor.
    pub fn ghosts(&self, item: Option<Item>) -> Vec<Ghost> {
        match (item, self.cursor) {
            (Some(item), Some(p)) if self.is_placing() => self.ghost_at(item, p).into_iter().collect(),
            _ => Vec::new(),
        }
    }
}

fn next_name(c: &Content) -> String {
    match c {
        Content::Symbol(s) => crate::item::next_number(s.pins.iter().map(|p| p.name.as_str())),
        Content::Footprint(f) => crate::item::next_number(f.pads.iter().map(|p| p.name.as_str())),
    }
}

/// Add a new element to the item (one undo step).
pub fn add(doc: &mut DocCore, item: Item, ghost: Ghost, layer: FootprintLayer) -> Result<Elem, String> {
    update_item(doc, item, None, |c| {
        Ok(match (c, ghost) {
            (Content::Symbol(s), Ghost::Pin(mut pin)) => {
                let id = pin.id;
                pin.name = s.unique_pin_name(&pin.name);
                s.pins.insert(pin);
                Elem::Pin(id)
            }
            (Content::Symbol(s), Ghost::Shape(shape)) => {
                let g = model::SymbolGraphic::new(shape);
                let id = g.id;
                s.graphics.insert(g);
                Elem::Graphic(id)
            }
            (Content::Symbol(s), Ghost::Text(t)) => {
                let t = model::SymbolText::new(t);
                let id = t.id;
                s.texts.insert(t);
                Elem::Text(id)
            }
            (Content::Footprint(f), Ghost::Pad(pad)) => {
                let id = pad.id;
                f.pads.insert(pad);
                Elem::Pad(id)
            }
            (Content::Footprint(f), Ghost::Shape(shape)) => {
                let g = FootprintGraphic::new(layer, shape);
                let id = g.id;
                f.graphics.insert(g);
                Elem::Graphic(id)
            }
            (Content::Footprint(f), Ghost::Text(text)) => {
                let t = FootprintText::new(layer, text);
                let id = t.id;
                f.texts.insert(t);
                Elem::Text(id)
            }
            (Content::Symbol(_), Ghost::Pad(_)) => return Err("symbols have pins, not pads".into()),
            (Content::Footprint(_), Ghost::Pin(_)) => return Err("footprints have pads, not pins".into()),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_increment() {
        assert_eq!(increment_name("1"), "2");
        assert_eq!(increment_name("A9"), "A10");
        assert_eq!(increment_name("GND"), "GND");
        assert_eq!(increment_name("09"), "10");
        assert_eq!(increment_name("007"), "008");
    }
}
