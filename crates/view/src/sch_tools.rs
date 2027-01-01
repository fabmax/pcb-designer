//! Schematic creation tools: wires, buses, bus entries, net labels, power ports, junctions
//! and part placement, with a ghost preview under the cursor. Independent of the GUI
//! toolkit.

use editor_core::connectivity::{Connectivity, on_segment_inside};
use editor_core::straighten::StraightenOptions;
use editor_core::{Command, bus};
use model::*;

use crate::bend::{self, Bend, Corners, Posture};
use crate::drawing::{Draw, Drawing, Style};
use crate::step_back;
use crate::straighten_tool::StraightenTool;
use crate::tools::{LineStyle, increment_name};
use crate::view::View;
use editor_core::DocCore;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SchTool {
    Select,
    Wire,
    Bus,
    BusEntry,
    /// Straighten and clean up existing wires and buses (click a wire or drag a box).
    Straighten,
    Label,
    Power,
    Junction,
    /// No-connect flags on pin ends.
    NoConnect,
    /// Power flags on wires and pin ends.
    PowerFlag,
    /// Free text: a click starts typing it in place.
    Text,
    /// Drawings on the sheet: lines, rectangles, circles, arcs, polygons (no electrical
    /// meaning).
    Draw(Draw),
    /// Place parts (see [`SchPlacer::placing`]).
    Place,
    /// Place the symbol of a new sheet (see [`SchPlacer::place_sheet`]).
    Sheet,
    /// Add and remove simulation probes (handled by the app: it knows the analysis; see
    /// [`crate::sim_overlay::probe_target`]).
    Probe,
    /// Place an image (see [`SchPlacer::image`]); the app asks for the file.
    Image,
}

impl SchTool {
    /// Tools offered in the toolbar (placement starts from the library).
    pub const BAR: &[SchTool] = &[
        SchTool::Select,
        SchTool::Wire,
        SchTool::Bus,
        SchTool::BusEntry,
        SchTool::Straighten,
        SchTool::Power,
        SchTool::Label,
        SchTool::NoConnect,
        SchTool::PowerFlag,
        SchTool::Junction,
        SchTool::Text,
        SchTool::Draw(Draw::Line),
    ];

    pub fn label(self) -> &'static str {
        match self {
            SchTool::Select => "Select",
            SchTool::Wire => "Wire",
            SchTool::Bus => "Bus",
            SchTool::BusEntry => "Bus entry",
            SchTool::Straighten => "Tidy up",
            SchTool::Label => "Label",
            SchTool::Power => "Power",
            SchTool::Junction => "Junction",
            SchTool::NoConnect => "No connect",
            SchTool::PowerFlag => "Power flag",
            SchTool::Text => "Text",
            SchTool::Draw(d) => d.label(),
            SchTool::Place => "Place",
            SchTool::Sheet => "Sheet",
            SchTool::Probe => "Probe",
            SchTool::Image => "Image",
        }
    }

    /// Usage hint for the toolbar.
    pub fn hint(self) -> &'static str {
        match self {
            SchTool::Select => "Click/box to select · drag to move (wires follow) · R rotate · X mirror · Del delete",
            SchTool::Wire => {
                "Click to start · click corners · ends on a pin or wire · / corner direction · Shift+Space style · Backspace one section back · Esc done"
            }
            SchTool::Bus => {
                "Click to start · click corners · ends on a bus · / corner direction · Shift+Space style · Backspace one section back · Esc done (asks for a name)"
            }
            SchTool::BusEntry => "Click on a bus to place an entry · R rotate · X mirror · Esc done",
            SchTool::Straighten => {
                "Click a wire or bus to tidy up · drag a box for several (Alt: touching), then Enter · Esc done"
            }
            SchTool::Label | SchTool::Power => "Click to place · R rotate · Esc done",
            SchTool::Junction => "Click to place a junction · Esc done",
            SchTool::NoConnect => "Click a pin end to mark it unconnected on purpose · Esc done",
            SchTool::PowerFlag => "Click a wire or pin to mark its net as powered from elsewhere · R rotate · Esc done",
            SchTool::Text => "Click to place, then type · Shift+Enter new line · Enter done · Esc cancel · R rotate",
            SchTool::Draw(d) => d.hint(),
            SchTool::Place => "Click to place · R rotate · X mirror · Esc done",
            SchTool::Sheet => "Click to place the sheet's top left corner · Esc cancels",
            SchTool::Image => "Click to place · R rotate · X mirror · Esc done",
            SchTool::Probe => {
                "Click a net for its voltage, drag to another for the difference · a pin for its current · Alt-click a part for its power · again removes · Esc done"
            }
        }
    }
}

/// The part being placed by [`SchTool::Place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placing {
    pub part: Id,
    /// Component whose remaining units are being placed (multi-unit parts).
    pub component: Option<Id>,
    /// Unit placed by the next click.
    pub unit: u32,
    /// Placing the units an earlier placement left out ([`SchPlacer::place_remaining`]):
    /// the tool goes back to select after the last one, not on to a new component.
    pub remaining: bool,
}

