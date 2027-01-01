//! Board creation tools: route tracks (45°, 90° or rounded corners), place vias, draw the board outline
//! copper zones and keepouts, measure, place board parts.
//! Independent of the GUI toolkit.

use editor_core::copper::{BoardConnectivity, CopperItem, layer_bit};
use editor_core::route_check::Clash;
pub use editor_core::router::RouteMode;
use editor_core::router::Routed;
use model::*;

use crate::bend::{self, Posture};
pub use crate::bend::{Bend, Corners};
use crate::drawing::{Draw, Drawing};
use crate::hint::Hint;
use crate::interaction::SnapKeys;
use crate::measure::{BoardSnap, Clearance, Measure};
use crate::straighten_tool::StraightenTool;
use crate::tools::LineStyle;
use editor_core::DocCore;
use editor_core::clearance::Gap;
use editor_core::straighten::StraightenOptions;

mod area;
mod measuring;
mod placing;
mod route;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PcbTool {
    Select,
    Route,
    Via,
    /// Straighten and clean up existing tracks (click a track or drag a box).
    Straighten,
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
        PcbTool::Straighten,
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
            PcbTool::Straighten => "Tidy up",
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
                "Click a pad to start · click corners · ends on copper · V or L via to the next layer · Backspace one section back · / corner · Shift+Space style · Shift+M mode · Shift+A via at · Esc done"
            }
            PcbTool::Via => "Click to place a via · Esc done",
            PcbTool::Straighten => {
                "Click a track to tidy up · drag a box for several (Alt: touching), then Enter · Esc done"
            }
            PcbTool::Outline => "Click two corners of the board outline · Esc done",
            PcbTool::Zone => {
                "Click the zone's corners · click the first or last corner again to close · Backspace one back · Esc cancels"
            }
            PcbTool::Keepout => {
                "Click the keepout's corners · click the first or last corner again to close · Backspace one back · Esc cancels"
            }
            PcbTool::Cutout => {
                "Start inside a zone or keepout · click the cutout's corners · click the first or last corner again to cut · Backspace one back · Esc cancels"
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

/// Where the via of a layer change (L) goes while routing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", from = "SavedViaAt")]
pub enum ViaAt {
    /// The end of the leg being drawn: it follows the pointer until the click places both.
    #[default]
    Pointer,
    /// The leg's corner: the leg goes on from there to the pointer on the new layer. The
    /// pointer while the leg has no corner.
    Corner,
    /// The leg's start: all of the leg is on the new layer.
    Start,
}

impl ViaAt {
    pub const ALL: &[ViaAt] = &[ViaAt::Pointer, ViaAt::Corner, ViaAt::Start];

    pub fn label(self) -> &'static str {
        match self {
            ViaAt::Pointer => "Pointer",
            ViaAt::Corner => "Corner",
            ViaAt::Start => "Leg start",
        }
    }

    pub fn next(self) -> ViaAt {
        let i = Self::ALL.iter().position(|&v| v == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// [`ViaAt`] as saved: up to 0.13 `via_at_cursor`, whether it's the pointer.
#[derive(serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ViaAtName {
    Pointer,
    Corner,
    Start,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum SavedViaAt {
    AtPointer(bool),
    Name(ViaAtName),
}

impl From<SavedViaAt> for ViaAt {
    fn from(s: SavedViaAt) -> ViaAt {
        match s {
            SavedViaAt::AtPointer(true) | SavedViaAt::Name(ViaAtName::Pointer) => ViaAt::Pointer,
            SavedViaAt::Name(ViaAtName::Corner) => ViaAt::Corner,
            SavedViaAt::AtPointer(false) | SavedViaAt::Name(ViaAtName::Start) => ViaAt::Start,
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
    /// Where L while routing puts the via.
    #[serde(alias = "via_at_cursor")]
    pub via_at: ViaAt,
    /// Layers the via tool's vias join (blind and buried vias); through when the same or
    /// not on the board.
    pub via_span: [LayerId; 2],
    /// The net chosen for new zones, if one was; see [`PcbSettings::zone_net`] for the one
    /// they get.
    #[serde(skip)]
    pub zone_net: Option<String>,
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
    /// Options of the Straighten tool (stubs, loops, 45° corner chamfering).
    pub straighten: StraightenOptions,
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
            via_at: ViaAt::default(),
            via_span: [LayerId::TOP_COPPER, LayerId::BOTTOM_COPPER],
            zone_net: None,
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
            straighten: StraightenOptions::default(),
            rotation: Angle::ZERO,
            side: Side::Top,
        }
    }
}

impl PcbSettings {
    /// The net new zones get: the chosen one while the board has it, else GND (a sheet's
    /// own `/GND` when there is no global one), else the first net.
    pub fn zone_net<'a>(&self, copper: &'a BoardConnectivity) -> Option<&'a str> {
        let named = |name: &str| copper.net_index(name).map(|n| copper.nets[n as usize].as_str());
        let local = || copper.nets.iter().map(String::as_str).find(|n| n.ends_with("/GND"));
        (self.zone_net.as_deref().and_then(named))
            .or_else(|| named("GND"))
            .or_else(local)
            .or_else(|| copper.nets.first().map(String::as_str))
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

/// The active tool with its in-progress state.
#[derive(Clone, Debug)]
enum State {
    Select,
    Route(route::Route),
    Via(route::Via),
    /// Click-and-box straightening (the app drives it: [`PcbPlacer::straighten`]).
    Straighten(StraightenTool),
    Outline(area::Outline),
    Area(area::Area),
    Measure(measuring::Measuring),
    Text(placing::Typing),
    Draw(placing::Drawer),
    /// The board part placed.
    Place(Option<Id>),
    /// The image placed (`None` while the app asks for the file).
    Image(Option<crate::image_tool::ImagePlacing>),
}

impl State {
    fn new(tool: PcbTool) -> State {
        match tool {
            PcbTool::Select => State::Select,
            PcbTool::Route => State::Route(Default::default()),
            PcbTool::Via => State::Via(Default::default()),
            PcbTool::Straighten => State::Straighten(Default::default()),
            PcbTool::Outline => State::Outline(Default::default()),
            PcbTool::Zone => State::Area(area::Area::new(area::AreaKind::Zone)),
            PcbTool::Keepout => State::Area(area::Area::new(area::AreaKind::Keepout)),
            PcbTool::Cutout => State::Area(area::Area::new(area::AreaKind::Cutout)),
            PcbTool::Measure => State::Measure(Default::default()),
            PcbTool::Text => State::Text(Default::default()),
            PcbTool::Draw(draw) => State::Draw(placing::Drawer { draw, drawing: Drawing::default() }),
            PcbTool::Place => State::Place(None),
            PcbTool::Image => State::Image(None),
        }
    }

    fn tool(&self) -> PcbTool {
        match self {
            State::Select => PcbTool::Select,
            State::Route(_) => PcbTool::Route,
            State::Via(_) => PcbTool::Via,
            State::Straighten(_) => PcbTool::Straighten,
            State::Outline(_) => PcbTool::Outline,
            State::Area(a) => match a.kind {
                area::AreaKind::Zone => PcbTool::Zone,
                area::AreaKind::Keepout => PcbTool::Keepout,
                area::AreaKind::Cutout => PcbTool::Cutout,
            },
            State::Measure(_) => PcbTool::Measure,
            State::Text(_) => PcbTool::Text,
            State::Draw(d) => PcbTool::Draw(d.draw),
            State::Place(_) => PcbTool::Place,
            State::Image(_) => PcbTool::Image,
        }
    }
}

/// What the tools share, lent to the active one for a call ([`PcbPlacer::split`]).
struct Ctx<'a> {
    s: &'a mut PcbSettings,
    /// Which leg of a track comes first.
    posture: &'a mut Posture,
    /// Where the last click was refused for breaking a rule.
    refused: &'a mut Option<Point>,
    /// Add what breaks a rule, this once.
    force: bool,
}

impl Ctx<'_> {
    /// A click (or L) adds copper that breaks a rule: always (the setting) or this once
    /// ([`PcbPlacer::force`]; a double click sets it for its second click).
    fn allows_violations(&self) -> bool {
        self.s.allow_violations || self.force
    }

    /// Refuse a click at `p` that breaks rule `clash` (unless allowed or forced),
    /// remembering where for a double click.
    fn refuse(&mut self, clash: &Option<Clash>, p: Point) -> Result<(), String> {
        match clash {
            Some(c) if !self.allows_violations() => {
                *self.refused = Some(p);
                Err(format!("Not added: {} (a double click adds it anyway)", c.message))
            }
            _ => Ok(()),
        }
    }
}

/// The board's snap points for Measure and Draw, built again when the board changed.
fn board_snap<'a>(cache: &'a mut Option<BoardSnap>, doc: &DocCore) -> &'a BoardSnap {
    if cache.as_ref().is_none_or(|s| s.revision != doc.revision) {
        *cache = Some(BoardSnap::build(doc.project(), doc.revision));
    }
    cache.as_ref().expect("built above")
}

