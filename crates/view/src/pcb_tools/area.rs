//! The tools that draw areas: the board outline (a rectangle), zones, keepouts and cutouts
//! (polygons).

use editor_core::Command;
use editor_core::DocCore;
use model::*;

use super::{Ctx, PcbGhost, PcbSettings, cutout_target};

/// The Outline tool: two corners of a rectangle.
#[derive(Clone, Debug, Default)]
pub(super) struct Outline {
    /// The first corner.
    start: Option<Point>,
}

impl Outline {
    pub fn in_progress(&self) -> bool {
        self.start.is_some()
    }

    pub fn escape(&mut self) -> bool {
        self.start.take().is_some()
    }

    pub fn click(&mut self, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        let Some(a) = self.start.take() else {
            self.start = Some(p);
            return Ok(false);
        };
        if a.x == p.x || a.y == p.y {
            self.start = Some(a);
            return Err("the outline needs two different corners".into());
        }
        let shape = Shape::rect(a, p, 100_000);
        let g = BoardGraphic { id: Id::new(), layer: LayerId::OUTLINE, shape };
        doc.execute(Command::Insert { objects: vec![Object::BoardGraphic(g)] }).map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn ghosts(&self, p: Point, g: &mut Vec<PcbGhost>) {
        if let Some(a) = self.start {
            g.push(PcbGhost::Outline(Rect::from_points(a, p)));
        }
        g.push(PcbGhost::Target(p));
    }
}

/// What an [`Area`] tool draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AreaKind {
    Zone,
    Keepout,
    Cutout,
}

/// The Zone, Keepout and Cutout tools: the corners of a polygon, closed by clicking the
/// first or last corner again.
#[derive(Clone, Debug)]
pub(super) struct Area {
    pub kind: AreaKind,
    corners: Vec<Point>,
    /// The zone or keepout the cutout being drawn cuts into.
    cut_into: Option<ObjectId>,
}

impl Area {
    pub fn new(kind: AreaKind) -> Area {
        Area { kind, corners: Vec::new(), cut_into: None }
    }

    pub fn in_progress(&self) -> bool {
        !self.corners.is_empty()
    }

    pub fn escape(&mut self) -> bool {
        if self.corners.is_empty() {
            return false;
        }
        self.corners.clear();
        self.cut_into = None;
        true
    }

    /// Backspace: take back the last corner. False when there is none.
    pub fn step_back(&mut self) -> bool {
        let had = self.corners.pop().is_some();
        if self.corners.is_empty() {
            self.cut_into = None;
        }
        had
    }

    /// The zone or keepout the cutout being drawn cuts into.
    pub fn cut_into(&self) -> Option<ObjectId> {
        self.cut_into.filter(|_| self.in_progress())
    }

    pub fn click(&mut self, ctx: &Ctx, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        match self.kind {
            AreaKind::Zone => self.zone_click(ctx, doc, p),
            AreaKind::Keepout => {
                let Some(outline) = self.polygon_click(p, "a keepout")? else { return Ok(false) };
                let layers = if ctx.s.keepout_all_layers { Vec::new() } else { vec![ctx.s.layer] };
                let k = Keepout::new(layers, outline);
                doc.execute(Command::Insert { objects: vec![Object::Keepout(k)] }).map_err(|e| e.to_string())?;
                Ok(true)
            }
            AreaKind::Cutout => self.cutout_click(ctx, doc, p),
        }
    }

    /// Add a zone corner; clicking the first or last corner again closes the zone.
    fn zone_click(&mut self, ctx: &Ctx, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        let Some(net) = ctx.s.zone_net(doc.current_copper()).map(str::to_string) else {
            return Err("the board has no nets a zone could be on".into());
        };
        let Some(outline) = self.polygon_click(p, "a zone")? else { return Ok(false) };
        let zone = Zone::new(ctx.s.layer, net, outline);
        doc.execute(Command::Insert { objects: vec![Object::Zone(zone)] }).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Add a cutout corner. The first one picks the zone or keepout to cut (on the active
    /// layer, the topmost zone first); closing the polygon cuts.
    fn cutout_click(&mut self, ctx: &Ctx, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        if self.corners.is_empty() {
            let target = cutout_target(doc.project(), p, ctx.s.layer);
            let Some(target) = target else {
                return Err("start the cutout inside a zone or keepout on the active layer".into());
            };
            self.cut_into = Some(target);
        }
        let Some(outline) = self.polygon_click(p, "a cutout")? else { return Ok(false) };
        let Some(id) = self.cut_into.take() else { return Ok(false) };
        doc.execute(Command::AddCutout { id, outline }).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Add a corner; clicking the first or last corner again closes the polygon and
    /// returns its corners.
    fn polygon_click(&mut self, p: Point, what: &str) -> Result<Option<Vec<Point>>, String> {
        let closes = self.corners.first() == Some(&p) || self.corners.last() == Some(&p);
        if !closes {
            self.corners.push(p);
            return Ok(None);
        }
        if self.corners.len() < 3 {
            return Err(format!("{what} needs at least three corners"));
        }
        Ok(Some(std::mem::take(&mut self.corners)))
    }

    pub fn ghosts(&self, s: &PcbSettings, p: Point, g: &mut Vec<PcbGhost>) {
        if !self.corners.is_empty() {
            let mut points = self.corners.clone();
            points.push(p);
            g.push(PcbGhost::Zone { layer: s.layer, points });
        }
        g.push(PcbGhost::Target(p));
    }
}