/// Properties of newly placed objects (editable in the side panel). The style choices are
/// remembered across sessions ([`crate::tool_memory`]); skipped fields are not.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SchSettings {
    /// Name of the next net label; auto-incremented after each placement.
    #[serde(skip)]
    pub label: String,
    /// Local, global or hierarchical (the power tool places power ports).
    pub label_kind: LabelKind,
    /// Shape of global and hierarchical labels.
    pub shape: LabelShape,
    #[serde(skip)]
    pub power: String,
    /// Glyph of new power ports; `None`: the one the name suggests.
    pub power_style: Option<PowerStyle>,
    #[serde(skip)]
    pub rotation: Angle,
    #[serde(skip)]
    pub mirror: bool,
    /// Corner style of wires and buses.
    pub corners: Corners,
    /// Which leg of a wire comes first (`/` flips it).
    pub bend: Bend,
    /// Direction of new bus entries.
    pub entry: EntryDir,
    /// Cap height and alignment of new texts.
    pub text_size: Coord,
    pub text_align: HAlign,
    /// Width and style of new drawings: lines solid or dashed, other shapes filled or not.
    pub line_width: Coord,
    pub line: LineStyle,
    pub fill: bool,
    /// Corner radius of new rectangles (0: square corners).
    pub rect_radius: Coord,
    /// Options of the Straighten tool (stubs, loops).
    pub straighten: StraightenOptions,
}

impl Default for SchSettings {
    fn default() -> Self {
        SchSettings {
            label: "NET1".into(),
            label_kind: LabelKind::Local,
            shape: LabelShape::Input,
            power: "GND".into(),
            power_style: None,
            rotation: Angle::ZERO,
            mirror: false,
            corners: Corners::Deg90,
            bend: Bend::Auto,
            entry: EntryDir::UpRight,
            text_size: 1_270_000,
            text_align: HAlign::Left,
            line_width: 200_000,
            line: LineStyle::default(),
            fill: false,
            rect_radius: 0,
            straighten: StraightenOptions::default(),
        }
    }
}

/// Common power port names offered in the side panel.
pub const POWER_NAMES: &[&str] = &["GND", "+3V3", "+5V", "+12V", "VCC", "VDD", "VBUS", "AGND"];

/// Something a tool would create, drawn by [`crate::View::set_preview`].
#[derive(Clone, Debug, PartialEq)]
pub enum SchGhost {
    Wire(Point, Point),
    Bus(Point, Point),
    /// A bus entry's bus end and direction.
    Entry(Point, EntryDir),
    Junction(Point),
    NoConnect(Point),
    PowerFlag(Point, Angle),
    Label(NetLabel),
    Symbol {
        part: Id,
        component: Option<Id>,
        unit: u32,
        transform: Transform,
    },
    /// The cursor is on a connection point (a wire would end there).
    Target(Point),
    /// An image being placed.
    Image {
        svg: std::sync::Arc<String>,
        at: Placement,
    },
    /// A new sheet's symbol.
    Sheet {
        rect: Rect,
        name: String,
    },
    /// Where a new text goes.
    Text(Text),
    /// A drawing being drawn.
    Shape(Shape),
}

/// A name the editor asks for after drawing (see [`SchPlacer::take_prompt`]). Answering
/// adds a label ([`SchPrompt::label`]).
#[derive(Clone, Debug, PartialEq)]
pub enum SchPrompt {
    /// A new bus has no name; its label goes to `pos` on `sheet`.
    BusName { sheet: Id, pos: Point, rotation: Angle },
    /// An unnamed net leaves bus `bus` through an entry; its label goes to `pos`.
    EntryNet {
        bus: String,
        /// The bus's members, and for each how many labels name it already (its wires
        /// elsewhere: a signal leaving the bus and arriving somewhere has two).
        members: Vec<String>,
        uses: Vec<usize>,
        sheet: Id,
        pos: Point,
        rotation: Angle,
    },
}

impl SchPrompt {
    /// Why `name` can't be the answer, if it can't.
    pub fn check(&self, name: &str) -> Result<(), String> {
        let name = name.trim();
        match self {
            _ if name.is_empty() => Err("Enter a name".into()),
            SchPrompt::BusName { .. } if !bus::is_bus_name(name) => {
                Err("Not a bus name: use D[0..7], {SDA SCL} or I2C{SDA SCL}".into())
            }
            SchPrompt::EntryNet { .. } if bus::is_bus_name(name) => Err("A signal name, not a bus name".into()),
            _ => Ok(()),
        }
    }

    /// The command adding the label `name`.
    pub fn label(&self, name: &str) -> Result<Command, String> {
        self.check(name)?;
        let (SchPrompt::BusName { sheet, pos, rotation } | SchPrompt::EntryNet { sheet, pos, rotation, .. }) = self;
        Ok(Command::AddLabel {
            sheet: Some(*sheet),
            pos: *pos,
            name: name.trim().to_string(),
            kind: LabelKind::Local,
            shape: LabelShape::default(),
            style: None,
            rotation: *rotation,
        })
    }
}