/// Active board tool and its in-progress state. Each tool's state and code is in a
/// module of its own ([`State`]); this dispatches to it and holds what they share.
#[derive(Clone, Debug)]
pub struct PcbPlacer {
    state: State,
    pub settings: PcbSettings,
    cursor: Option<Point>,
    /// The cursor is on copper of the active layer (Route), on a snap point (Draw).
    on_copper: bool,
    shown: Vec<PcbGhost>,
    /// Snap points of the board for the Measure and Draw tools (rebuilt on changes).
    snap: Option<BoardSnap>,
    /// The snapping keys held (grid only, fine grid, free): set by the app before
    /// [`PcbPlacer::hover`], which snaps to copper and object points only with
    /// [`SnapKeys::objects`]. (The fine grid and Ctrl are in the grid point it gets.)
    pub keys: SnapKeys,
    /// Add tracks and vias even where they break a rule, this once: set by the
    /// app around the call. DRC flags what it adds.
    pub force: bool,
    /// The click about to come is the second of a double click: it adds what the first
    /// was refused at the same point ([`PcbPlacer::click`]). Cleared by the click.
    pub again: bool,
    /// Where the last click was refused for breaking a rule.
    refused: Option<Point>,
    /// Automatic posture of the track leg being routed.
    posture: Posture,
}

