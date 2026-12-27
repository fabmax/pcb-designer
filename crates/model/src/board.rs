//! Board: layer stack, footprint placements, copper (tracks, vias, zones), graphics.

use serde::{Deserialize, Serialize};

use crate::checks::DrcSettings;
use crate::geom::{Angle, Point, Shape, Text, Transform};
use crate::id::Id;
use crate::library::{FootprintLayer, has_id};
use crate::store::Store;
use crate::units::{Coord, mm};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Top,
    Bottom,
}

impl Side {
    pub fn flipped(self) -> Side {
        match self {
            Side::Top => Side::Bottom,
            Side::Bottom => Side::Top,
        }
    }
}

/// Layer id. Copper layers are numbered from the top: 0 = top, `COPPER_BOTTOM` = bottom,
/// 1… = inner layers. Non-copper layers have fixed ids ≥ 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct LayerId(pub u16);

impl LayerId {
    pub const TOP_COPPER: LayerId = LayerId(0);
    pub const BOTTOM_COPPER: LayerId = LayerId(63);
    pub const TOP_SILK: LayerId = LayerId(100);
    pub const BOTTOM_SILK: LayerId = LayerId(101);
    pub const TOP_MASK: LayerId = LayerId(102);
    pub const BOTTOM_MASK: LayerId = LayerId(103);
    pub const TOP_PASTE: LayerId = LayerId(104);
    pub const BOTTOM_PASTE: LayerId = LayerId(105);
    pub const TOP_FAB: LayerId = LayerId(106);
    pub const BOTTOM_FAB: LayerId = LayerId(107);
    pub const TOP_COURTYARD: LayerId = LayerId(108);
    pub const BOTTOM_COURTYARD: LayerId = LayerId(109);
    pub const OUTLINE: LayerId = LayerId(120);

    /// The matching layer on the other side (top ↔ bottom); inner and other layers stay.
    pub fn other_side(self) -> LayerId {
        match self {
            LayerId::TOP_COPPER => LayerId::BOTTOM_COPPER,
            LayerId::BOTTOM_COPPER => LayerId::TOP_COPPER,
            l if (100..=109).contains(&l.0) => LayerId(l.0 ^ 1),
            l => l,
        }
    }

    pub fn inner(n: u16) -> LayerId {
        assert!((1..63).contains(&n));
        LayerId(n)
    }

    pub fn is_copper(self) -> bool {
        self.0 <= 63
    }

    /// A bottom-side layer: what is on it reads from below, so its texts are mirrored
    /// (in the editor, the copper geometry and the Gerber files alike).
    pub fn is_bottom(self) -> bool {
        self == LayerId::BOTTOM_COPPER || ((100..=109).contains(&self.0) && self.0 % 2 == 1)
    }