/// Direction of an axis-aligned vector as a label rotation (`None` if diagonal or zero).
fn axis_rotation(d: Point) -> Option<Angle> {
    match (d.x.signum(), d.y.signum()) {
        (1, 0) => Some(Angle::ZERO),
        (0, 1) => Some(Angle::DEG90),
        (-1, 0) => Some(Angle::deg(180.0)),
        (0, -1) => Some(Angle::DEG270),
        _ => None,
    }
}

fn prompt_for(project: &Project, conn: &Connectivity, finished: &[ObjectId], grid: Coord) -> Option<SchPrompt> {
    let s = &project.schematic;
    // A new bus without a name: label the middle of its longest new segment.
    let new_bus: Vec<&BusWire> = finished
        .iter()
        .filter_map(|id| if let ObjectId::BusWire(w) = id { s.bus_wires.get(*w) } else { None })
        .collect();
    if let Some(&first) = new_bus.first() {
        if !conn.bus_of(ObjectId::BusWire(first.id)).is_some_and(|b| b.name.is_empty()) {
            return None;
        }
        let w = new_bus.iter().max_by_key(|w| (w.b - w.a).length() as i64)?;
        let rotation = match axis_rotation(w.b - w.a) {
            Some(r) if r == Angle::ZERO || r == Angle::deg(180.0) => Angle::ZERO,
            Some(_) => Angle::DEG90,
            None => Angle::ZERO,
        };
        let mid = Point::new((w.a.x + w.b.x) / 2, (w.a.y + w.b.y) / 2);
        let snapped = if grid > 0 {
            Point::new(
                (mid.x as f64 / grid as f64).round() as Coord * grid,
                (mid.y as f64 / grid as f64).round() as Coord * grid,
            )
        } else {
            mid
        };
        let on = snapped == w.a || snapped == w.b || on_segment_inside(snapped, w.a, w.b);
        return Some(SchPrompt::BusName { sheet: w.sheet, pos: if on { snapped } else { mid }, rotation });
    }

    // An unnamed net now reaching a bus entry: offer the bus's members.
    for &id in finished {
        let Some(net) = conn.net_of(id) else { continue };
        if net.named || (net.wires.is_empty() && net.pins.is_empty()) {
            continue;
        }
        for &e in &net.entries {
            let Some(entry) = s.bus_entries.get(e) else { continue };
            let Some(bus) = conn.bus_of(ObjectId::BusEntry(e)) else { continue };
            if bus.members.is_empty() {
                continue;
            }
            // On the wire leaving the entry, a grid step away from it.
            let end = entry.wire_end();
            let leaving = net.wires.iter().filter_map(|&w| s.wires.get(w)).find_map(|w| {
                let other = if w.a == end {
                    w.b
                } else if w.b == end {
                    w.a
                } else {
                    return None;
                };
                let rotation = axis_rotation(other - end)?;
                let len = (other - end).length();
                let step = (BusEntry::SIZE as f64).min(len);
                let d = other - end;
                let pos = end + Point::new((d.x as f64 * step / len) as Coord, (d.y as f64 * step / len) as Coord);
                Some((pos, rotation))
            });
            let (pos, rotation) = leaving
                .unwrap_or_else(|| (end, if entry.dir.offset().x >= 0 { Angle::ZERO } else { Angle::deg(180.0) }));
            // Labels naming each member that this sheet can see (members are label names).
            let visible = |l: &&NetLabel| l.kind.is_global() || l.sheet == entry.sheet;
            let uses =
                bus.members.iter().map(|m| s.labels.iter().filter(visible).filter(|l| l.name == *m).count()).collect();
            return Some(SchPrompt::EntryNet {
                bus: bus.name.clone(),
                members: bus.members.clone(),
                uses,
                sheet: entry.sheet,
                pos,
                rotation,
            });
        }
    }
    None
}

/// Id of ghost objects (never in a project).
const GHOST_ID: Id = Id::from_u128(0);

/// What a click did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    /// Created objects.
    pub objects: Vec<ObjectId>,
    /// The wire chain ended.
    pub finished: bool,
    /// A text to type in place: the shell starts editing it
    /// ([`crate::ViewSet::begin_new_text`]).
    pub text: Option<crate::text_edit::NewText>,
}

/// A click of the wire or bus being drawn: what it added.
#[derive(Clone, Debug)]
struct Leg {
    points: Vec<Point>,
    /// Its undo step.
    undo: Option<u64>,
    /// How many objects [`SchPlacer::chain`] had before.
    chain: usize,
}

