//! Board creation tools: route tracks (45°, 90° or rounded corners), place vias, draw the board outline
//! copper zones and keepouts, measure, place board parts.
//! Independent of the GUI toolkit.

use editor_core::Command;
use editor_core::copper::{CopperItem, layer_bit};
use editor_core::route_check::{Clash, Probe};
pub use editor_core::router::RouteMode;
use editor_core::router::{self, Routed};
use model::*;

use crate::bend::{self, Posture};
pub use crate::bend::{Bend, Corners};
use crate::document::Document;
use crate::drawing::{Draw, Drawing, Style};
use crate::hint::Hint;
use crate::interaction::SnapKeys;
use crate::measure::{BoardSnap, Clearance, Measure};
use crate::tools::LineStyle;
use editor_core::clearance::{self, Gap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PcbTool {
    Select,
    Route,
    Via,
    Outline,
    Zone,
    Keepout,
    /// Cut an area out of a zone or keepout.
    Cutout,
    Measure,
    /// Free text on a board layer: a click starts typing it in place.
    Text,
    /// Drawings on a board layer (silkscreen by default): lines, rectangles, circles,
    /// arcs, polygons.
    Draw(Draw),
    /// Place board parts (see [`PcbPlacer::placing`]); started from the project tree.
    Place,
    /// Place an image (see [`PcbPlacer::image`]); the app asks for the file.
    Image,
}

impl PcbTool {
    pub const ALL: &[PcbTool] = &[
        PcbTool::Select,
        PcbTool::Route,
        PcbTool::Via,
        PcbTool::Outline,
        PcbTool::Zone,
        PcbTool::Keepout,
        PcbTool::Cutout,
        PcbTool::Text,
        PcbTool::Draw(Draw::Line),
        PcbTool::Measure,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PcbTool::Select => "Select",
            PcbTool::Route => "Route",
            PcbTool::Via => "Via",
            PcbTool::Outline => "Outline",
            PcbTool::Zone => "Zone",
            PcbTool::Keepout => "Keepout",
            PcbTool::Cutout => "Cutout",
            PcbTool::Measure => "Measure",
            PcbTool::Text => "Text",
            PcbTool::Draw(d) => d.label(),
            PcbTool::Place => "Place",
            PcbTool::Image => "Image",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            PcbTool::Select => "Click/box to select · drag to move · R rotate · F flip side · Del delete",
            PcbTool::Route => {
                "Click a pad to start · click corners · ends on copper · L next layer (adds a via) · / corner · Shift+Space style · Shift+M mode · Esc done"
            }
            PcbTool::Via => "Click to place a via · Esc done",
            PcbTool::Outline => "Click two corners of the board outline · Esc done",
            PcbTool::Zone => "Click the zone's corners · click the first or last corner again to close · Esc cancels",
            PcbTool::Keepout => {
                "Click the keepout's corners · click the first or last corner again to close · Esc cancels"
            }
            PcbTool::Cutout => {
                "Start inside a zone or keepout · click the cutout's corners · click the first or last corner again to cut · Esc cancels"
            }
            PcbTool::Measure => crate::measure::HINT,
            PcbTool::Text => {
                "Click to place, then type · Shift+Enter new line · Enter done · Esc cancel · R rotate · F other side"
            }
            PcbTool::Draw(d) => d.hint(),
            PcbTool::Place => "Click to place · R rotate · F flip side · Esc done",
            PcbTool::Image => "Click to place · R rotate · F other side (mirrored) · Esc done",
        }
    }
}

/// Properties of new board objects (editable in the side panel). The style choices are
/// remembered across sessions ([`crate::tool_memory`]); skipped fields are not.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PcbSettings {
    /// Active copper layer for routing.
    #[serde(skip)]
    pub layer: LayerId,
    /// How the layers other than the active one show (saved with the project's workspace).
    #[serde(skip)]
    pub layer_focus: crate::view::LayerFocus,
    /// Track width; `None`: the design rules' width.
    pub width: Option<Coord>,
    pub corners: Corners,
    /// Which leg comes first (`/` flips it).
    pub bend: Bend,
    /// Radius of Edit → Round track corners.
    pub corner_radius: Coord,
    /// What the Route tool does about copper in the way.
    pub route_mode: RouteMode,
    /// Add tracks and vias that break the clearance, keepout or board edge rules
    /// (otherwise the click is refused).
    pub allow_violations: bool,
    /// Vias added while routing (L) join just the two layers (else they go through).
    pub via_pair: bool,
    /// L while routing puts a via at the end of the leg being drawn, following the pointer
    /// until the click places both (else the via goes at the leg's start at once and the
    /// leg goes on on the new layer).
    pub via_at_cursor: bool,
    /// Layers the via tool's vias join (blind and buried vias); through when the same or
    /// not on the board.
    pub via_span: [LayerId; 2],
    /// Net of new zones; empty: the net of the copper under the first corner.
    #[serde(skip)]
    pub zone_net: String,
    /// New keepouts cover all copper layers (else the active one).
    pub keepout_all_layers: bool,
    /// The Measure tool measures the gap between two objects' edges (else between two
    /// points).
    pub clearance: bool,
    /// Layer, cap height, weight and alignment of new texts.
    pub text_layer: LayerId,
    pub text_size: Coord,
    pub text_bold: bool,
    pub text_align: HAlign,
    /// Layer, width and style of new drawings: lines solid or dashed, other shapes filled
    /// or not.
    pub line_layer: LayerId,
    pub line_width: Coord,
    pub line: LineStyle,
    pub fill: bool,
    /// Corner radius of new rectangles (0: square corners).
    pub rect_radius: Coord,
    /// Layer of new images.
    pub image_layer: LayerId,
    /// Rotation of board parts and texts being placed; the side of board parts.
    #[serde(skip)]
    pub rotation: Angle,
    #[serde(skip)]
    pub side: Side,
}

impl Default for PcbSettings {
    fn default() -> Self {
        PcbSettings {
            layer: LayerId::TOP_COPPER,
            layer_focus: Default::default(),
            width: None,
            corners: Corners::Deg45,
            bend: Bend::Auto,
            corner_radius: 1_000_000,
            route_mode: RouteMode::default(),
            allow_violations: false,
            via_pair: false,
            via_at_cursor: true,
            via_span: [LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER],
            zone_net: String::new(),
            keepout_all_layers: true,
            clearance: false,
            text_layer: LayerId::TOP_SILK,
            text_size: 1_000_000,
            text_bold: true,
            text_align: HAlign::Left,
            line_layer: LayerId::TOP_SILK,
            line_width: 150_000,
            line: LineStyle::default(),
            fill: false,
            rect_radius: 0,
            image_layer: LayerId::TOP_SILK,
            rotation: Angle::ZERO,
            side: Side::Top,
        }
    }
}