    /// Board layer for a footprint layer on the given side.
    pub fn for_footprint(layer: FootprintLayer, side: Side) -> LayerId {
        let top = side == Side::Top;
        match layer {
            FootprintLayer::Copper => {
                if top {
                    Self::TOP_COPPER
                } else {
                    Self::BOTTOM_COPPER
                }
            }
            FootprintLayer::Silkscreen => {
                if top {
                    Self::TOP_SILK
                } else {
                    Self::BOTTOM_SILK
                }
            }
            FootprintLayer::SolderMask => {
                if top {
                    Self::TOP_MASK
                } else {
                    Self::BOTTOM_MASK
                }
            }
            FootprintLayer::SolderPaste => {
                if top {
                    Self::TOP_PASTE
                } else {
                    Self::BOTTOM_PASTE
                }
            }
            FootprintLayer::Fabrication => {
                if top {
                    Self::TOP_FAB
                } else {
                    Self::BOTTOM_FAB
                }
            }
            FootprintLayer::Courtyard => {
                if top {
                    Self::TOP_COURTYARD
                } else {
                    Self::BOTTOM_COURTYARD
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerFunction {
    Copper,
    Silkscreen,
    SolderMask,
    SolderPaste,
    Fabrication,
    Courtyard,
    Outline,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoardLayer {
    pub id: LayerId,
    pub name: String,
    pub function: LayerFunction,
}

/// Physical placement of a schematic component. The footprint itself comes from the
/// component's part variant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FootprintInstance {
    pub id: Id,
    pub component: Id,
    pub pos: Point,
    #[serde(default)]
    pub rotation: Angle,
    #[serde(default)]
    pub side: Side,
    #[serde(default)]
    pub locked: bool,
}

impl FootprintInstance {
    /// Footprint → board transform. Bottom side footprints are mirrored.
    pub fn transform(&self) -> Transform {
        Transform::new(self.pos, self.rotation, self.side == Side::Bottom)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Track {
    pub id: Id,
    pub layer: LayerId,
    pub a: Point,
    pub b: Point,
    pub width: Coord,
    /// A point on the arc between `a` and `b` (as in KiCad); `None`: straight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<Point>,
    /// Never pushed aside by the router (it can still be moved by hand).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl Track {
    pub fn straight(layer: LayerId, a: Point, b: Point, width: Coord) -> Track {
        Track { id: Id::new(), layer, a, b, width, mid: None, locked: false }
    }

    /// Move the ends to `a` and `b`. An arc keeps its bulge: the mid point's offset from
    /// the chord, relative to the chord's length (a translation moves it along).
    pub fn set_ends(&mut self, a: Point, b: Point) {
        if let Some(m) = self.mid {
            let (old, new) = (self.b - self.a, b - a);
            let (ol, nl) = (old.length(), new.length());
            self.mid = if ol == 0.0 || nl == 0.0 {
                None
            } else {
                // Mid point in chord coordinates (along, across), scaled to the new chord.
                let rel = m - self.a;
                let (ox, oy) = (old.x as f64 / ol, old.y as f64 / ol);
                let along = (rel.x as f64 * ox + rel.y as f64 * oy) / ol;
                let across = (-rel.x as f64 * oy + rel.y as f64 * ox) / ol;
                let (nx, ny) = (new.x as f64 / nl, new.y as f64 / nl);
                let (u, v) = (along * nl, across * nl);
                Some(a + Point::new((u * nx - v * ny).round() as Coord, (u * ny + v * nx).round() as Coord))
            };
        }
        self.a = a;
        self.b = b;
    }

    /// The arc through `a`, `mid` and `b` as a [`Shape::Arc`]; `None` when straight (no
    /// mid point, or the three points on a line).
    pub fn arc(&self) -> Option<Shape> {
        let ArcGeom { center, radius, start, sweep } = arc_through(self.a, self.mid?, self.b)?;
        Some(Shape::Arc {
            center: Point::new(center.0.round() as Coord, center.1.round() as Coord),
            radius: radius.round() as Coord,
            start: Angle::deg(start.to_degrees()),
            sweep: sweep.to_degrees(),
            width: self.width,
            dash: None,
        })
    }

    /// Corner points along the track: its ends, and for an arc points in between, at
    /// most `max_err` from the arc (chords). Starts at `a` and ends at `b` exactly.
    pub fn path(&self, max_err: Coord) -> Vec<Point> {
        let Some(g) = self.mid.and_then(|m| arc_through(self.a, m, self.b)) else { return vec![self.a, self.b] };
        let step = 2.0 * (1.0 - (max_err as f64 / g.radius).min(1.0)).acos();
        let n = ((g.sweep.abs() / step.max(1e-6)).ceil() as usize).clamp(2, 512);
        let mut out = Vec::with_capacity(n + 1);
        out.push(self.a);
        for i in 1..n {
            let t = g.start + g.sweep * i as f64 / n as f64;
            out.push(Point::new(
                (g.center.0 + g.radius * t.cos()).round() as Coord,
                (g.center.1 + g.radius * t.sin()).round() as Coord,
            ));
        }
        out.push(self.b);
        out
    }

    /// Length along the track.
    pub fn length(&self) -> f64 {
        match self.mid.and_then(|m| arc_through(self.a, m, self.b)) {
            Some(g) => g.radius * g.sweep.abs(),
            None => (self.b - self.a).length(),
        }
    }
}

/// A circular arc in floating point (nm, radians; sweep positive = counterclockwise in
/// x/y).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcGeom {
    pub center: (f64, f64),
    pub radius: f64,
    pub start: f64,
    pub sweep: f64,
}

/// The arc from `a` through `m` to `b`; `None` if the points are on a line (or equal).
pub fn arc_through(a: Point, m: Point, b: Point) -> Option<ArcGeom> {
    let (ax, ay, mx, my, bx, by) = (a.x as f64, a.y as f64, m.x as f64, m.y as f64, b.x as f64, b.y as f64);
    let d = 2.0 * (ax * (my - by) + mx * (by - ay) + bx * (ay - my));
    // Collinear (within a nanometre of bulge over the chord).
    let chord = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
    if d.abs() <= chord.max(1.0) * 2.0 || a == b {
        return None;
    }
    let (a2, m2, b2) = (ax * ax + ay * ay, mx * mx + my * my, bx * bx + by * by);
    let cx = (a2 * (my - by) + m2 * (by - ay) + b2 * (ay - my)) / d;
    let cy = (a2 * (bx - mx) + m2 * (ax - bx) + b2 * (mx - ax)) / d;
    let radius = ((ax - cx).powi(2) + (ay - cy).powi(2)).sqrt();
    let angle = |x: f64, y: f64| (y - cy).atan2(x - cx);
    let tau = std::f64::consts::TAU;
    let start = angle(ax, ay);
    let ccw_to_end = (angle(bx, by) - start).rem_euclid(tau);
    let ccw_to_mid = (angle(mx, my) - start).rem_euclid(tau);
    let sweep = if ccw_to_mid < ccw_to_end { ccw_to_end } else { ccw_to_end - tau };
    Some(ArcGeom { center: (cx, cy), radius, start, sweep })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Via {
    pub id: Id,
    pub pos: Point,
    pub diameter: Coord,
    pub drill: Coord,
    /// Copper span (through vias: top to bottom).
    pub from: LayerId,
    pub to: LayerId,
    /// Never pushed aside by the router (it can still be moved by hand).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
}

impl Via {
    /// Spans all copper layers (top to bottom).
    pub fn is_through(&self) -> bool {
        self.from.0.min(self.to.0) == LayerId::TOP_COPPER.0 && self.from.0.max(self.to.0) == LayerId::BOTTOM_COPPER.0
    }

    /// "Through", "Blind" (reaching the top or bottom) or "Buried".
    pub fn kind(&self) -> &'static str {
        let outer = |l: LayerId| l == LayerId::TOP_COPPER || l == LayerId::BOTTOM_COPPER;
        if self.is_through() {
            "Through"
        } else if outer(self.from) || outer(self.to) {
            "Blind"
        } else {
            "Buried"
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Zone {
    pub id: Id,
    pub layer: LayerId,
    /// Name of the net the zone connects to. Empty: a zone without a net (isolated
    /// copper), which keeps clearance to all copper.
    pub net: String,
    pub outline: Vec<Point>,
    /// Cutouts: areas inside the outline this zone leaves empty (other zones may fill
    /// them; a [`Keepout`] keeps every zone out).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<Point>>,
    #[serde(default)]
    pub priority: u32,
    /// Overrides the design rule clearance when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance: Option<Coord>,
    /// How pads of the zone's net connect to it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub connection: ZoneConnection,
    /// Override the design rules' thermal relief gap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_gap: Option<Coord>,
    /// Override the design rules' thermal spoke width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thermal_spoke: Option<Coord>,
    /// Copper thinner than this is left out of the fill (0: nothing is). Overrides the
    /// design rules' minimum track width when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<Coord>,
    /// Which fill pieces that reach no copper of the zone's net are removed.
    #[serde(default, skip_serializing_if = "is_default")]
    pub islands: IslandRemoval,
    /// Filled only when asked to (and for the design rule check and exports), not after
    /// every edit.
    #[serde(default, skip_serializing_if = "is_default")]
    pub manual_fill: bool,
    /// A pad of the zone's net, kept when the net is set: when no net is called `net`
    /// any more (it was renamed in the schematic), the zone is on this pad's net.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<PadRef>,
}

/// A pad of a placed footprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PadRef {
    /// The footprint instance.
    pub footprint: Id,
    pub pad: Id,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

impl Zone {
    /// The width below which the fill leaves copper out: the zone's own or the minimum track
    /// width, but never more than its thermal spokes have (they would come off their pads).
    pub fn fill_min_width(&self, rules: &DesignRules) -> Coord {
        let min = self.min_width.unwrap_or(rules.min_track_width);
        match self.connection {
            ZoneConnection::Solid | ZoneConnection::None => min,
            _ => min.min(self.thermal_spoke.unwrap_or(rules.thermal_spoke)),
        }
    }

    /// A thermal-relief zone with default settings.
    pub fn new(layer: LayerId, net: impl Into<String>, outline: Vec<Point>) -> Self {
        Zone {
            id: Id::new(),
            layer,
            net: net.into(),
            outline,
            holes: Vec::new(),
            priority: 0,
            clearance: None,
            connection: ZoneConnection::default(),
            thermal_gap: None,
            thermal_spoke: None,
            min_width: None,
            manual_fill: false,
            islands: IslandRemoval::default(),
            anchor: None,
        }
    }
}

/// How pads of a zone's own net connect to its fill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ZoneConnection {
    /// A gap around the pad bridged by four spokes (easier to solder).
    #[default]
    Thermal,
    /// Thermal reliefs for through-hole pads, SMD pads flooded.
    ThermalThroughHole,
    /// Pads flooded.
    Solid,
    /// Pads keep the clearance (connect by tracks).
    None,
}

impl ZoneConnection {
    pub const ALL: [ZoneConnection; 4] =
        [ZoneConnection::Thermal, ZoneConnection::ThermalThroughHole, ZoneConnection::Solid, ZoneConnection::None];

    pub fn label(self) -> &'static str {
        match self {
            ZoneConnection::Thermal => "Thermal reliefs",
            ZoneConnection::ThermalThroughHole => "Thermal reliefs (through-hole only)",
            ZoneConnection::Solid => "Solid",
            ZoneConnection::None => "Not connected",
        }
    }
}

/// Which pieces of a zone's fill that reach no copper of its net are removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IslandRemoval {
    #[default]
    Always,
    Never,
    /// Those smaller than this area (nm²).
    BelowArea(i64),
}

/// An area where copper (or footprints) must not be (KiCad: rule area). Zone fills leave
/// it out (`no_pour`); the other flags are checked by DRC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Keepout {
    pub id: Id,
    /// Copper layers it applies to; empty: all copper layers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<LayerId>,
    pub outline: Vec<Point>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<Point>>,
    #[serde(default)]
    pub no_tracks: bool,
    #[serde(default)]
    pub no_vias: bool,
    #[serde(default)]
    pub no_pads: bool,
    #[serde(default)]
    pub no_pour: bool,
    #[serde(default)]
    pub no_footprints: bool,
}

impl Keepout {
    /// A keepout for tracks, vias, pads and zone fills (KiCad's defaults) on `layers`.
    pub fn new(layers: Vec<LayerId>, outline: Vec<Point>) -> Self {
        Keepout {
            id: Id::new(),
            layers,
            outline,
            holes: Vec::new(),
            no_tracks: true,
            no_vias: true,
            no_pads: true,
            no_pour: true,
            no_footprints: false,
        }
    }

    /// Does it apply to copper layer `layer`?
    pub fn on_layer(&self, layer: LayerId) -> bool {
        self.layers.is_empty() || self.layers.contains(&layer)
    }

    /// What it keeps out, for messages ("tracks, vias").
    pub fn rules_text(&self) -> String {
        let names: Vec<&str> = [
            (self.no_tracks, "tracks"),
            (self.no_vias, "vias"),
            (self.no_pads, "pads"),
            (self.no_pour, "zone fills"),
            (self.no_footprints, "footprints"),
        ]
        .into_iter()
        .filter_map(|(on, n)| on.then_some(n))
        .collect();
        if names.is_empty() { "nothing".into() } else { names.join(", ") }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoardGraphic {
    pub id: Id,
    pub layer: LayerId,
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BoardText {
    pub id: Id,
    pub layer: LayerId,
    pub text: Text,
}

/// A placed footprint's own copy of a reference or value text ([`FootprintText::is_field`])
/// of its library footprint, so it can be moved, resized or hidden per footprint (as
/// KiCad does). Its text is in footprint coordinates: it moves with the footprint.
/// Created and removed together with the footprint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FootprintField {
    pub id: Id,
    pub footprint: Id,
    pub layer: FootprintLayer,
    /// On the footprint's other side.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub back: bool,
    /// `${REF}` or `${VALUE}`, placed relative to the footprint.
    pub text: Text,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl FootprintField {
    /// Fresh fields for footprint instance `footprint` from the field texts of `def`.
    pub fn for_footprint(footprint: Id, def: &crate::library::Footprint) -> Vec<FootprintField> {
        def.texts
            .iter()
            .filter(|t| t.is_field())
            .map(|t| FootprintField {
                id: Id::new(),
                footprint,
                layer: t.layer,
                back: t.back,
                text: t.text.clone(),
                hidden: false,
            })
            .collect()
    }

    /// Board layer for a footprint placed on `side`.
    pub fn board_layer(&self, side: Side) -> LayerId {
        LayerId::for_footprint(self.layer, if self.back { side.flipped() } else { side })
    }

    /// "Reference" or "Value".
    pub fn label(&self) -> &'static str {
        if self.text.text == "${VALUE}" { "Value" } else { "Reference" }
    }
}

has_id!(FootprintInstance, FootprintField, Track, Via, Zone, Keepout, BoardGraphic, BoardText);

/// The board's stack-up as a fab order asks for it. Dielectrics aren't modelled: the job
/// file splits what the copper leaves of the thickness evenly between the layers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Stackup {
    /// Finished board thickness.
    pub thickness: Coord,
    /// Copper thickness of the outer layers (35 µm: 1 oz).
    pub outer_copper: Coord,
    /// Copper thickness of the inner layers.
    pub inner_copper: Coord,
    pub finish: Finish,
    pub mask_color: MaskColor,
    pub silk_color: SilkColor,
}

impl Default for Stackup {
    fn default() -> Self {
        Stackup {
            thickness: 1_600_000,
            outer_copper: 35_000,
            inner_copper: 18_000,
            finish: Finish::default(),
            mask_color: MaskColor::default(),
            silk_color: SilkColor::default(),
        }
    }
}

impl Stackup {
    /// Board thicknesses fabs offer (nm).
    pub const THICKNESSES: [Coord; 9] =
        [400_000, 600_000, 800_000, 1_000_000, 1_200_000, 1_600_000, 2_000_000, 2_400_000, 3_200_000];
    /// Copper thicknesses fabs offer (nm), with their weight in oz/ft².
    pub const COPPER: [(Coord, &'static str); 5] =
        [(12_000, "⅓ oz"), (18_000, "½ oz"), (35_000, "1 oz"), (70_000, "2 oz"), (105_000, "3 oz")];

    /// "35 µm (1 oz)": both units, as fab forms ask for either.
    pub fn copper_label(thickness: Coord) -> String {
        let um = thickness as f64 / 1e3;
        match Stackup::COPPER.iter().find(|(t, _)| *t == thickness) {
            Some((_, oz)) => format!("{um} µm ({oz})"),
            None => format!("{um} µm ({:.2} oz)", thickness as f64 / 35_000.0),
        }
    }
}

/// Which assembly service the BOM and position files are laid out for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssemblyPreset {
    /// Designator, value, footprint, quantity and a column per property.
    #[default]
    Generic,
    Jlcpcb,
    Pcbway,
}

impl AssemblyPreset {
    pub const ALL: [AssemblyPreset; 3] = [AssemblyPreset::Generic, AssemblyPreset::Jlcpcb, AssemblyPreset::Pcbway];

    pub fn label(self) -> &'static str {
        match self {
            AssemblyPreset::Generic => "Generic",
            AssemblyPreset::Jlcpcb => "JLCPCB",
            AssemblyPreset::Pcbway => "PCBWay",
        }
    }

    /// By name, any case: "jlcpcb", "PCBWay", "generic".
    pub fn parse(name: &str) -> Option<AssemblyPreset> {
        AssemblyPreset::ALL.into_iter().find(|p| p.label().eq_ignore_ascii_case(name.trim()))
    }
}

/// Surface finish of the exposed copper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Finish {
    /// Not chosen: left to the fab (not in the job file).
    #[default]
    Unspecified,
    Hasl,
    HaslLeadFree,
    Enig,
    Osp,
    ImmersionTin,
    ImmersionSilver,
    /// Bare copper.
    None,
}

impl Finish {
    pub const ALL: [Finish; 8] = [
        Finish::Unspecified,
        Finish::Hasl,
        Finish::HaslLeadFree,
        Finish::Enig,
        Finish::Osp,
        Finish::ImmersionTin,
        Finish::ImmersionSilver,
        Finish::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Finish::Unspecified => "Not specified",
            Finish::Hasl => "HASL",
            Finish::HaslLeadFree => "HASL lead-free",
            Finish::Enig => "ENIG",
            Finish::Osp => "OSP",
            Finish::ImmersionTin => "Immersion tin",
            Finish::ImmersionSilver => "Immersion silver",
            Finish::None => "None (bare copper)",
        }
    }

    /// The Gerber job file's name of it (`GeneralSpecs.Finish`).
    pub fn job_name(self) -> Option<&'static str> {
        Some(match self {
            Finish::Unspecified => return None,
            Finish::Hasl => "HAL SnPb",
            Finish::HaslLeadFree => "HAL lead-free",
            Finish::Enig => "ENIG",
            Finish::Osp => "OSP",
            Finish::ImmersionTin => "Immersion tin",
            Finish::ImmersionSilver => "Immersion silver",
            Finish::None => "None",
        })
    }
}

/// Solder mask colours fabs offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MaskColor {
    #[default]
    Green,
    Red,
    Yellow,
    Blue,
    White,
    Black,
    Purple,
}

impl MaskColor {
    pub const ALL: [MaskColor; 7] = [
        MaskColor::Green,
        MaskColor::Red,
        MaskColor::Yellow,
        MaskColor::Blue,
        MaskColor::White,
        MaskColor::Black,
        MaskColor::Purple,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MaskColor::Green => "Green",
            MaskColor::Red => "Red",
            MaskColor::Yellow => "Yellow",
            MaskColor::Blue => "Blue",
            MaskColor::White => "White",
            MaskColor::Black => "Black",
            MaskColor::Purple => "Purple",
        }
    }
}

/// Silkscreen colours fabs offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SilkColor {
    #[default]
    White,
    Black,
    Yellow,
}