/// Active schematic tool and its in-progress state.
#[derive(Clone, Debug)]
pub struct SchPlacer {
    tool: SchTool,
    /// The sheet the tool works on (`None`: the root sheet). The app sets it to the sheet
    /// of the view the pointer is in.
    pub sheet: Option<Id>,
    pub settings: SchSettings,
    pub placing: Option<Placing>,
    /// Name of the sheet placed by [`SchTool::Sheet`].
    pub new_sheet: Option<String>,
    /// Start of the wire segment being drawn.
    start: Option<Point>,
    /// Wires or bus wires of the chain being drawn.
    chain: Vec<ObjectId>,
    /// Its clicks so far, for Backspace.
    legs: Vec<Leg>,
    /// Objects of finished chains and placed entries, for [`SchPlacer::take_prompt`].
    finished: Vec<ObjectId>,
    cursor: Option<Point>,
    /// The cursor is on a connection point.
    on_target: bool,
    /// Ghosts currently shown.
    shown: Vec<SchGhost>,
    /// Automatic posture of the wire leg being drawn.
    posture: Posture,
    /// The shape being drawn (drawing tools).
    drawing: Drawing,
    /// The image placed by [`SchTool::Image`] (`None` while the app asks for the file).
    pub image: Option<crate::image_tool::ImagePlacing>,
    /// Active click-and-box state of [`SchTool::Straighten`].
    pub straighten: StraightenTool,
}

impl Default for SchPlacer {
    fn default() -> Self {
        SchPlacer {
            tool: SchTool::Select,
            sheet: None,
            settings: SchSettings::default(),
            placing: None,
            new_sheet: None,
            start: None,
            chain: Vec::new(),
            legs: Vec::new(),
            finished: Vec::new(),
            cursor: None,
            on_target: false,
            shown: Vec::new(),
            posture: Posture::default(),
            image: None,
            drawing: Drawing::default(),
            straighten: StraightenTool::default(),
        }
    }
}

/// Is `p` a connection point on `sheet`: a pin, sheet pin, wire end or wire interior,
/// label, junction or a bus entry's wire end?
pub fn connects(project: &Project, conn: &Connectivity, sheet: Id, p: Point) -> bool {
    let s = &project.schematic;
    let pin_here = |symbol: Id| s.symbols.get(symbol).is_some_and(|i| i.sheet == sheet);
    s.wires.iter().any(|w| w.sheet == sheet && (w.a == p || w.b == p || on_segment_inside(p, w.a, w.b)))
        || s.labels.iter().any(|l| l.sheet == sheet && l.pos == p)
        || s.junctions.iter().any(|j| j.sheet == sheet && j.pos == p)
        || s.bus_entries.iter().any(|e| e.sheet == sheet && e.wire_end() == p)
        || conn.nets.iter().any(|n| n.pins.iter().any(|pin| pin.pos == p && pin_here(pin.symbol)))
        || s.children(sheet).any(|c| s.sheet_symbol(c.id).is_some_and(|(_, pins)| pins.iter().any(|pin| pin.pos == p)))
}

/// Is `p` on a bus on `sheet`: a bus wire's end or interior, or a bus entry's bus end?
pub fn on_bus(project: &Project, sheet: Id, p: Point) -> bool {
    let s = &project.schematic;
    s.bus_wires.iter().any(|w| w.sheet == sheet && (w.a == p || w.b == p || on_segment_inside(p, w.a, w.b)))
        || s.bus_entries.iter().any(|e| e.sheet == sheet && e.pos == p)
}

/// Where `raw` snaps for a tool connecting to wires (`bus`: to buses) on `sheet`, `tol`
/// the snap radius (a few screen points): the nearest connection point within `tol`
/// (pin end, wire end, label or power port, junction, bus entry end, sheet pin), else
/// the grid point `grid` projected onto a wire under the pointer (off-grid wires have no
/// grid point on them), else `grid`. Candidates come from the R-tree of `view`, the sheet's view.
pub fn snap_to_connection(project: &Project, view: &View, raw: Point, grid: Point, tol: Coord, bus: bool) -> Point {
    let s = &project.schematic;
    let near = view.index.in_rect(Rect::around(raw, tol), true);
    let mut points = Vec::new();
    let mut segments = Vec::new();
    for id in near {
        match id {
            ObjectId::Wire(i) if !bus => {
                if let Some(w) = s.wires.get(i) {
                    points.extend([w.a, w.b]);
                    segments.push((w.a, w.b));
                }
            }
            ObjectId::BusWire(i) if bus => {
                if let Some(w) = s.bus_wires.get(i) {
                    points.extend([w.a, w.b]);
                    segments.push((w.a, w.b));
                }
            }
            ObjectId::BusEntry(i) => {
                if let Some(e) = s.bus_entries.get(i) {
                    points.push(if bus { e.pos } else { e.wire_end() });
                }
            }
            ObjectId::Label(i) if !bus => points.extend(s.labels.get(i).map(|l| l.pos)),
            ObjectId::Junction(i) if !bus => points.extend(s.junctions.get(i).map(|j| j.pos)),
            ObjectId::Symbol(i) if !bus => points.extend(editor_core::query::pin_points(project, i)),
            ObjectId::Sheet(child) => {
                if let Some((_, pins)) = s.sheet_symbol(child) {
                    points.extend(pins.iter().map(|p| p.pos));
                }
            }
            _ => {}
        }
    }
    let dist = |p: Point| (p - raw).length();
    if let Some(p) = points.into_iter().filter(|&p| dist(p) <= tol as f64).min_by(|&a, &b| dist(a).total_cmp(&dist(b)))
    {
        return p;
    }
    segments
        .into_iter()
        .map(|(a, b)| (editor_core::copper::point_seg_dist(raw, a, b), a, b))
        .filter(|&(d, ..)| d <= tol as f64)
        .min_by(|x, y| x.0.total_cmp(&y.0))
        .map_or(grid, |(_, a, b)| crate::pcb_tools::on_segment(grid, a, b))
}