impl Default for PcbPlacer {
    fn default() -> Self {
        PcbPlacer {
            state: State::Select,
            settings: PcbSettings::default(),
            cursor: None,
            on_copper: false,
            shown: Vec::new(),
            snap: None,
            keys: SnapKeys::default(),
            force: false,
            again: false,
            refused: None,
            posture: Posture::default(),
        }
    }
}

/// Where a click at `raw` (grid-snapped: `snapped`) attaches on `layer`: the nearest pad
/// or via center or track end within `tol`, else the center of a pad or via under the
/// cursor, else the middle of a straight track under (or within `tol` of) the cursor
/// across it, the snapped point along it, else the snapped point. Also the copper
/// there.
pub fn snap_to_copper(
    doc: &mut DocCore,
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
fn track_near(doc: &mut DocCore, raw: Point, layer: LayerId, tol: Coord) -> Option<(Id, Point, Point)> {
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
    /// The active tool's state and what the tools share, borrowed apart.
    fn split(&mut self) -> (&mut State, Ctx<'_>) {
        let ctx =
            Ctx { s: &mut self.settings, posture: &mut self.posture, refused: &mut self.refused, force: self.force };
        (&mut self.state, ctx)
    }

    pub fn tool(&self) -> PcbTool {
        self.state.tool()
    }

    pub fn is_placing(&self) -> bool {
        !matches!(self.state, State::Select)
    }

    pub fn in_progress(&self) -> bool {
        match &self.state {
            State::Route(r) => r.start.is_some(),
            State::Outline(o) => o.in_progress(),
            State::Area(a) => a.in_progress(),
            State::Draw(d) => d.drawing.in_progress(),
            State::Straighten(t) => t.is_engaged(),
            _ => false,
        }
    }

    /// The Straighten tool's state, when it is the active tool (the app drives its
    /// pointer, since it reads the views).
    pub fn straighten(&mut self) -> Option<&mut StraightenTool> {
        match &mut self.state {
            State::Straighten(t) => Some(t),
            _ => None,
        }
    }

    /// Net of the track being routed.
    pub fn routing_net(&self) -> Option<&str> {
        match &self.state {
            State::Route(r) => r.start.and(r.net.as_deref()),
            _ => None,
        }
    }

    /// Switch tools: what the old one had in progress goes. Placing a board part or an
    /// image again keeps what is placed.
    pub fn set_tool(&mut self, tool: PcbTool) {
        let from = self.tool();
        if tool == PcbTool::Place && from != PcbTool::Place {
            self.settings.rotation = Angle::ZERO;
            self.settings.side = Side::Top;
        }
        if tool == PcbTool::Text && from != PcbTool::Text {
            self.settings.rotation = Angle::ZERO;
        }
        let state = match std::mem::replace(&mut self.state, State::Select) {
            State::Place(part) if tool == PcbTool::Place => State::Place(part),
            State::Image(image) if tool == PcbTool::Image => State::Image(image),
            _ => State::new(tool),
        };
        self.state = state;
        self.on_copper = false;
        self.refused = None;
    }

    /// Switch the Measure tool between points and clearances. Returns the new mode's name.
    pub fn toggle_clearance(&mut self) -> &'static str {
        self.settings.clearance = !self.settings.clearance;
        if let State::Measure(m) = &mut self.state {
            m.clear();
        }
        if self.settings.clearance { "Measure clearances" } else { "Measure between points" }
    }

    /// The Measure tool's points.
    pub fn measure(&self) -> Option<&Measure> {
        match &self.state {
            State::Measure(m) => Some(&m.measure),
            _ => None,
        }
    }

    /// The objects the Measure tool's Clearance mode measures between.
    pub fn clearance(&self) -> Option<&Clearance> {
        match &self.state {
            State::Measure(m) => Some(&m.clearance),
            _ => None,
        }
    }

    /// The gap the Measure tool's Clearance mode shows.
    pub fn gap(&self) -> Option<&Gap> {
        match &self.state {
            State::Measure(m) => m.gap.as_ref(),
            _ => None,
        }
    }

    /// Start placing board part `part` (in the project library already).
    pub fn place(&mut self, part: Id) {
        self.set_tool(PcbTool::Place);
        self.state = State::Place(Some(part));
    }

    /// The board part the Place tool places.
    pub fn placing(&self) -> Option<Id> {
        match self.state {
            State::Place(part) => part,
            _ => None,
        }
    }

    /// The image the Image tool places.
    pub fn image(&self) -> Option<&crate::image_tool::ImagePlacing> {
        match &self.state {
            State::Image(image) => image.as_ref(),
            _ => None,
        }
    }

    pub fn image_mut(&mut self) -> Option<&mut crate::image_tool::ImagePlacing> {
        match &mut self.state {
            State::Image(image) => image.as_mut(),
            _ => None,
        }
    }

    /// The image the Image tool places, once the app has it (ignored for other tools).
    pub fn set_image(&mut self, placing: crate::image_tool::ImagePlacing) {
        if let State::Image(image) = &mut self.state {
            *image = Some(placing);
        }
    }

    /// Rotate the board part being placed by 90°.
    pub fn rotate(&mut self) {
        self.rotate_by(Angle::DEG90);
    }

    /// Rotate the board part, text or image being placed by `angle`.
    pub fn rotate_by(&mut self, angle: Angle) {
        if let State::Image(Some(image)) = &mut self.state {
            image.rotation = image.rotation.rotated_by(angle);
            return;
        }
        self.settings.rotation = self.settings.rotation.rotated_by(angle);
    }

    /// Put the board part or text being placed on the other side.
    pub fn flip(&mut self) {
        let s = &mut self.settings;
        match &mut self.state {
            State::Image(image) => {
                // On the other side, mirrored so that it reads from there.
                s.image_layer = s.image_layer.other_side();
                if let Some(image) = image {
                    image.mirror = !image.mirror;
                }
            }
            State::Text(_) => s.text_layer = s.text_layer.other_side(),
            State::Draw(_) => s.line_layer = s.line_layer.other_side(),
            _ => {
                s.side = match s.side {
                    Side::Top => Side::Bottom,
                    Side::Bottom => Side::Top,
                }
            }
        }
    }

    /// `/`: the arc being drawn goes the other way round.
    pub fn flip_arc(&mut self) {
        if let State::Draw(d) = &mut self.state {
            d.drawing.flip_arc(d.draw);
        }
    }

    /// `/`: flip which leg comes first.
    pub fn toggle_posture(&mut self) {
        bend::flip(&mut self.settings.bend, &mut self.posture);
    }

    /// Switch to the next corner style (route tool only). Returns its name.
    pub fn next_corners(&mut self) -> Option<&'static str> {
        if !matches!(self.state, State::Route(_)) {
            return None;
        }
        self.settings.corners = self.settings.corners.next_in(Corners::TRACK);
        Some(self.settings.corners.label())
    }

    /// Escape: end the track being routed, or leave the tool. Returns true if the tool
    /// was left.
    pub fn escape(&mut self) -> bool {
        let (state, ctx) = self.split();
        let handled = match state {
            State::Measure(m) => m.escape(&ctx),
            State::Route(r) => r.escape(),
            State::Draw(d) => d.escape(),
            State::Outline(o) => o.escape(),
            State::Area(a) => a.escape(),
            State::Straighten(t) => t.cancel(),
            _ => false,
        };
        if handled {
            return false;
        }
        self.set_tool(PcbTool::Select);
        true
    }

    /// Widen (`steps` > 0) or narrow the Route tool's tracks by `steps` steps of
    /// [`width_step`], from the width it lays now. Returns the new width (`None` for
    /// another tool).
    pub fn step_width(&mut self, doc: &DocCore, steps: i32) -> Option<Coord> {
        if !matches!(self.state, State::Route(_)) || steps == 0 {
            return None;
        }
        let min = doc.project().board.rules.min_track_width;
        let w = (0..steps.unsigned_abs()).fold(self.track_width(doc), |w, _| width_step(w, steps > 0, min));
        self.settings.width = Some(w);
        Some(w)
    }

    /// The width the Route tool lays now: its own, else the routed net's class's (the
    /// design rules' before a track is started or for a net without a class).
    pub fn track_width(&self, doc: &DocCore) -> Coord {
        let net = match &self.state {
            State::Route(r) => r.net.as_deref(),
            _ => None,
        };
        route::track_width(&self.settings, doc, net)
    }

    /// Switch to the next copper layer, after the one an armed via goes to (see
    /// [`PcbPlacer::go_to_layer`]).
    pub fn next_layer(&mut self, doc: &mut DocCore) {
        let layers: Vec<LayerId> = doc.project().board.copper_layers().map(|l| l.id).collect();
        let cur = self.via_to().unwrap_or(self.settings.layer);
        let i = layers.iter().position(|&l| l == cur).unwrap_or(0);
        if let Some(&next) = layers.get((i + 1) % layers.len().max(1)) {
            self.go_to_layer(doc, next);
        }
    }

    /// Switch to copper layer `to` (nothing if the board doesn't have it). While routing,
    /// the leg being drawn gets a via to it that the click places (see
    /// [`route::Route::go_to_layer`]).
    pub fn go_to_layer(&mut self, doc: &mut DocCore, to: LayerId) {
        if !doc.project().board.copper_layers().any(|l| l.id == to) {
            return;
        }
        let cursor = self.cursor;
        let (state, mut ctx) = self.split();
        if let State::Route(r) = state
            && r.go_to_layer(&mut ctx, doc, cursor, to)
        {
            return;
        }
        self.settings.layer = to;
    }

    /// Backspace: take back the last section of the track being routed (see
    /// [`route::Route::step_back`]), or the last corner or line of what is being drawn.
    /// False when nothing is.
    pub fn step_back(&mut self, doc: &mut DocCore) -> Result<bool, String> {
        let cursor = self.cursor;
        let (state, mut ctx) = self.split();
        match state {
            State::Route(r) => r.step_back(&mut ctx, doc, cursor),
            State::Draw(d) => d.drawing.step_back(doc),
            State::Area(a) => Ok(a.step_back()),
            State::Outline(o) => Ok(o.escape()),
            _ => Ok(false),
        }
    }

    /// A click (or L) adds copper that breaks a rule: always (the setting) or this once
    /// ([`PcbPlacer::force`]; a double click sets it for its second click).
    pub fn allows_violations(&self) -> bool {
        self.settings.allow_violations || self.force
    }

    /// The layer the via on the leg being drawn goes to (L armed it).
    pub fn via_to(&self) -> Option<LayerId> {
        match &self.state {
            State::Route(r) => r.via_to(),
            _ => None,
        }
    }

    /// The status bar's hint: the tool's usage, or what the copper at the pointer runs
    /// into.
    pub fn status_hint(&self, doc: &DocCore) -> Hint {
        let armed = self.via_to().map(|l| {
            let board = &doc.project().board;
            board.layers.iter().find(|x| x.id == l).map_or(format!("{l:?}"), |x| x.name.clone())
        });
        let short = self.stopped_short().and_then(|r| r.blocked.as_ref());
        let tool = self.tool();
        match self.clash() {
            None if let Some(layer) = armed => Hint::new(format!(
                "Via to {layer} at the leg's {} · click places both · L next layer · Esc removes the via",
                match self.settings.via_at {
                    ViaAt::Pointer => "end",
                    ViaAt::Corner => "corner (its end without one)",
                    ViaAt::Start => "start",
                }
            )),
            None if let Some(c) = short => Hint::warn(format!("Stops short: {} · click adds up to there", c.message)),
            Some(c) if !self.allows_violations() => {
                Hint::warn(format!("Can't add here: {} · double-click adds it anyway", c.message))
            }
            Some(c) => Hint::warn(format!("Violation: {}", c.message)),
            None if tool == PcbTool::Measure && self.settings.clearance => Hint::new(crate::measure::CLEARANCE_HINT),
            None if tool == PcbTool::Route => {
                let wheel = if cfg!(target_os = "macos") { "⌘+wheel" } else { "Ctrl+wheel" };
                Hint::new(format!("{} · {wheel} width", tool.hint()))
            }
            None => Hint::new(tool.hint()),
        }
    }

    /// The rule the copper at the cursor would break (route leg or via).
    pub fn clash(&self) -> Option<&Clash> {
        match &self.state {
            State::Route(r) => r.clash.as_ref(),
            State::Via(v) => v.clash.as_ref(),
            _ => None,
        }
    }

    /// A route leg is being shoved: the document holds its pushes as a preview. Else the
    /// app drops any (see [`DocCore::drop_route_preview`]).
    pub fn wants_route_preview(&self) -> bool {
        matches!(&self.state, State::Route(r) if r.start.is_some()) && self.settings.route_mode == RouteMode::Shove
    }

    /// Where the router stopped short of the pointer (Walk around mode).
    pub fn stopped_short(&self) -> Option<&Routed> {
        match &self.state {
            State::Route(r) => r.stopped_short(&self.settings),
            _ => None,
        }
    }

    /// The raw (unsnapped) cursor, `pixel` nm a screen point: decides which leg of a
    /// track comes first (automatic posture).
    pub fn steer(&mut self, raw: Point, pixel: f64) {
        self.posture.track(raw, pixel, self.settings.corners);
    }

    /// Where the next click goes (snapped: the footprint being placed, a track's next
    /// point, a via), for the position readout; `None` for the Select tool.
    pub fn position(&self) -> Option<Point> {
        self.cursor.filter(|_| self.is_placing() && self.tool() != PcbTool::Straighten)
    }

    /// Track the cursor: `raw` position and grid-snapped position. Routing snaps to
    /// copper within `tol` (a few pixels), Measure and Draw to the board's points.
    pub fn hover(&mut self, doc: &mut DocCore, p: Option<(Point, Point)>, tol: Coord) {
        let Some((raw, snapped)) = p else {
            self.cursor = None;
            if let State::Measure(m) = &mut self.state {
                m.leave();
            }
            return;
        };
        let objects = self.keys.objects();
        let mut snap = self.snap.take();
        let (state, mut ctx) = self.split();
        let (q, on) = match state {
            State::Route(r) => r.hover(&mut ctx, doc, (raw, snapped), tol, objects),
            State::Measure(m) => (m.hover(&ctx, doc, &mut snap, (raw, snapped), tol, objects), false),
            State::Draw(d) => {
                let (q, on) = board_snap(&mut snap, doc).snap(raw, snapped, tol, objects);
                d.drawing.hover(d.draw, Some(q));
                (q, on)
            }
            State::Via(v) => {
                v.update_clash(&ctx, doc, snapped);
                (snapped, false)
            }
            _ => (snapped, false),
        };
        self.snap = snap;
        self.cursor = Some(q);
        self.on_copper = on;
    }

    /// A click at the current cursor (see [`PcbPlacer::hover`]). Returns true when a
    /// track, area or drawing was finished. The second click of a double click
    /// ([`PcbPlacer::again`]) where the first was refused adds it anyway.
    pub fn click(&mut self, doc: &mut DocCore) -> Result<bool, String> {
        let again = std::mem::take(&mut self.again);
        let Some(p) = self.cursor else { return Ok(false) };
        let forced = again && self.refused == Some(p);
        self.refused = None;
        let force = self.force;
        self.force |= forced;
        let (state, mut ctx) = self.split();
        let r = match state {
            State::Select | State::Straighten(_) => Ok(false),
            State::Route(r) => r.click(&mut ctx, doc, p),
            State::Via(v) => v.click(&mut ctx, doc, p),
            State::Outline(o) => o.click(doc, p),
            State::Area(a) => a.click(&ctx, doc, p),
            State::Measure(m) => m.click(&ctx, doc, p),
            State::Text(t) => t.click(&ctx, p),
            State::Draw(d) => d.click(&ctx, doc, p),
            State::Place(part) => placing::place_click(&ctx, doc, *part, p),
            State::Image(image) => placing::image_click(&ctx, doc, image.as_ref(), p),
        };
        self.force = force;
        r
    }

    /// The zone or keepout the cutout being drawn cuts into.
    pub fn cut_into(&self) -> Option<ObjectId> {
        match &self.state {
            State::Area(a) => a.cut_into(),
            _ => None,
        }
    }

    /// Net of the zone being drawn.
    pub fn zone_net<'a>(&self, copper: &'a BoardConnectivity) -> Option<&'a str> {
        match &self.state {
            State::Area(a) if a.kind == area::AreaKind::Zone && a.in_progress() => self.settings.zone_net(copper),
            _ => None,
        }
    }

    /// What to preview at the cursor.
    pub fn ghosts(&self, doc: &DocCore) -> Vec<PcbGhost> {
        let Some(p) = self.cursor else { return Vec::new() };
        let s = &self.settings;
        let mut g = Vec::new();
        match &self.state {
            State::Select | State::Measure(_) | State::Straighten(_) => {}
            State::Route(r) => r.ghosts((s, &self.posture), doc, p, self.on_copper, &mut g),
            State::Via(v) => v.ghosts(doc, p, &mut g),
            State::Outline(o) => o.ghosts(p, &mut g),
            State::Area(a) => a.ghosts(s, p, &mut g),
            State::Text(_) => placing::Typing::ghosts(s, p, &mut g),
            State::Draw(d) => d.ghosts(s, p, self.on_copper, &mut g),
            State::Place(part) => placing::place_ghosts(s, *part, p, &mut g),
            State::Image(image) => placing::image_ghosts(s, image.as_ref(), p, &mut g),
        }
        g
    }

    /// The text a click of the Text tool placed: the shell starts editing it
    /// ([`crate::ViewSet::begin_new_text`]).
    pub fn take_new_text(&mut self) -> Option<crate::text_edit::NewText> {
        match &mut self.state {
            State::Text(t) => t.new.take(),
            _ => None,
        }
    }

    /// Ghosts to show, if they changed since the last call.
    pub fn take_preview(&mut self, doc: &DocCore) -> Option<Vec<PcbGhost>> {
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

/// The corners of a leg (arcs as their chords), from its start.
fn chord_points(start: Point, leg: &[(Point, Point, Option<Point>)]) -> Vec<Point> {
    std::iter::once(start).chain(leg.iter().map(|s| s.1)).collect()
}