impl SilkColor {
    pub const ALL: [SilkColor; 3] = [SilkColor::White, SilkColor::Black, SilkColor::Yellow];

    pub fn label(self) -> &'static str {
        match self {
            SilkColor::White => "White",
            SilkColor::Black => "Black",
            SilkColor::Yellow => "Yellow",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DesignRules {
    pub clearance: Coord,
    /// Least distance of copper from the board edge (its outline and cutouts), whatever
    /// the net.
    #[serde(default = "default_edge_clearance")]
    pub edge_clearance: Coord,
    pub track_width: Coord,
    pub via_diameter: Coord,
    pub via_drill: Coord,
    pub min_track_width: Coord,
    pub min_drill: Coord,
    /// Thinnest line or part of an image on the silkscreen.
    #[serde(default = "default_min_silk_width")]
    pub min_silk_width: Coord,
    /// Smallest cap height of texts on silkscreen and copper.
    #[serde(default = "default_min_text_height")]
    pub min_text_height: Coord,
    /// Gap between a pad and the surrounding zone of its own net (thermal relief).
    #[serde(default = "default_thermal_gap")]
    pub thermal_gap: Coord,
    /// Width of the thermal relief spokes.
    #[serde(default = "default_thermal_spoke")]
    pub thermal_spoke: Coord,
    /// How far solder mask openings extend beyond their pads.
    #[serde(default = "default_mask_expansion")]
    pub mask_expansion: Coord,
    /// Added to SMD pads for their paste (negative shrinks, as in KiCad).
    #[serde(default)]
    pub paste_margin: Coord,
    /// Nets with their own clearance, track width and via size. A net belongs to the
    /// class listing its exact name, else to the first class with a pattern matching it;
    /// other nets use the values above (the "Default" class).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub net_classes: Vec<NetClass>,
}

/// A group of nets with their own rules; values left out are the board's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NetClass {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearance: Option<Coord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_width: Option<Coord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_diameter: Option<Coord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_drill: Option<Coord>,
    /// Net names of the class: exact names or patterns with `*` (any characters) and `?`
    /// (one character), e.g. `GND`, `+*V`, `/USB_D?`.
    #[serde(default)]
    pub nets: Vec<String>,
}

impl NetClass {
    pub fn matches(&self, net: &str) -> bool {
        self.nets.iter().any(|p| glob_match(p, net))
    }