/// Is `p` a connection point on `sheet` of `core` as it is now (see [`connects`])?
pub fn connects_now(core: &mut DocCore, sheet: Id, p: Point) -> bool {
    core.update_connectivity(false);
    connects(core.project(), core.connectivity(), sheet, p)
}

impl SchPlacer {
    pub fn tool(&self) -> SchTool {
        self.tool
    }

    pub fn is_placing(&self) -> bool {
        self.tool != SchTool::Select
    }

    /// A wire, drawing or straighten drag box is half-done.
    pub fn in_progress(&self) -> bool {
        self.start.is_some()
            || self.drawing.in_progress()
            || (self.tool == SchTool::Straighten && self.straighten.is_engaged())
    }

    pub fn set_tool(&mut self, tool: SchTool) {
        self.end_chain();
        self.drawing.clear();
        self.straighten.reset();
        self.tool = tool;
        self.on_target = false;
        if tool != SchTool::Place {
            self.placing = None;
        }
        if tool != SchTool::Sheet {
            self.new_sheet = None;
        }
        if tool != SchTool::Image {
            self.image = None;
        }
        if matches!(tool, SchTool::Label | SchTool::Power | SchTool::PowerFlag | SchTool::Place) {
            self.settings.rotation = Angle::ZERO;
            self.settings.mirror = false;
        }
    }

    /// Start placing `part` (imported into the project already).
    pub fn place(&mut self, part: Id) {
        self.set_tool(SchTool::Place);
        self.placing = Some(Placing { part, component: None, unit: 0, remaining: false });
    }

    /// Start placing the units of `component` that aren't on the schematic, one per
    /// click; returns false when there are none.
    pub fn place_remaining(&mut self, project: &Project, component: Id) -> bool {
        let Some(c) = project.schematic.components.get(component) else { return false };
        let Some(&unit) = editor_core::erc::unplaced(project, component).first() else { return false };
        self.set_tool(SchTool::Place);
        self.placing = Some(Placing { part: c.part, component: Some(component), unit, remaining: true });
        true
    }

    /// Start placing the symbol of a new sheet named `name` on [`Self::sheet`]. One click
    /// adds the sheet ([`Command::AddSheet`]); the tool then returns to select.
    pub fn place_sheet(&mut self, name: String) {
        self.set_tool(SchTool::Sheet);
        self.new_sheet = Some(name);
    }

    /// Work on `sheet` from now on; a wire being drawn on another sheet ends. Returns the
    /// sheet worked on before if it changed: the app clears the preview in its view.
    pub fn set_sheet(&mut self, sheet: Id) -> Option<Id> {
        if self.sheet == Some(sheet) {
            return None;
        }
        self.end_chain();
        self.drawing.clear();
        self.cursor = None;
        self.on_target = false;
        self.shown.clear();
        self.sheet.replace(sheet)
    }

    /// The sheet the tool works on.
    pub fn sheet_in(&self, project: &Project) -> Id {
        self.sheet.or(project.schematic.root_sheet()).unwrap_or(Id::from_u128(0))
    }

    pub fn rotate(&mut self) {
        if let (SchTool::Image, Some(image)) = (self.tool, &mut self.image) {
            image.rotate();
            return;
        }
        if self.tool == SchTool::BusEntry {
            // Counter-clockwise, like rotating placed objects.
            self.settings.entry = EntryDir::of_offset(self.settings.entry.offset().rotated(Angle::DEG90));
            return;
        }
        self.settings.rotation = self.settings.rotation.rotated_by(Angle::DEG90);
    }

    pub fn mirror(&mut self) {
        if let (SchTool::Image, Some(image)) = (self.tool, &mut self.image) {
            image.mirror = !image.mirror;
            return;
        }
        if self.tool == SchTool::BusEntry {
            let o = self.settings.entry.offset();
            self.settings.entry = EntryDir::of_offset(Point::new(-o.x, o.y));
            return;
        }
        self.settings.mirror = !self.settings.mirror;
    }

    /// A new text at `p` as the settings say (empty).
    fn new_text(&self, p: Point) -> Text {
        let s = &self.settings;
        let mut t = Text::new("", p, s.text_size).aligned(s.text_align, VAlign::Bottom);
        t.rotation = s.rotation;
        t
    }

    /// How new drawings look.
    fn style(&self) -> Style {
        let s = &self.settings;
        Style { width: s.line_width, line: s.line, fill: s.fill, radius: s.rect_radius }
    }

    /// `/`: the arc being drawn goes the other way round.
    pub fn flip_arc(&mut self) {
        if let SchTool::Draw(d) = self.tool {
            self.drawing.flip_arc(d);
        }
    }