/// Something a tool would create, drawn by [`crate::View::set_board_preview`].
#[derive(Clone, Debug, PartialEq)]
pub enum PcbGhost {
    Track {
        layer: LayerId,
        a: Point,
        b: Point,
        /// A point on the arc (arc corners).
        mid: Option<Point>,
        width: Coord,
        /// Breaks a rule (see [`PcbPlacer::clash`]).
        bad: bool,
    },
    Via {
        pos: Point,
        diameter: Coord,
        bad: bool,
    },
    /// Where the copper being added breaks a rule.
    Clash(Point),
    /// Where a new text goes.
    Text {
        layer: LayerId,
        text: Text,
    },
    Outline(Rect),
    /// A line being drawn.
    Graphic {
        layer: LayerId,
        shape: Shape,
    },
    /// A zone being drawn (the last point is the cursor).
    Zone {
        layer: LayerId,
        points: Vec<Point>,
    },
    /// The cursor is on copper (a route would start or end there).
    Target(Point),
    /// An image being placed.
    Image {
        layer: LayerId,
        svg: std::sync::Arc<String>,
        at: Placement,
    },
    /// A board part being placed (its first variant's footprint).
    Footprint {
        part: Id,
        pos: Point,
        rotation: Angle,
        side: Side,
    },
}

/// A via at the end of the leg being drawn.
struct ArmedVia {
    to: LayerId,
    span: Option<[LayerId; 2]>,
    diameter: Coord,
    layers: editor_core::copper::LayerMask,
}

/// Active board tool and its in-progress state.
#[derive(Clone, Debug)]
pub struct PcbPlacer {
    tool: PcbTool,
    pub settings: PcbSettings,
    /// Start of the track segment being routed, or the first outline corner.
    start: Option<Point>,
    /// Net being routed, or of the zone being drawn.
    net: Option<String>,
    /// The net under the Via tool's cursor (its class sizes the via).
    via_net: Option<String>,
    /// Corners of the zone being drawn.
    corners: Vec<Point>,
    cursor: Option<Point>,
    /// The cursor is on copper of the active layer (Route), on a snap point (Line).
    on_copper: bool,
    shown: Vec<PcbGhost>,
    pub measure: Measure,
    /// The Measure tool's Clearance mode and the gap it shows.
    pub clearance: Clearance,
    pub gap: Option<Gap>,
    /// Snap points of the board for the Measure tool (rebuilt on changes).
    snap: Option<BoardSnap>,
    /// The zone or keepout the cutout being drawn cuts into.
    cut_into: Option<ObjectId>,
    /// The board part placed by [`PcbTool::Place`].
    pub placing: Option<Id>,
    /// The image placed by [`PcbTool::Image`] (`None` while the app asks for the file).
    pub image: Option<crate::image_tool::ImagePlacing>,
    /// The snapping keys held (grid only, fine grid, free): set by the app before
    /// [`PcbPlacer::hover`], which snaps to copper and object points only with
    /// [`SnapKeys::objects`]. (The fine grid and Ctrl are in the grid point it gets.)
    pub keys: SnapKeys,
    /// Add tracks and vias even where they break a rule, this once (Shift+L): set by the
    /// app around the call. DRC flags what it adds.
    pub force: bool,
    /// The click about to come is the second of a double click: it adds what the first
    /// was refused at the same point ([`PcbPlacer::click`]). Cleared by the click.
    pub again: bool,
    /// Where the last click was refused for breaking a rule.
    refused: Option<Point>,
    /// Automatic posture of the track leg being routed.
    posture: Posture,
    /// The rule the track leg or via at the cursor breaks.
    clash: Option<Clash>,
    /// What [`PcbPlacer::clash`] was checked for (it's only checked again on changes).
    checked: Option<ClashKey>,
    /// The leg as the router lays it (Walk around mode).
    routed: Option<Routed>,
    /// The via the last L added: where, the layer the track came from and the document
    /// revision after it (taken back by the next L if nothing changed since).
    via_added: Option<(Point, LayerId, u64)>,
    /// The layer the via at the end of the leg being drawn goes to (L with
    /// [`PcbSettings::via_at_cursor`]): it follows the pointer and the click places it.
    via_to: Option<LayerId>,
    /// The shape being drawn (drawing tools).
    drawing: Drawing,
}

/// The inputs of a clash check: document revision, tool, net, layer, width, the leg's
/// segments (or the via position), the via span and how the leg is laid.
type ClashKey = (
    u64,
    PcbTool,
    Option<String>,
    LayerId,
    Coord,
    Vec<(Point, Point, Option<Point>)>,
    [LayerId; 2],
    RouteMode,
    Option<LayerId>,
);

impl Default for PcbPlacer {
    fn default() -> Self {
        PcbPlacer {
            tool: PcbTool::Select,
            settings: PcbSettings::default(),
            start: None,
            net: None,
            via_net: None,
            corners: Vec::new(),
            cursor: None,
            on_copper: false,
            shown: Vec::new(),
            measure: Measure::default(),
            clearance: Clearance::default(),
            gap: None,
            snap: None,
            cut_into: None,
            placing: None,
            image: None,
            keys: SnapKeys::default(),
            force: false,
            again: false,
            refused: None,
            posture: Posture::default(),
            clash: None,
            checked: None,
            routed: None,
            via_added: None,
            via_to: None,
            drawing: Drawing::default(),
        }
    }
}