    /// The class lists `net` by its exact name.
    pub fn lists(&self, net: &str) -> bool {
        self.nets.iter().any(|p| p == net)
    }
}

/// The rules a net's copper follows (its class's, else the board's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetRules {
    pub clearance: Coord,
    pub track_width: Coord,
    pub via_diameter: Coord,
    pub via_drill: Coord,
}

/// The name of the class of nets that are in no other.
pub const DEFAULT_NET_CLASS: &str = "Default";

impl DesignRules {
    /// The class of a net (`None`: the Default class).
    pub fn class_of(&self, net: &str) -> Option<&NetClass> {
        self.net_classes.iter().find(|c| c.lists(net)).or_else(|| self.net_classes.iter().find(|c| c.matches(net)))
    }

    /// Put a net into a class by its exact name (`None`: no longer listed by name, so
    /// in the Default class unless a pattern matches it).
    pub fn assign_net(&mut self, net: &str, class: Option<&str>) {
        for c in &mut self.net_classes {
            c.nets.retain(|p| p != net);
        }
        if let Some(c) = class.and_then(|name| self.net_classes.iter_mut().find(|c| c.name == name)) {
            c.nets.push(net.to_string());
        }
    }

    /// The rules of a net (`None`: copper without a net, which follows the Default class).
    pub fn for_net(&self, net: Option<&str>) -> NetRules {
        let class = net.and_then(|n| self.class_of(n));
        NetRules {
            clearance: class.and_then(|c| c.clearance).unwrap_or(self.clearance),
            track_width: class.and_then(|c| c.track_width).unwrap_or(self.track_width),
            via_diameter: class.and_then(|c| c.via_diameter).unwrap_or(self.via_diameter),
            via_drill: class.and_then(|c| c.via_drill).unwrap_or(self.via_drill),
        }
    }