    /// `/`: flip which leg comes first.
    pub fn toggle_posture(&mut self) {
        bend::flip(&mut self.settings.bend, &mut self.posture);
    }

    /// Switch to the next corner style (wire and bus tools only). Returns its name.
    pub fn next_corners(&mut self) -> Option<&'static str> {
        if !matches!(self.tool, SchTool::Wire | SchTool::Bus) {
            return None;
        }
        self.settings.corners = self.settings.corners.next_in(Corners::WIRE);
        Some(self.settings.corners.label())
    }

    /// Corner points of the leg from `start` to `p`.
    fn leg(&self, start: Point, p: Point) -> Vec<Point> {
        let s = &self.settings;
        bend::path(start, p, s.corners, self.posture.second(s.bend))
    }

    /// Escape: end the wire or drawing being drawn, or leave the tool. Returns true if the
    /// tool was left.
    pub fn escape(&mut self) -> bool {
        if self.tool == SchTool::Straighten && self.straighten.cancel() {
            return false;
        }
        if self.drawing.in_progress() {
            self.drawing.clear();
            return false;
        }
        if self.start.is_some() {
            self.end_chain();
            return false;
        }
        self.set_tool(SchTool::Select);
        true
    }

    /// The raw (unsnapped) cursor, `pixel` nm a screen point: decides which leg of a
    /// wire or bus comes first (automatic posture).
    pub fn steer(&mut self, raw: Point, pixel: f64) {
        self.posture.track(raw, pixel, self.settings.corners);
    }

    /// Track the (snapped) cursor.
    pub fn hover(&mut self, doc: &mut DocCore, p: Option<Point>) {
        if let SchTool::Draw(d) = self.tool {
            self.drawing.hover(d, p);
        }
        if p != self.cursor {
            self.cursor = p;
            let sheet = self.sheet_in(doc.project());
            self.on_target = match self.tool {
                SchTool::Wire => p.is_some_and(|p| connects_now(doc, sheet, p)),
                SchTool::Bus | SchTool::BusEntry => p.is_some_and(|p| on_bus(doc.project(), sheet, p)),
                _ => false,
            };
        }
    }

    /// Where the raw cursor `raw` snaps (`grid`: its grid point, `tol`: the snap radius):
    /// tools that connect snap to connection points and wires (buses for the bus tools,
    /// see [`snap_to_connection`]), the others to the grid. `view` is the view of the
    /// tool's sheet.
    pub fn snap(&self, project: &Project, view: &View, raw: Point, grid: Point, tol: Coord) -> Point {
        let bus = match self.tool {
            SchTool::Bus | SchTool::BusEntry => true,
            SchTool::Wire
            | SchTool::Label
            | SchTool::Power
            | SchTool::Junction
            | SchTool::NoConnect
            | SchTool::PowerFlag => false,
            _ => return grid,
        };
        snap_to_connection(project, view, raw, grid, tol, bus)
    }

    /// A click at the snapped point `p`.
    pub fn click(&mut self, doc: &mut DocCore, p: Point) -> Result<Placed, String> {
        self.cursor = Some(p);
        let sheet = self.sheet_in(doc.project());
        let s = &self.settings;
        let mut placed = Placed::default();
        let command = match self.tool {
            SchTool::Select | SchTool::Probe | SchTool::Straighten => return Ok(placed),
            SchTool::Wire | SchTool::Bus => {
                let Some(start) = self.start else {
                    self.start = Some(p);
                    self.posture.start();
                    return Ok(placed);
                };
                if start == p {
                    // Clicking the last point again ends the chain.
                    self.end_chain();
                    placed.finished = true;
                    return Ok(placed);
                }
                placed.finished = match self.tool {
                    SchTool::Bus => on_bus(doc.project(), sheet, p),
                    _ => connects_now(doc, sheet, p),
                };
                placed.objects = self.add_leg(doc, self.leg(start, p))?;
                if placed.finished {
                    self.end_chain();
                }
                return Ok(placed);
            }
            SchTool::Draw(d) => {
                let (style, was) = (self.style(), self.drawing.in_progress());
                let Some(shape) = self.drawing.click(d, p, &style)? else {
                    placed.finished = was && !self.drawing.in_progress();
                    return Ok(placed);
                };
                Command::Insert { objects: vec![Object::SchGraphic(SchGraphic { id: Id::new(), sheet, shape })] }
            }
            SchTool::BusEntry => Command::AddBusEntry { sheet: Some(sheet), pos: p, dir: s.entry },
            SchTool::Label => Command::AddLabel {
                sheet: Some(sheet),
                pos: p,
                name: s.label.clone(),
                kind: s.label_kind,
                shape: s.shape,
                style: None,
                rotation: s.rotation,
            },
            SchTool::Power => Command::AddLabel {
                sheet: Some(sheet),
                pos: p,
                name: s.power.clone(),
                kind: LabelKind::Power,
                shape: LabelShape::default(),
                style: s.power_style,
                rotation: s.rotation,
            },
            SchTool::Junction => Command::AddJunction { sheet: Some(sheet), pos: p },
            SchTool::Image => {
                let Some(image) = &self.image else { return Ok(placed) };
                let (file, new) = image.file(doc.project());
                let im = SchImage { id: Id::new(), image: file, sheet, at: image.at(p) };
                Command::Insert { objects: new.into_iter().chain([Object::SchImage(im)]).collect() }
            }
            SchTool::Text => {
                let t = SchText { id: Id::new(), sheet, text: self.new_text(p) };
                let shape = t.text.clone();
                let target = crate::text_edit::TextTarget::NewSchText(t);
                placed.text =
                    Some(crate::text_edit::NewText { view: crate::view::ViewId::Sheet(sheet), target, shape });
                return Ok(placed);
            }
            SchTool::NoConnect => {
                // One flag per point: clicking an existing one does nothing.
                if doc.project().schematic.no_connects.iter().any(|n| n.sheet == sheet && n.pos == p) {
                    return Ok(placed);
                }
                Command::AddNoConnect { sheet: Some(sheet), pos: p }
            }
            SchTool::PowerFlag => {
                if doc.project().schematic.power_flags.iter().any(|f| f.sheet == sheet && f.pos == p) {
                    return Ok(placed);
                }
                Command::AddPowerFlag { sheet: Some(sheet), pos: p, rotation: self.settings.rotation }
            }
            SchTool::Sheet => {
                let Some(name) = self.new_sheet.clone() else { return Ok(placed) };
                // The cursor is the top left corner (y points up).
                let pos = Point::new(p.x, p.y - Sheet::SIZE.h);
                Command::AddSheet { parent: Some(sheet), name, pos, size: None }
            }
            SchTool::Place => {
                let Some(pl) = self.placing else { return Ok(placed) };
                match pl.component {
                    None => Command::PlacePart {
                        part: pl.part,
                        variant: None,
                        sheet: Some(sheet),
                        pos: p,
                        rotation: s.rotation,
                        mirror: s.mirror,
                        refdes: None,
                        value: None,
                    },
                    Some(component) => Command::PlaceUnit {
                        component,
                        unit: pl.unit,
                        sheet: Some(sheet),
                        pos: p,
                        rotation: s.rotation,
                        mirror: s.mirror,
                    },
                }
            }
        };
        let (changes, undo) = step_back::execute(doc, command).map_err(|e| e.to_string())?;
        placed.objects = changes.changes.iter().filter(|c| c.is_insert()).map(|c| c.id).collect();
        match self.tool {
            SchTool::Draw(_) => self.drawing.added(undo),
            SchTool::BusEntry => self.finished.extend(placed.objects.iter().copied()),
            SchTool::Label => self.settings.label = increment_name(&self.settings.label),
            SchTool::Place => self.advance_unit(doc.project(), &placed.objects),
            SchTool::Sheet => self.set_tool(SchTool::Select),
            _ => {}
        }
        Ok(placed)
    }

    /// Stop drawing the current chain; its wires are checked by [`Self::take_prompt`].
    fn end_chain(&mut self) {
        self.start = None;
        self.legs.clear();
        self.finished.append(&mut self.chain);
    }

    /// Backspace: take back the last section of the wire or bus being drawn (its start
    /// when none is left), or the last point of a drawing. False when nothing is being
    /// drawn; refused when something else was edited since the click.
    pub fn step_back(&mut self, doc: &mut DocCore) -> Result<bool, String> {
        if self.drawing.in_progress() {
            return self.drawing.step_back(doc);
        }
        if self.start.is_none() {
            return Ok(false);
        }
        let Some(leg) = self.legs.last() else {
            self.end_chain();
            return Ok(true);
        };
        let undone = step_back::take_back(doc, leg.undo)?;
        let Some(Leg { mut points, chain, .. }) = self.legs.pop() else { return Ok(true) };
        self.chain.truncate(chain);
        self.start = points.first().copied();
        self.posture.start();
        points.pop();
        if undone && points.len() > 1 {
            // The leg again, up to its last corner.
            self.add_leg(doc, points)?;
        }
        Ok(true)
    }

    /// Add a leg of the wire or bus being drawn; it goes on from its end. Returns the
    /// objects created.
    fn add_leg(&mut self, doc: &mut DocCore, points: Vec<Point>) -> Result<Vec<ObjectId>, String> {
        let sheet = Some(self.sheet_in(doc.project()));
        let command = match self.tool {
            SchTool::Bus => Command::AddBus { sheet, points: points.clone() },
            _ => Command::AddWire { sheet, points: points.clone() },
        };
        let (changes, undo) = step_back::execute(doc, command).map_err(|e| e.to_string())?;
        let objects: Vec<ObjectId> = changes.changes.iter().filter(|c| c.is_insert()).map(|c| c.id).collect();
        self.start = points.last().copied();
        self.posture.start();
        self.legs.push(Leg { points, undo, chain: self.chain.len() });
        let wires = objects.iter().filter(|id| matches!(id, ObjectId::Wire(_) | ObjectId::BusWire(_)));
        self.chain.extend(wires);
        Ok(objects)
    }

    /// A label to ask for after a chain or entry was finished: the name of a new bus that
    /// has none, or the signal of an unnamed net reaching a bus entry. Asked once per
    /// finished chain or entry; `grid` places bus labels on grid points.
    pub fn take_prompt(&mut self, doc: &mut DocCore, grid: Coord) -> Option<SchPrompt> {
        if self.finished.is_empty() {
            return None;
        }
        let finished = std::mem::take(&mut self.finished);
        let conn = doc.current_connectivity().clone();
        prompt_for(doc.project(), &conn, &finished, grid)
    }

    /// After placing a unit: the next click places the component's next unit that isn't
    /// placed, then a new component (or, placing the remaining units, the tool ends).
    fn advance_unit(&mut self, project: &Project, created: &[ObjectId]) {
        let Some(pl) = &mut self.placing else { return };
        let units = project.library.parts.get(pl.part).map_or(1, |p| p.units.len()) as u32;
        let component = pl
            .component
            .or_else(|| created.iter().find_map(|id| if let ObjectId::Component(c) = id { Some(*c) } else { None }));
        // Skip units that are placed already, after this one first.
        let placed = |u: u32| component.is_some_and(|c| project.schematic.symbols_of(c).any(|s| s.unit == u));
        let next = (pl.unit + 1..units).chain(0..pl.unit).find(|&u| !placed(u));
        match next {
            Some(u) => {
                pl.component = component;
                pl.unit = u;
            }
            None if pl.remaining => self.set_tool(SchTool::Select),
            None => {
                pl.component = None;
                pl.unit = 0;
            }
        }
    }

    /// Ghosts to show, if they changed since the last call.
    pub fn take_preview(&mut self) -> Option<Vec<SchGhost>> {
        let g = self.ghosts();
        (g != self.shown).then(|| {
            self.shown = g.clone();
            g
        })
    }

    /// Where the next click goes (snapped: the part being placed, a wire's next point, a
    /// label), for the position readout; `None` for the Select tool.
    pub fn position(&self) -> Option<Point> {
        (!matches!(self.tool, SchTool::Select | SchTool::Straighten)).then_some(self.cursor).flatten()
    }

    /// What to preview at the cursor.
    pub fn ghosts(&self) -> Vec<SchGhost> {
        let Some(p) = self.cursor else { return Vec::new() };
        let s = &self.settings;
        match self.tool {
            SchTool::Select | SchTool::Probe | SchTool::Straighten => Vec::new(),
            SchTool::Wire | SchTool::Bus => {
                let mut g = Vec::new();
                if let Some(start) = self.start {
                    let path = self.leg(start, p);
                    let ghost = if self.tool == SchTool::Bus { SchGhost::Bus } else { SchGhost::Wire };
                    g.extend(path.windows(2).map(|w| ghost(w[0], w[1])));
                }
                if self.on_target {
                    g.push(SchGhost::Target(p));
                }
                g
            }
            SchTool::BusEntry => {
                let mut g = vec![SchGhost::Entry(p, s.entry)];
                if self.on_target {
                    g.push(SchGhost::Target(p));
                }
                g
            }
            SchTool::Label | SchTool::Power => {
                let (name, kind) = if self.tool == SchTool::Label {
                    (s.label.clone(), s.label_kind)
                } else {
                    (s.power.clone(), LabelKind::Power)
                };
                let (id, sheet) = (GHOST_ID, GHOST_ID);
                let shape = s.shape;
                vec![SchGhost::Label(NetLabel {
                    id,
                    sheet,
                    pos: p,
                    name,
                    kind,
                    shape,
                    style: if self.tool == SchTool::Power { s.power_style } else { None },
                    rotation: s.rotation,
                })]
            }
            SchTool::Junction => vec![SchGhost::Junction(p)],
            SchTool::Image => self.image.iter().map(|i| SchGhost::Image { svg: i.svg.clone(), at: i.at(p) }).collect(),
            SchTool::Draw(d) => self.drawing.ghost(d, p, &self.style()).map(SchGhost::Shape).into_iter().collect(),
            SchTool::Text => vec![SchGhost::Text(Text { text: "Text".into(), ..self.new_text(p) })],
            SchTool::NoConnect => vec![SchGhost::NoConnect(p)],
            SchTool::PowerFlag => vec![SchGhost::PowerFlag(p, self.settings.rotation)],
            SchTool::Sheet => self
                .new_sheet
                .iter()
                .map(|name| SchGhost::Sheet {
                    rect: Rect::from_points(Point::new(p.x, p.y - Sheet::SIZE.h), Point::new(p.x + Sheet::SIZE.w, p.y)),
                    name: name.clone(),
                })
                .collect(),
            SchTool::Place => self
                .placing
                .map(|pl| SchGhost::Symbol {
                    part: pl.part,
                    component: pl.component,
                    unit: pl.unit,
                    transform: Transform::new(p, s.rotation, s.mirror),
                })
                .into_iter()
                .collect(),
        }
    }
}