/// Where a click at `raw` (grid-snapped: `snapped`) attaches on `layer`: the nearest pad
/// or via center or track end within `tol`, else the center of a pad or via under the
/// cursor, else the middle of a straight track under (or within `tol` of) the cursor
/// across it, the snapped point along it, else the snapped point. Also the copper
/// there.
pub fn snap_to_copper(
    doc: &mut Document,
    raw: Point,
    snapped: Point,
    layer: LayerId,
    tol: Coord,
) -> (Point, Option<CopperItem>) {
    let copper = doc.route_copper();
    if let Some((p, c)) = copper.nearest_anchor(raw, layer, tol) {
        return (p, Some(c.item));
    }
    match copper.at(raw, layer) {
        Some(c) if matches!(c.item, CopperItem::Pad { .. } | CopperItem::Via(_)) => (c.anchors[0], Some(c.item)),
        _ => match track_near(doc, raw, layer, tol) {
            // Off-grid tracks (between pads 2.54 mm apart) have no grid point on them.
            Some((id, a, b)) => (on_segment(snapped, a, b), Some(CopperItem::Track(id))),
            None => {
                let copper = doc.route_copper();
                (snapped, copper.item_at(snapped, layer).map(|c| c.item))
            }
        },
    }
}

/// The straight track on `layer` whose middle line passes nearest `raw`, if `raw` is on
/// its copper or within `tol` of it: its id and ends.
fn track_near(doc: &mut Document, raw: Point, layer: LayerId, tol: Coord) -> Option<(Id, Point, Point)> {
    let bit = layer_bit(layer);
    doc.route_copper()
        .query(Rect::around(raw, tol))
        .filter(|c| c.layers & bit != 0)
        .filter_map(|c| match (c.item, &c.geo) {
            (CopperItem::Track(id), &editor_core::copper::Geo::Capsule { a, b, r }) => Some((id, a, b, r)),
            _ => None,
        })
        .map(|(id, a, b, r)| (editor_core::copper::point_seg_dist(raw, a, b), id, a, b, r))
        .filter(|&(d, .., r)| d <= (r + tol) as f64)
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map(|(_, id, a, b, _)| (id, a, b))
}

/// The point of segment `a`–`b` nearest to `p`.
pub(crate) fn on_segment(p: Point, a: Point, b: Point) -> Point {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return a;
    }
    let t = (((p.x - a.x) as f64 * dx + (p.y - a.y) as f64 * dy) / len2).clamp(0.0, 1.0);
    Point::new(a.x + (dx * t).round() as Coord, a.y + (dy * t).round() as Coord)
}

impl PcbPlacer {
    pub fn tool(&self) -> PcbTool {
        self.tool
    }

    pub fn is_placing(&self) -> bool {
        self.tool != PcbTool::Select
    }

    pub fn in_progress(&self) -> bool {
        self.start.is_some() || !self.corners.is_empty() || self.drawing.in_progress()
    }

    /// Net of the track being routed.
    pub fn routing_net(&self) -> Option<&str> {
        self.start.and(self.net.as_deref())
    }

    pub fn set_tool(&mut self, tool: PcbTool) {
        if tool != PcbTool::Image {
            self.image = None;
        }
        if tool != PcbTool::Place {
            self.placing = None;
        } else if self.tool != PcbTool::Place {
            self.settings.rotation = Angle::ZERO;
            self.settings.side = Side::Top;
        }
        if tool == PcbTool::Text && self.tool != PcbTool::Text {
            self.settings.rotation = Angle::ZERO;
        }
        self.tool = tool;
        self.start = None;
        self.drawing.clear();
        self.via_to = None;
        self.net = None;
        self.corners.clear();
        self.on_copper = false;
        self.clash = None;
        self.refused = None;
        self.checked = None;
        self.measure.clear();
        self.clearance.clear();
        self.gap = None;
        self.cut_into = None;
    }