    /// The largest clearance of any class (for search distances).
    pub fn max_clearance(&self) -> Coord {
        self.net_classes.iter().filter_map(|c| c.clearance).fold(self.clearance, Coord::max)
    }
}

/// Does `name` match `pattern` (`*`: any characters, `?`: one character)?
pub fn glob_match(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    // Greedy with backtracking to the last `*`.
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < n.len() {
        if i < p.len() && (p[i] == '?' || p[i] == n[j]) {
            i += 1;
            j += 1;
        } else if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if let Some((si, sj)) = star {
            i = si + 1;
            j = sj + 1;
            star = Some((si, sj + 1));
        } else {
            return false;
        }
    }
    p[i..].iter().all(|&c| c == '*')
}

fn default_edge_clearance() -> Coord {
    mm(0.5)
}

fn default_mask_expansion() -> Coord {
    mm(0.05)
}

fn default_thermal_gap() -> Coord {
    mm(0.5)
}

fn default_min_silk_width() -> Coord {
    mm(0.15)
}

fn default_min_text_height() -> Coord {
    mm(0.8)
}

fn default_thermal_spoke() -> Coord {
    mm(0.5)
}

impl Default for DesignRules {
    fn default() -> Self {
        DesignRules {
            clearance: mm(0.2),
            edge_clearance: default_edge_clearance(),
            track_width: mm(0.25),
            via_diameter: mm(0.6),
            via_drill: mm(0.3),
            min_track_width: mm(0.15),
            min_drill: mm(0.2),
            min_silk_width: default_min_silk_width(),
            min_text_height: default_min_text_height(),
            thermal_gap: default_thermal_gap(),
            thermal_spoke: default_thermal_spoke(),
            mask_expansion: default_mask_expansion(),
            paste_margin: 0,
            net_classes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Board {
    pub layers: Vec<BoardLayer>,
    #[serde(default)]
    pub rules: DesignRules,
    #[serde(default)]
    pub footprints: Store<FootprintInstance>,
    /// Reference and value texts of the footprints.
    #[serde(default)]
    pub fields: Store<FootprintField>,
    #[serde(default)]
    pub tracks: Store<Track>,
    #[serde(default)]
    pub vias: Store<Via>,
    #[serde(default)]
    pub zones: Store<Zone>,
    #[serde(default)]
    pub keepouts: Store<Keepout>,
    /// Board outline (on [`LayerId::OUTLINE`]) and other drawings.
    #[serde(default)]
    pub graphics: Store<BoardGraphic>,
    #[serde(default)]
    pub texts: Store<BoardText>,
    /// Images (SVG) on layers.
    #[serde(default, skip_serializing_if = "Store::is_empty")]
    pub images: Store<crate::image::BoardImage>,
    /// Severities and exclusions of the design rules check.
    #[serde(default, skip_serializing_if = "DrcSettings::is_default")]
    pub drc: DrcSettings,
    /// What the fab builds it from: thickness, copper, finish, colours (the job file).
    #[serde(default)]
    pub stackup: Stackup,
    /// The column layout of the BOM and position files.
    #[serde(default)]
    pub assembly: AssemblyPreset,
}

impl Default for Board {
    fn default() -> Self {
        Board::with_copper_layers(2)
    }
}

impl Board {
    /// Empty board with `copper` copper layers (≥ 2) and the standard technical layers.
    pub fn with_copper_layers(copper: u16) -> Self {
        assert!(copper >= 2, "a board needs at least two copper layers");
        let mut layers =
            vec![BoardLayer { id: LayerId::TOP_COPPER, name: "Top".into(), function: LayerFunction::Copper }];
        for n in 1..copper - 1 {
            layers.push(BoardLayer {
                id: LayerId::inner(n),
                name: format!("Inner {n}"),
                function: LayerFunction::Copper,
            });
        }
        layers.push(BoardLayer { id: LayerId::BOTTOM_COPPER, name: "Bottom".into(), function: LayerFunction::Copper });
        use LayerFunction as F;
        for (id, name, function) in [
            (LayerId::TOP_SILK, "Top Silkscreen", F::Silkscreen),
            (LayerId::BOTTOM_SILK, "Bottom Silkscreen", F::Silkscreen),
            (LayerId::TOP_MASK, "Top Solder Mask", F::SolderMask),
            (LayerId::BOTTOM_MASK, "Bottom Solder Mask", F::SolderMask),
            (LayerId::TOP_PASTE, "Top Paste", F::SolderPaste),
            (LayerId::BOTTOM_PASTE, "Bottom Paste", F::SolderPaste),
            (LayerId::TOP_FAB, "Top Fabrication", F::Fabrication),
            (LayerId::BOTTOM_FAB, "Bottom Fabrication", F::Fabrication),
            (LayerId::TOP_COURTYARD, "Top Courtyard", F::Courtyard),
            (LayerId::BOTTOM_COURTYARD, "Bottom Courtyard", F::Courtyard),
            (LayerId::OUTLINE, "Board Outline", F::Outline),
        ] {
            layers.push(BoardLayer { id, name: name.into(), function });
        }
        Board {
            layers,
            rules: DesignRules::default(),
            footprints: Store::default(),
            fields: Store::default(),
            tracks: Store::default(),
            vias: Store::default(),
            zones: Store::default(),
            keepouts: Store::default(),
            graphics: Store::default(),
            texts: Store::default(),
            images: Store::default(),
            drc: DrcSettings::default(),
            stackup: Stackup::default(),
            assembly: AssemblyPreset::default(),
        }
    }

    pub fn copper_layers(&self) -> impl Iterator<Item = &BoardLayer> {
        self.layers.iter().filter(|l| l.function == LayerFunction::Copper)
    }

    pub fn footprint_of(&self, component: Id) -> Option<&FootprintInstance> {
        self.footprints.iter().find(|f| f.component == component)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_layer_stack() {
        let b = Board::with_copper_layers(4);
        let copper: Vec<LayerId> = b.copper_layers().map(|l| l.id).collect();
        assert_eq!(copper, vec![LayerId(0), LayerId(1), LayerId(2), LayerId::BOTTOM_COPPER]);
    }
}

#[cfg(test)]
mod net_class_tests {
    use super::*;

    #[test]
    fn patterns() {
        assert!(glob_match("GND", "GND"));
        assert!(!glob_match("GND", "AGND"));
        assert!(glob_match("*GND", "AGND"));
        assert!(glob_match("+*V", "+3.3V"));
        assert!(!glob_match("+*V", "+3.3V0"));
        assert!(glob_match("/USB_D?", "/USB_D+"));
        assert!(glob_match("a*b*c", "aXbYbc"));
        assert!(glob_match("*", ""));
    }

    #[test]
    fn nets_follow_the_first_matching_class() {
        let mut rules = DesignRules {
            net_classes: vec![
                NetClass {
                    name: "Power".into(),
                    track_width: Some(mm(0.5)),
                    nets: vec!["+*".into(), "GND".into()],
                    ..Default::default()
                },
                NetClass {
                    name: "Wide".into(),
                    clearance: Some(mm(0.4)),
                    nets: vec!["*".into()],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let power = rules.for_net(Some("+5V"));
        assert_eq!((power.track_width, power.clearance), (mm(0.5), rules.clearance));
        assert_eq!(rules.class_of("SIG").unwrap().name, "Wide");
        assert_eq!(rules.for_net(Some("SIG")).clearance, mm(0.4));
        assert_eq!(rules.for_net(None).clearance, rules.clearance);
        assert_eq!(rules.max_clearance(), mm(0.4));
        // An exact name beats a pattern of an earlier class.
        rules.assign_net("+5V", Some("Wide"));
        assert_eq!(rules.class_of("+5V").unwrap().name, "Wide");
        rules.assign_net("+5V", None);
        assert_eq!(rules.class_of("+5V").unwrap().name, "Power");
        assert!(!rules.net_classes[1].lists("+5V"));
    }
}
