//! The tools that place one thing per click or draw a shape: Text, Draw, Place (board
//! parts) and Image.

use editor_core::Command;
use editor_core::DocCore;
use model::*;

use super::{Ctx, PcbGhost, PcbSettings};
use crate::drawing::{Draw, Drawing, Style};
use crate::step_back;

/// A new text at `p` as the settings say (empty).
fn new_text(s: &PcbSettings, p: Point) -> Text {
    let mut t = Text::new("", p, s.text_size).aligned(s.text_align, VAlign::Bottom);
    t.bold = s.text_bold;
    t.rotation = s.rotation;
    t
}

/// The Text tool: a click places a text to type in place.
#[derive(Clone, Debug, Default)]
pub(super) struct Typing {
    /// The text placed, until the shell takes it ([`super::PcbPlacer::take_new_text`]).
    pub new: Option<crate::text_edit::NewText>,
}

impl Typing {
    pub fn click(&mut self, ctx: &Ctx, p: Point) -> Result<bool, String> {
        let t = BoardText { id: Id::new(), layer: ctx.s.text_layer, text: new_text(ctx.s, p) };
        let shape = t.text.clone();
        self.new = Some(crate::text_edit::NewText {
            view: crate::view::ViewId::Board,
            target: crate::text_edit::TextTarget::NewBoardText(t),
            shape,
        });
        Ok(false)
    }

    pub fn ghosts(s: &PcbSettings, p: Point, g: &mut Vec<PcbGhost>) {
        let text = Text { text: "Text".into(), ..new_text(s, p) };
        g.push(PcbGhost::Text { layer: s.text_layer, text });
    }
}

/// How new drawings look.
fn style(s: &PcbSettings) -> Style {
    Style { width: s.line_width, line: s.line, fill: s.fill, radius: s.rect_radius }
}

/// The drawing tools: shape `draw` on a board layer.
#[derive(Clone, Debug)]
pub(super) struct Drawer {
    pub draw: Draw,
    pub drawing: Drawing,
}

impl Drawer {
    pub fn click(&mut self, ctx: &Ctx, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        let was = self.drawing.in_progress();
        let shape = self.drawing.click(self.draw, p, &style(ctx.s))?;
        let done = !self.drawing.in_progress() && (shape.is_some() || was);
        if let Some(shape) = shape {
            let g = BoardGraphic { id: Id::new(), layer: ctx.s.line_layer, shape };
            let insert = Command::Insert { objects: vec![Object::BoardGraphic(g)] };
            let (_, undo) = step_back::execute(doc, insert).map_err(|e| e.to_string())?;
            self.drawing.added(undo);
        }
        Ok(done)
    }

    pub fn escape(&mut self) -> bool {
        let had = self.drawing.in_progress();
        self.drawing.clear();
        had
    }

    pub fn ghosts(&self, s: &PcbSettings, p: Point, on_target: bool, g: &mut Vec<PcbGhost>) {
        if let Some(shape) = self.drawing.ghost(self.draw, p, &style(s)) {
            g.push(PcbGhost::Graphic { layer: s.line_layer, shape });
        }
        if on_target {
            g.push(PcbGhost::Target(p));
        }
    }
}

/// The Place tool: copies of a board part (in the project library already).
pub(super) fn place_click(ctx: &Ctx, doc: &mut DocCore, part: Option<Id>, p: Point) -> Result<bool, String> {
    let Some(part) = part else { return Ok(false) };
    let s = &ctx.s;
    let command = Command::PlaceBoardPart {
        part,
        variant: None,
        pos: p,
        rotation: s.rotation,
        side: s.side,
        refdes: None,
        value: None,
    };
    doc.execute(command).map_err(|e| e.to_string())?;
    Ok(false)
}

pub(super) fn place_ghosts(s: &PcbSettings, part: Option<Id>, p: Point, g: &mut Vec<PcbGhost>) {
    g.extend(part.map(|part| PcbGhost::Footprint { part, pos: p, rotation: s.rotation, side: s.side }));
}

/// The Image tool: copies of an image (`None` while the app asks for the file).
pub(super) fn image_click(
    ctx: &Ctx,
    doc: &mut DocCore,
    image: Option<&crate::image_tool::ImagePlacing>,
    p: Point,
) -> Result<bool, String> {
    let Some(image) = image else { return Ok(false) };
    let (file, new) = image.file(doc.project());
    let placed = BoardImage { id: Id::new(), image: file, layer: ctx.s.image_layer, at: image.at(p) };
    let objects = new.into_iter().chain([Object::BoardImage(placed)]).collect();
    doc.execute(Command::Insert { objects }).map_err(|e| e.to_string())?;
    Ok(false)
}

pub(super) fn image_ghosts(
    s: &PcbSettings,
    image: Option<&crate::image_tool::ImagePlacing>,
    p: Point,
    g: &mut Vec<PcbGhost>,
) {
    g.extend(image.map(|i| PcbGhost::Image { layer: s.image_layer, svg: i.svg.clone(), at: i.at(p) }));
}