    /// Switch the Measure tool between points and clearances. Returns the new mode's name.
    pub fn toggle_clearance(&mut self) -> &'static str {
        self.settings.clearance = !self.settings.clearance;
        self.measure.clear();
        self.clearance.clear();
        self.gap = None;
        if self.settings.clearance { "Measure clearances" } else { "Measure between points" }
    }

    /// Start placing board part `part` (in the project library already).
    pub fn place(&mut self, part: Id) {
        self.set_tool(PcbTool::Place);
        self.placing = Some(part);
    }

    /// Rotate the board part being placed by 90°.
    pub fn rotate(&mut self) {
        self.rotate_by(Angle::DEG90);
    }

    /// Rotate the board part, text or image being placed by `angle`.
    pub fn rotate_by(&mut self, angle: Angle) {
        if let (PcbTool::Image, Some(image)) = (self.tool, &mut self.image) {
            image.rotation = image.rotation.rotated_by(angle);
            return;
        }
        self.settings.rotation = self.settings.rotation.rotated_by(angle);
    }

    /// Put the board part or text being placed on the other side.
    pub fn flip(&mut self) {
        if self.tool == PcbTool::Image {
            // On the other side, mirrored so that it reads from there.
            self.settings.image_layer = self.settings.image_layer.other_side();
            if let Some(image) = &mut self.image {
                image.mirror = !image.mirror;
            }
            return;
        }
        if self.tool == PcbTool::Text {
            self.settings.text_layer = self.settings.text_layer.other_side();
            return;
        }
        if let PcbTool::Draw(_) = self.tool {
            self.settings.line_layer = self.settings.line_layer.other_side();
            return;
        }
        self.settings.side = match self.settings.side {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        };
    }

    /// How new drawings look.
    fn style(&self) -> Style {
        let s = &self.settings;
        Style { width: s.line_width, line: s.line, fill: s.fill, radius: s.rect_radius }
    }

    /// `/`: the arc being drawn goes the other way round.
    pub fn flip_arc(&mut self) {
        if let PcbTool::Draw(d) = self.tool {
            self.drawing.flip_arc(d);
        }
    }

    /// `/`: flip which leg comes first.
    pub fn toggle_posture(&mut self) {
        bend::flip(&mut self.settings.bend, &mut self.posture);
    }

    /// Switch to the next corner style (route tool only). Returns its name.
    pub fn next_corners(&mut self) -> Option<&'static str> {
        if self.tool != PcbTool::Route {
            return None;
        }
        self.settings.corners = self.settings.corners.next_in(Corners::TRACK);
        Some(self.settings.corners.label())
    }

    /// Segments of the track leg from `start` to `p`: (start, end, point on an arc).
    fn leg(&self, start: Point, p: Point) -> Vec<(Point, Point, Option<Point>)> {
        let s = &self.settings;
        bend::segments(start, p, s.corners, self.posture.second(s.bend))
    }

    /// A new text at `p` as the settings say (empty).
    fn new_text(&self, p: Point) -> Text {
        let s = &self.settings;
        let mut t = Text::new("", p, s.text_size).aligned(s.text_align, VAlign::Bottom);
        t.bold = s.text_bold;
        t.rotation = s.rotation;
        t
    }

    /// Escape: end the track being routed, or leave the tool. Returns true if the tool
    /// was left.
    pub fn escape(&mut self) -> bool {
        if self.tool == PcbTool::Measure {
            let had = if self.settings.clearance { self.clearance.escape() } else { self.measure.escape() };
            if had {
                self.gap = None;
                return false;
            }
        }
        if self.via_to.take().is_some() {
            self.checked = None;
            return false; // the via goes, the track goes on
        }
        if self.drawing.in_progress() {
            self.drawing.clear();
            return false;
        }
        if self.start.take().is_some() | !std::mem::take(&mut self.corners).is_empty() {
            self.cut_into = None;
            self.net = None;
            return false;
        }
        self.set_tool(PcbTool::Select);
        true
    }

    /// Widen (`steps` > 0) or narrow the Route tool's tracks by `steps` steps of
    /// [`width_step`], from the width it lays now. Returns the new width (`None` for
    /// another tool).
    pub fn step_width(&mut self, doc: &Document, steps: i32) -> Option<Coord> {
        if self.tool != PcbTool::Route || steps == 0 {
            return None;
        }
        let min = doc.project().board.rules.min_track_width;
        let w = (0..steps.unsigned_abs()).fold(self.width(doc), |w, _| width_step(w, steps > 0, min));
        self.settings.width = Some(w);
        Some(w)
    }

    /// The width the Route tool lays now: its own, else the routed net's class's (the
    /// design rules' before a track is started or for a net without a class).
    pub fn track_width(&self, doc: &Document) -> Coord {
        self.width(doc)
    }

    /// The track width: the tool's, else the routed net's class's.
    fn width(&self, doc: &Document) -> Coord {
        self.settings.width.unwrap_or_else(|| doc.project().board.rules.for_net(self.net.as_deref()).track_width)
    }

    fn via_diameter(doc: &Document, net: Option<&str>) -> Coord {
        doc.project().board.rules.for_net(net).via_diameter
    }

    /// Switch to the next copper layer. While routing, a via joins the layers at the
    /// current end of the track (through, or just the two layers: [`PcbSettings::via_pair`]);
    /// with [`PcbSettings::via_at_cursor`] the leg to the pointer is laid first, so the
    /// via goes there. The via the last L added goes again if the track hasn't gone on
    /// since (and the pointer is still on it): back on the layer it came from, the track
    /// needs none.
    pub fn next_layer(&mut self, doc: &mut Document) -> Result<(), String> {
        let layers: Vec<LayerId> = doc.project().board.copper_layers().map(|l| l.id).collect();
        let cur = self.settings.layer;
        let i = layers.iter().position(|&l| l == cur).unwrap_or(0);
        let next = layers[(i + 1) % layers.len().max(1)];
        let pending = self.via_added.take();
        if self.tool == PcbTool::Route
            && self.settings.via_at_cursor
            && let (Some(start), Some(cursor)) = (self.start, self.cursor)
            && cursor != start
        {
            // A via at the end of the leg, to the next layer after the one it goes to now;
            // back to the leg's own layer: none. The click places it.
            let from = self.via_to.unwrap_or(cur);
            let i = layers.iter().position(|&l| l == from).unwrap_or(0);
            let to = layers[(i + 1) % layers.len().max(1)];
            self.via_to = (to != cur).then_some(to);
            self.checked = None;
            self.update_clash(doc);
            return Ok(());
        }
        if self.tool == PcbTool::Route
            && let Some(p) = self.start
        {
            let mut from = cur;
            if let Some((at, orig, revision)) = pending
                && at == p
                && doc.route_revision() == revision
            {
                // Take it back (with what it pushed aside): the track goes on from `orig`.
                doc.undo();
                from = orig;
            }
            if next != from
                && let Err(e) = self.add_via(doc, p, from, next)
            {
                self.settings.layer = from;
                return Err(e);
            }
        }
        self.settings.layer = next;
        Ok(())
    }

    /// Join layers `from` and `to` at `p`, the end of the track being routed, with a via
    /// (unless a via or pad there joins them already).
    fn add_via(&mut self, doc: &mut Document, p: Point, from: LayerId, to: LayerId) -> Result<(), String> {
        let (cur, next) = (from, to);
        // Not needed on a via or a through-hole pad joining both layers already.
        let both = layer_bit(cur) | layer_bit(next);
        let joined = doc.current_copper().items.iter().any(|c| {
            matches!(c.item, CopperItem::Via(_) | CopperItem::Pad { .. })
                && c.anchors[0] == p
                && c.layers & both == both
        });
        if joined {
            return Ok(());
        }
        let span = self.settings.via_pair.then_some([cur, next]).filter(|s| !is_through(s));
        let diameter = Self::via_diameter(doc, self.net.as_deref());
        let layers = span_mask(doc.project(), span);
        let add = Command::AddVia { pos: p, diameter: None, drill: None, span };
        if self.mode() == RouteMode::Shove {
            // The via pushes aside what it can.
            doc.drop_route_preview();
            doc.route_copper();
            let (project, copper) = doc.route_base();
            let shoved = router::shove_via(project, copper, cur, self.net.as_deref(), p, diameter, layers);
            let commands = match shoved {
                Ok(s) => s.commands(project),
                Err(c) if !self.allows_violations() => return Err(format!("No via here: {}", c.message)),
                Err(_) => Vec::new(),
            };
            let group = crate::interaction::new_group();
            let mut result = Ok(());
            for c in std::iter::once(add).chain(commands) {
                if let Err(e) = doc.execute_grouped(c, Some(group)) {
                    result = Err(e.to_string());
                    break;
                }
            }
            if result.is_err() {
                doc.retract(group);
            }
            doc.close_group();
            result?;
        } else {
            let via = Probe::Via { pos: p, diameter, layers };
            if let Some(c) = doc.route_clash(&[via], self.net.as_deref(), &[(cur, p)])
                && !self.allows_violations()
            {
                return Err(format!("No via here: {}", c.message));
            }
            doc.execute(add).map_err(|e| e.to_string())?;
        }
        self.via_added = Some((p, from, doc.route_revision()));
        Ok(())
    }

    /// A click (or L) adds copper that breaks a rule: always (the setting) or this once
    /// ([`PcbPlacer::force`]; a double click sets it for its second click).
    pub fn allows_violations(&self) -> bool {
        self.settings.allow_violations || self.force
    }

    /// The via at the end of the leg being drawn, if L armed one.
    fn armed_via(&self, doc: &Document) -> Option<ArmedVia> {
        let to = self.via_to.filter(|_| self.tool == PcbTool::Route && self.start.is_some())?;
        let span = self.settings.via_pair.then_some([self.settings.layer, to]).filter(|s| !is_through(s));
        Some(ArmedVia {
            to,
            span,
            diameter: Self::via_diameter(doc, self.net.as_deref()),
            layers: span_mask(doc.project(), span),
        })
    }

    /// The layer the via at the end of the leg being drawn goes to (L armed it).
    pub fn via_to(&self) -> Option<LayerId> {
        self.via_to.filter(|_| self.start.is_some())
    }

    /// The status bar's hint: the tool's usage, or what the copper at the pointer runs
    /// into.
    pub fn status_hint(&self, doc: &Document) -> Hint {
        let armed = self.via_to().map(|l| {
            let board = &doc.project().board;
            board.layers.iter().find(|x| x.id == l).map_or(format!("{l:?}"), |x| x.name.clone())
        });
        let short = self.stopped_short().and_then(|r| r.blocked.as_ref());
        match self.clash() {
            None if let Some(layer) = armed => Hint::new(format!(
                "Via to {layer} at the leg's end · click places both · L next layer · Esc removes the via"
            )),
            None if let Some(c) = short => Hint::warn(format!("Stops short: {} · click adds up to there", c.message)),
            Some(c) if !self.allows_violations() => {
                Hint::warn(format!("Can't add here: {} · double-click adds it anyway", c.message))
            }
            Some(c) => Hint::warn(format!("Violation: {}", c.message)),
            None if self.tool == PcbTool::Measure && self.settings.clearance => {
                Hint::new(crate::measure::CLEARANCE_HINT)
            }
            None if self.tool == PcbTool::Route => {
                let wheel = if cfg!(target_os = "macos") { "⌘+wheel" } else { "Ctrl+wheel" };
                Hint::new(format!("{} · {wheel} width", self.tool.hint()))
            }
            None => Hint::new(self.tool.hint()),
        }
    }

    /// The rule the copper at the cursor would break (route leg or via).
    pub fn clash(&self) -> Option<&Clash> {
        self.clash.as_ref()
    }

    /// Span of the via tool's vias (`None`: through).
    fn tool_span(&self, doc: &Document) -> Option<[LayerId; 2]> {
        let s = self.settings.via_span;
        let on_board = |l: LayerId| doc.project().board.copper_layers().any(|c| c.id == l);
        (s[0] != s[1] && on_board(s[0]) && on_board(s[1]) && !is_through(&s)).then_some(s)
    }

    /// Check what a click at the cursor would add.
    fn update_clash(&mut self, doc: &mut Document) {
        let Some(p) = self.cursor else {
            self.clash = None;
            return;
        };
        let layer = self.settings.layer;
        let segments = match (self.tool, self.start) {
            (PcbTool::Route, Some(start)) => self.leg(start, p),
            _ => vec![(p, p, None)],
        };
        let mode = self.mode();
        let key = (
            doc.route_revision(),
            self.tool,
            self.net.clone(),
            layer,
            self.width(doc),
            segments,
            self.settings.via_span,
            mode,
            self.via_to,
        );
        if self.checked.as_ref() == Some(&key) {
            return;
        }
        self.checked = Some(key);
        self.clash = None;
        self.routed = None;
        // The router works on the board without the last step's pushes.
        doc.clear_route_preview();
        match self.tool {
            PcbTool::Route if mode != RouteMode::Highlight => {
                let Some(start) = self.start else { return };
                let width = self.width(doc);
                let points = chord_points(start, &self.leg(start, p));
                let via = self.armed_via(doc);
                doc.route_copper();
                let (project, copper) = doc.route_base();
                let pushing = via.as_ref().map(|v| (v.diameter, v.layers));
                let routed = router::route(project, copper, mode, layer, width, self.net.as_deref(), &points, pushing);
                // The via at where the leg ends: its own rules (what can't be pushed).
                if let (Some(v), Some(&end)) = (&via, routed.points.last()) {
                    let shove = mode == RouteMode::Shove;
                    let net = self.net.as_deref();
                    self.clash = router::check_via(project, copper, layer, net, end, v.diameter, v.layers, shove);
                }
                let commands = routed.shoved.commands(project);
                let shown = if commands.is_empty() { Ok(()) } else { doc.set_route_preview(commands) };
                self.routed = Some(match shown {
                    Ok(()) => routed,
                    // Not expected: the router's pushes are valid commands.
                    Err(message) => Routed {
                        points: vec![start],
                        reached: false,
                        blocked: Some(Clash { at: start, message }),
                        shoved: Default::default(),
                    },
                });
            }
            PcbTool::Route => {
                let Some(start) = self.start else { return };
                let width = self.width(doc);
                let mut probes: Vec<Probe> = self
                    .leg(start, p)
                    .into_iter()
                    .map(|(a, b, mid)| Probe::Track { layer, a, b, mid, width })
                    .collect();
                if probes.is_empty() {
                    return;
                }
                if let Some(v) = self.armed_via(doc) {
                    probes.push(Probe::Via { pos: p, diameter: v.diameter, layers: v.layers });
                }
                self.clash = doc.route_clash(&probes, self.net.as_deref(), &[(layer, start), (layer, p)]);
            }
            PcbTool::Via => {
                let layers = span_mask(doc.project(), self.tool_span(doc));
                // The via takes the net of the copper under it.
                let under: Vec<LayerId> = doc.project().board.copper_layers().map(|l| l.id).collect();
                let copper = doc.current_copper();
                let found = under
                    .into_iter()
                    .filter(|&l| layers & layer_bit(l) != 0)
                    .find_map(|l| copper.at(p, l).map(|c| (l, copper.net_of(c.item).map(str::to_string))));
                let (ends, net) = match found {
                    Some((l, net)) => (vec![(l, p)], net),
                    None => (Vec::new(), None),
                };
                let diameter = Self::via_diameter(doc, net.as_deref());
                self.clash = doc.route_clash(&[Probe::Via { pos: p, diameter, layers }], net.as_deref(), &ends);
                self.via_net = net;
            }
            _ => {}
        }
    }

    /// How the leg is laid now.
    fn mode(&self) -> RouteMode {
        self.settings.route_mode
    }

    /// A route leg is being shoved: the document holds its pushes as a preview. Else the
    /// app drops any (see [`Document::drop_route_preview`]).
    pub fn wants_route_preview(&self) -> bool {
        self.tool == PcbTool::Route && self.start.is_some() && self.mode() == RouteMode::Shove
    }

    /// What the leg to `p` adds: the router's path (straight segments; the leg's own
    /// when the router left it as it was), else the leg.
    fn route_segments(&self, start: Point, p: Point) -> Vec<(Point, Point, Option<Point>)> {
        let leg = self.leg(start, p);
        match &self.routed {
            Some(r) if self.mode() != RouteMode::Highlight && r.points != chord_points(start, &leg) => {
                r.points.windows(2).map(|w| (w[0], w[1], None)).collect()
            }
            _ => leg,
        }
    }

    /// Where the router stopped short of the pointer (Walk around mode).
    pub fn stopped_short(&self) -> Option<&Routed> {
        self.routed.as_ref().filter(|r| self.mode() != RouteMode::Highlight && !r.reached)
    }

    /// Refuse a click at `p` that breaks a rule (unless allowed or forced), remembering
    /// where for a double click.
    fn refuse(&mut self, p: Point) -> Result<(), String> {
        match &self.clash {
            Some(c) if !self.allows_violations() => {
                self.refused = Some(p);
                Err(format!("Not added: {} (a double click adds it anyway)", c.message))
            }
            _ => Ok(()),
        }
    }

    /// The raw (unsnapped) cursor, `pixel` nm a screen point: decides which leg of a
    /// track comes first (automatic posture).
    pub fn steer(&mut self, raw: Point, pixel: f64) {
        self.posture.track(raw, pixel, self.settings.corners);
    }

    /// Track the cursor: `raw` position and grid-snapped position. Routing snaps to
    /// copper within `tol` (a few pixels).
    /// Where the next click goes (snapped: the footprint being placed, a track's next
    /// point, a via), for the position readout; `None` for the Select tool.
    pub fn position(&self) -> Option<Point> {
        (self.tool != PcbTool::Select).then_some(self.cursor).flatten()
    }

    pub fn hover(&mut self, doc: &mut Document, p: Option<(Point, Point)>, tol: Coord) {
        let p = p.filter(|_| self.tool != PcbTool::Text || doc.text_edit().is_none());
        let Some((raw, snapped)) = p else {
            self.cursor = None;
            self.measure.hover(None, false);
            self.clearance.hover(None);
            if !self.clearance.is_pinned() {
                self.gap = None;
            }
            return;
        };
        match self.tool {
            PcbTool::Route if self.keys.objects() => {
                let (q, item) = snap_to_copper(doc, raw, snapped, self.settings.layer, tol);
                self.cursor = Some(q);
                self.on_copper = item.is_some();
            }
            PcbTool::Route => {
                self.cursor = Some(snapped);
                self.on_copper = false;
            }
            PcbTool::Measure if self.settings.clearance => {
                self.cursor = Some(raw);
                doc.current_copper();
                let (project, copper) = (doc.project(), doc.copper());
                self.clearance.hover(clearance::feature_at(project, copper, raw, self.settings.layer, tol));
                self.gap = self.clearance.pair().and_then(|(a, b)| clearance::gap(project, copper, a, b));
            }
            PcbTool::Measure | PcbTool::Draw(_) => {
                if self.snap.as_ref().is_none_or(|s| s.revision != doc.revision) {
                    self.snap = Some(BoardSnap::build(doc.project(), doc.revision));
                }
                let snap = self.snap.as_ref().expect("built above");
                let (q, on) = snap.snap(raw, snapped, tol, self.keys.objects());
                self.cursor = Some(q);
                self.on_copper = self.tool != PcbTool::Measure && on;
                if let PcbTool::Draw(d) = self.tool {
                    self.drawing.hover(d, Some(q));
                }
                if self.tool == PcbTool::Measure {
                    self.measure.hover(Some(q), on);
                }
            }
            _ => self.cursor = Some(snapped),
        }
        self.update_clash(doc);
    }

    /// A click at the current cursor (see [`PcbPlacer::hover`]). Returns true when a
    /// track was finished. The second click of a double click ([`PcbPlacer::again`]) where
    /// the first was refused adds it anyway.
    pub fn click(&mut self, doc: &mut Document) -> Result<bool, String> {
        let again = std::mem::take(&mut self.again);
        let Some(p) = self.cursor else { return Ok(false) };
        let forced = again && self.refused == Some(p);
        self.refused = None;
        let force = self.force;
        self.force |= forced;
        let r = self.click_at(doc, p);
        self.force = force;
        r
    }

    fn click_at(&mut self, doc: &mut Document, p: Point) -> Result<bool, String> {
        match self.tool {
            PcbTool::Select => Ok(false),
            PcbTool::Measure if self.settings.clearance => {
                if self.clearance.hover.is_none() {
                    return Err("click copper, a drill hole or the board edge".into());
                }
                self.clearance.click();
                doc.current_copper();
                let (project, copper) = (doc.project(), doc.copper());
                self.gap = self.clearance.pair().and_then(|(a, b)| clearance::gap(project, copper, a, b));
                Ok(false)
            }
            PcbTool::Measure => {
                self.measure.click(p);
                Ok(false)
            }
            PcbTool::Cutout => self.cutout_click(doc, p),
            PcbTool::Route => {
                let layer = self.settings.layer;
                let Some(start) = self.start else {
                    self.start = Some(p);
                    self.via_to = None;
                    self.posture.start();
                    let copper = doc.route_copper();
                    self.net = copper.item_at(p, layer).and_then(|c| copper.net_of(c.item)).map(str::to_string);
                    return Ok(false);
                };
                if start == p {
                    self.start = None;
                    self.via_to = None;
                    return Ok(true);
                }
                self.refuse(p)?;
                let segs = self.route_segments(start, p);
                let Some(&(_, end, _)) = segs.last() else {
                    let why = self.routed.as_ref().and_then(|r| r.blocked.as_ref());
                    return Err(why.map_or("No room for a track here".into(), |c| format!("No room: {}", c.message)));
                };
                let p = end;
                let ends = doc.route_copper().item_at(p, layer).is_some();
                let points = std::iter::once(start).chain(segs.iter().map(|s| s.1)).collect();
                let mids = segs.iter().map(|s| s.2).collect();
                let width = Some(self.width(doc));
                // With the via at its end (not on copper: the track ends there) and what both
                // pushed (the preview), as one undo step.
                let mut commands = vec![Command::AddTrack { layer, points, width, mids }];
                let via = self.armed_via(doc).filter(|_| !ends);
                if let Some(v) = &via {
                    commands.push(Command::AddVia { pos: p, diameter: None, drill: None, span: v.span });
                }
                doc.commit_route(commands).map_err(|e| e.to_string())?;
                if let Some(v) = via {
                    self.settings.layer = v.to;
                }
                self.via_to = None;
                self.posture.start();
                self.clash = None;
                self.checked = None;
                self.routed = None;
                if ends {
                    self.start = None;
                    self.net = None;
                } else {
                    self.start = Some(p);
                    if self.net.is_none() {
                        // Started in free space: the net is known once connected.
                        let copper = doc.current_copper();
                        self.net = copper.item_at(p, layer).and_then(|c| copper.net_of(c.item)).map(str::to_string);
                    }
                }
                Ok(ends)
            }
            PcbTool::Via => {
                self.refuse(p)?;
                let span = self.tool_span(doc);
                doc.execute(Command::AddVia { pos: p, diameter: None, drill: None, span })
                    .map_err(|e| e.to_string())?;
                self.update_clash(doc);
                Ok(false)
            }
            PcbTool::Place => {
                let Some(part) = self.placing else { return Ok(false) };
                let s = &self.settings;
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
            PcbTool::Image => {
                let Some(image) = &self.image else { return Ok(false) };
                let (file, new) = image.file(doc.project());
                let placed =
                    BoardImage { id: Id::new(), image: file, layer: self.settings.image_layer, at: image.at(p) };
                let objects = new.into_iter().chain([Object::BoardImage(placed)]).collect();
                doc.execute(Command::Insert { objects }).map_err(|e| e.to_string())?;
                Ok(false)
            }
            PcbTool::Zone => self.zone_click(doc, p),
            PcbTool::Text => {
                let t = BoardText { id: Id::new(), layer: self.settings.text_layer, text: self.new_text(p) };
                let (shape, color) = (
                    t.text.clone(),
                    crate::style::with_editor(crate::style::Editor::Pcb, || crate::style::board_layer_color(t.layer)),
                );
                doc.begin_new_text(
                    crate::view::ViewId::Board,
                    crate::text_edit::TextTarget::NewBoardText(t),
                    shape,
                    color,
                );
                Ok(false)
            }
            PcbTool::Keepout => {
                let Some(outline) = self.polygon_click(p, "a keepout")? else { return Ok(false) };
                let layers = if self.settings.keepout_all_layers { Vec::new() } else { vec![self.settings.layer] };
                let k = Keepout::new(layers, outline);
                doc.execute(Command::Insert { objects: vec![Object::Keepout(k)] }).map_err(|e| e.to_string())?;
                Ok(true)
            }
            PcbTool::Draw(d) => {
                let (style, was) = (self.style(), self.drawing.in_progress());
                let shape = self.drawing.click(d, p, &style)?;
                let done = !self.drawing.in_progress() && (shape.is_some() || was);
                if let Some(shape) = shape {
                    let g = BoardGraphic { id: Id::new(), layer: self.settings.line_layer, shape };
                    doc.execute(Command::Insert { objects: vec![Object::BoardGraphic(g)] })
                        .map_err(|e| e.to_string())?;
                }
                Ok(done)
            }
            PcbTool::Outline => {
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
        }
    }

    /// Add a zone corner; clicking the first or last corner again closes the zone.
    fn zone_click(&mut self, doc: &mut Document, p: Point) -> Result<bool, String> {
        let layer = self.settings.layer;
        if self.corners.is_empty() {
            let copper = doc.current_copper();
            let under = copper.at(p, layer).and_then(|c| copper.net_of(c.item)).map(str::to_string);
            let net = if self.settings.zone_net.is_empty() { under } else { Some(self.settings.zone_net.clone()) };
            let Some(net) = net else {
                return Err("choose the zone's net in the tool settings, or start on copper of the net".into());
            };
            self.net = Some(net);
        }
        let Some(outline) = self.polygon_click(p, "a zone")? else { return Ok(false) };
        let net = self.net.take().unwrap_or_default();
        let zone = Zone::new(layer, net, outline);
        doc.execute(Command::Insert { objects: vec![Object::Zone(zone)] }).map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Add a cutout corner. The first one picks the zone or keepout to cut (on the active
    /// layer, the topmost zone first); closing the polygon cuts.
    fn cutout_click(&mut self, doc: &mut Document, p: Point) -> Result<bool, String> {
        if self.corners.is_empty() {
            let target = cutout_target(doc.project(), p, self.settings.layer);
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

    /// The zone or keepout the cutout being drawn cuts into.
    pub fn cut_into(&self) -> Option<ObjectId> {
        self.cut_into.filter(|_| !self.corners.is_empty())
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

    /// Net of the zone being drawn.
    pub fn zone_net(&self) -> Option<&str> {
        (!self.corners.is_empty()).then_some(self.net.as_deref()).flatten()
    }

    /// What to preview at the cursor.
    pub fn ghosts(&self, doc: &Document) -> Vec<PcbGhost> {
        let Some(p) = self.cursor else { return Vec::new() };
        let s = &self.settings;
        let mut g = Vec::new();
        match self.tool {
            PcbTool::Select | PcbTool::Measure => {}
            PcbTool::Route => {
                if let Some(start) = self.start {
                    let width = self.width(doc);
                    let bad = self.clash.is_some();
                    let segs = self.route_segments(start, p);
                    let end = segs.last().map_or(start, |s| s.1);
                    g.extend(segs.into_iter().map(|(a, b, mid)| PcbGhost::Track {
                        layer: s.layer,
                        a,
                        b,
                        mid,
                        width,
                        bad,
                    }));
                    if let Some(v) = self.armed_via(doc) {
                        g.push(PcbGhost::Via { pos: end, diameter: v.diameter, bad });
                    }
                }
                if self.on_copper {
                    g.push(PcbGhost::Target(p));
                }
            }
            PcbTool::Text => {
                g.push(PcbGhost::Text { layer: s.text_layer, text: Text { text: "Text".into(), ..self.new_text(p) } })
            }
            PcbTool::Via => g.push(PcbGhost::Via {
                pos: p,
                diameter: Self::via_diameter(doc, self.via_net.as_deref()),
                bad: self.clash.is_some(),
            }),
            PcbTool::Image => g.extend(self.image.as_ref().map(|i| PcbGhost::Image {
                layer: s.image_layer,
                svg: i.svg.clone(),
                at: i.at(p),
            })),
            PcbTool::Place => g.extend(self.placing.map(|part| PcbGhost::Footprint {
                part,
                pos: p,
                rotation: s.rotation,
                side: s.side,
            })),
            PcbTool::Outline => {
                if let Some(a) = self.start {
                    g.push(PcbGhost::Outline(Rect::from_points(a, p)));
                }
                g.push(PcbGhost::Target(p));
            }
            PcbTool::Draw(d) => {
                if let Some(shape) = self.drawing.ghost(d, p, &self.style()) {
                    g.push(PcbGhost::Graphic { layer: s.line_layer, shape });
                }
                if self.on_copper {
                    g.push(PcbGhost::Target(p));
                }
            }
            PcbTool::Zone | PcbTool::Keepout | PcbTool::Cutout => {
                if !self.corners.is_empty() {
                    let mut points = self.corners.clone();
                    points.push(p);
                    g.push(PcbGhost::Zone { layer: s.layer, points });
                }
                g.push(PcbGhost::Target(p));
            }
        }
        g.extend(self.clash.as_ref().map(|c| PcbGhost::Clash(c.at)));
        // Where the router stopped: the leg ends here.
        if self.tool == PcbTool::Route
            && let Some(r) = self.stopped_short()
        {
            g.extend(r.points.last().map(|&q| PcbGhost::Clash(q)));
        }
        g
    }

    /// Ghosts to show, if they changed since the last call.
    pub fn take_preview(&mut self, doc: &Document) -> Option<Vec<PcbGhost>> {
        let g = self.ghosts(doc);
        (g != self.shown).then(|| {
            self.shown = g.clone();
            g
        })
    }
}

/// The widest track [`width_step`] goes to.
pub const MAX_STEPPED_WIDTH: Coord = 10_000_000;

/// The next track width up or down from `w` (Cmd+wheel while routing): 0.05 mm steps
/// below 0.5 mm, 0.1 mm below 2 mm, 0.25 mm above, on multiples of the step, between
/// `min` (the design rules' minimum, else 0.05 mm) and [`MAX_STEPPED_WIDTH`].
pub fn width_step(w: Coord, up: bool, min: Coord) -> Coord {
    let step = |w: Coord, below: bool| {
        // Narrowing from a boundary takes the finer step under it.
        let at = if below { w - 1 } else { w };
        if at < 500_000 {
            50_000
        } else if at < 2_000_000 {
            100_000
        } else {
            250_000
        }
    };
    let next = if up {
        let s = step(w, false);
        (w.div_euclid(s) + 1) * s
    } else {
        let s = step(w, true);
        ((w + s - 1).div_euclid(s) - 1) * s
    };
    let min = if min > 0 { min } else { 50_000 };
    next.clamp(min.min(MAX_STEPPED_WIDTH), MAX_STEPPED_WIDTH)
}

/// `w` on a scale where the widths [`width_step`] steps between are whole numbers (0.5 mm
/// is 10, 2 mm is 25), for dragging the width field in those steps. Widths between
/// steps fall between whole numbers.
pub fn width_position(w: Coord) -> f64 {
    // In nm, so that the steps come out whole.
    let w = w as f64;
    if w <= 500_000.0 {
        w / 50_000.0
    } else if w <= 2_000_000.0 {
        10.0 + (w - 500_000.0) / 100_000.0
    } else {
        25.0 + (w - 2_000_000.0) / 250_000.0
    }
}

/// The width at `position` on [`width_position`]'s scale.
pub fn width_at_position(position: f64) -> Coord {
    let nm = if position <= 10.0 {
        position * 50_000.0
    } else if position <= 25.0 {
        500_000.0 + (position - 10.0) * 100_000.0
    } else {
        2_000_000.0 + (position - 25.0) * 250_000.0
    };
    nm.round() as Coord
}

/// What a cutout started at `p` cuts into: the zone on `layer` containing `p` with the
/// highest priority, else a keepout on `layer` containing it.
pub fn cutout_target(project: &Project, p: Point, layer: LayerId) -> Option<ObjectId> {
    let inside = |outline: &[Point], holes: &[Vec<Point>]| {
        editor_core::copper::point_in_polygon(p, outline)
            && !holes.iter().any(|h| editor_core::copper::point_in_polygon(p, h))
    };
    let board = &project.board;
    let zone = board
        .zones
        .iter()
        .filter(|z| z.layer == layer && inside(&z.outline, &z.holes))
        .max_by_key(|z| z.priority)
        .map(|z| ObjectId::Zone(z.id));
    zone.or_else(|| {
        board
            .keepouts
            .iter()
            .find(|k| k.on_layer(layer) && inside(&k.outline, &k.holes))
            .map(|k| ObjectId::Keepout(k.id))
    })
}

/// Spans top to bottom.
/// The corners of a leg (arcs as their chords), from its start.
fn chord_points(start: Point, leg: &[(Point, Point, Option<Point>)]) -> Vec<Point> {
    std::iter::once(start).chain(leg.iter().map(|s| s.1)).collect()
}

fn is_through(span: &[LayerId; 2]) -> bool {
    let (lo, hi) = (span[0].0.min(span[1].0), span[0].0.max(span[1].0));
    lo == LayerId::TOP_COPPER.0 && hi == LayerId::BOTTOM_COPPER.0
}

/// Copper layers of a via spanning `span` (`None`: all).
fn span_mask(project: &Project, span: Option<[LayerId; 2]>) -> editor_core::copper::LayerMask {
    let [a, b] = span.unwrap_or([LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER]);
    let (lo, hi) = (a.0.min(b.0), a.0.max(b.0));
    project.board.copper_layers().filter(|l| (lo..=hi).contains(&l.id.0)).fold(0, |m, l| m | layer_bit(l.id))
}
