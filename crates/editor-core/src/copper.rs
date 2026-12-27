//! Board connectivity: which pads, tracks and vias touch (copper islands), which net each
//! island belongs to (from the schematic), and the ratsnest of unrouted connections.
//!
//! Nets are defined by the schematic only. A pad gets the net of its pin; tracks and vias
//! get the net of the pads in their island. An island with pads of several nets is a
//! short; an island without pads has no net. Pads without a pin (unmapped pads, and all
//! pads of board parts) get a net of their own per pad, `unconnected-(H1-Pad1)` as in
//! KiCad, so copper of another net touching them is a short.

use model::*;
use rustc_hash::FxHashMap as HashMap;

use crate::connectivity::Connectivity;
use crate::union_find::UnionFind;

/// A piece of copper.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CopperItem {
    Pad {
        footprint: Id,
        pad: Id,
    },
    Track(Id),
    Via(Id),
    /// One connected piece of a zone's fill.
    Zone {
        zone: Id,
        part: u32,
    },
    /// One piece of a drawing, text or image on a copper layer: copper without a net
    /// that connects nothing. Other copper keeps its clearance from it.
    Drawing {
        object: ObjectId,
        part: u32,
    },
}

impl CopperItem {
    /// The project object this copper belongs to (a pad: its footprint).
    pub fn object(self) -> ObjectId {
        match self {
            CopperItem::Pad { footprint, .. } => ObjectId::Footprint(footprint),
            CopperItem::Track(t) => ObjectId::Track(t),
            CopperItem::Via(v) => ObjectId::Via(v),
            CopperItem::Zone { zone, .. } => ObjectId::Zone(zone),
            CopperItem::Drawing { object, .. } => object,
        }
    }

    /// A pad, track or via: copper that tracks connect to (not a zone fill or a drawing).
    pub fn connects(self) -> bool {
        matches!(self, CopperItem::Pad { .. } | CopperItem::Track(_) | CopperItem::Via(_))
    }
}

/// Copper outline in board coordinates: a segment with round ends (tracks, vias, round
/// and oval pads) or a polygon (other pads).
#[derive(Clone, Debug, PartialEq)]
pub enum Geo {
    Capsule {
        a: Point,
        b: Point,
        r: Coord,
    },
    Polygon(Vec<Point>),
    /// A polygon grown by `r` all around, so with round corners of that radius: a
    /// round-rect pad is its inner rectangle grown by its corner radius. Exact, and no
    /// dearer than the polygon: distances are those to the polygon less `r`.
    Rounded {
        points: Vec<Point>,
        r: Coord,
    },
    /// Capsules along a polyline (arc tracks, as chords).
    Path {
        points: Vec<Point>,
        r: Coord,
    },
    /// Polygon with holes (zone fills).
    Region {
        outer: Vec<Point>,
        holes: Vec<Vec<Point>>,
    },
}

impl Geo {
    pub fn bounds(&self) -> Rect {
        match self {
            Geo::Capsule { a, b, r } => Rect::from_points(*a, *b).grow(*r),
            Geo::Path { points, r } => Rect::union_all(points.iter().map(|&q| Rect::from_points(q, q)))
                .unwrap_or(Rect::from_points(Point::ZERO, Point::ZERO))
                .grow(*r),
            Geo::Polygon(p) | Geo::Region { outer: p, .. } => {
                Rect::union_all(p.iter().map(|&q| Rect::from_points(q, q)))
                    .unwrap_or(Rect::from_points(Point::ZERO, Point::ZERO))
            }
            Geo::Rounded { points, r } => Geo::Polygon(points.clone()).bounds().grow(*r),
        }
    }

    /// Do the two shapes touch or overlap?
    pub fn touches(&self, other: &Geo) -> bool {
        match (self, other) {
            (Geo::Path { .. }, _) => self.capsules().any(|c| c.touches(other)),
            (_, Geo::Path { .. }) => other.capsules().any(|c| self.touches(&c)),
            // The polygon inside touches it, or it comes within the radius of its edges.
            (Geo::Rounded { points, r }, other) | (other, Geo::Rounded { points, r }) => {
                if Geo::Polygon(points.clone()).touches(other) {
                    return true;
                }
                let (theirs, their_r) = other.edges_and_radius();
                let reach = (r + their_r) as f64;
                edges(points).any(|(a, b)| theirs.iter().any(|&(c, d)| seg_seg_dist(a, b, c, d) <= reach))
            }
            (Geo::Capsule { a, b, r }, Geo::Capsule { a: c, b: d, r: s }) => {
                seg_seg_dist(*a, *b, *c, *d) <= (r + s) as f64
            }
            (Geo::Capsule { a, b, r }, Geo::Polygon(p)) | (Geo::Polygon(p), Geo::Capsule { a, b, r }) => {
                capsule_polygon(*a, *b, *r, p)
            }
            (Geo::Polygon(p), Geo::Polygon(q)) => polygon_polygon(p, q),
            (Geo::Region { outer, holes }, other) | (other, Geo::Region { outer, holes }) => {
                // Touches the outline, and isn't entirely inside a hole.
                let o = Geo::Polygon(outer.clone());
                match other {
                    Geo::Region { outer: q, holes: qh } => {
                        o.touches(&Geo::Polygon(q.clone()))
                            && !holes.iter().any(|h| polygon_in_hole(q, h))
                            && !qh.iter().any(|h| polygon_in_hole(outer, h))
                    }
                    _ => o.touches(other) && !holes.iter().any(|h| geo_in_hole(other, h)),
                }
            }
        }
    }

    /// Distance between the shapes (0 when they touch).
    pub fn distance(&self, other: &Geo) -> f64 {
        if self.touches(other) {
            return 0.0;
        }
        let (ea, ra) = self.edges_and_radius();
        let (eb, rb) = other.edges_and_radius();
        let mut d = f64::MAX;
        for &(a, b) in &ea {
            for &(c, e) in &eb {
                d = d.min(seg_seg_dist(a, b, c, e));
            }
        }
        (d - (ra + rb) as f64).max(0.0)
    }

    /// A point of the shape's outline (or axis).
    pub fn first_point(&self) -> Point {
        match self {
            Geo::Capsule { a, .. } => *a,
            Geo::Path { points, .. }
            | Geo::Polygon(points)
            | Geo::Rounded { points, .. }
            | Geo::Region { outer: points, .. } => points.first().copied().unwrap_or(Point::ZERO),
        }
    }

    /// The shortest gap between the shapes and the points on each that it lies between
    /// (0 and a common point when they touch).
    pub fn nearest(&self, other: &Geo) -> (f64, Point, Point) {
        let (ea, ra) = self.edges_and_radius();
        let (eb, rb) = other.edges_and_radius();
        let mut best = (f64::MAX, (0.0, 0.0), (0.0, 0.0));
        for &(a, b) in &ea {
            for &(c, e) in &eb {
                let (d, p, q) = seg_seg_closest(a, b, c, e);
                if d < best.0 {
                    best = (d, p, q);
                }
            }
        }
        let (d, p, q) = best;
        let pt = |x: (f64, f64)| Point::new(x.0.round() as Coord, x.1.round() as Coord);
        if d == f64::MAX {
            return (0.0, Point::ZERO, Point::ZERO);
        }
        let gap = d - (ra + rb) as f64;
        if self.touches(other) || gap <= 0.0 {
            let m = if d > 0.0 { ra as f64 / d } else { 0.0 };
            let c = pt((p.0 + (q.0 - p.0) * m.min(1.0), p.1 + (q.1 - p.1) * m.min(1.0)));
            return (0.0, c, c);
        }
        let (ux, uy) = ((q.0 - p.0) / d, (q.1 - p.1) / d);
        let a = pt((p.0 + ux * ra as f64, p.1 + uy * ra as f64));
        let b = pt((q.0 - ux * rb as f64, q.1 - uy * rb as f64));
        (gap, a, b)
    }

    /// Boundary segments (a capsule is its axis) and the radius around them.
    fn edges_and_radius(&self) -> (Vec<(Point, Point)>, Coord) {
        match self {
            Geo::Capsule { a, b, r } => (vec![(*a, *b)], *r),
            Geo::Path { points, r } => (points.windows(2).map(|w| (w[0], w[1])).collect(), *r),
            Geo::Polygon(p) => (edges(p).collect(), 0),
            Geo::Rounded { points, r } => (edges(points).collect(), *r),
            Geo::Region { outer, holes } => (edges(outer).chain(holes.iter().flat_map(|h| edges(h))).collect(), 0),
        }
    }

    /// A path as its capsules; other shapes as themselves.
    pub fn capsules(&self) -> Box<dyn Iterator<Item = Geo> + '_> {
        match self {
            Geo::Path { points, r } => {
                Box::new(points.windows(2).map(move |w| Geo::Capsule { a: w[0], b: w[1], r: *r }))
            }
            other => Box::new(std::iter::once(other.clone())),
        }
    }

    /// Does the shape contain `p`?
    pub fn contains(&self, p: Point) -> bool {
        match self {
            Geo::Capsule { a, b, r } => point_seg_dist(p, *a, *b) <= *r as f64,
            Geo::Path { points, r } => points.windows(2).any(|w| point_seg_dist(p, w[0], w[1]) <= *r as f64),
            Geo::Polygon(poly) => point_in_polygon(p, poly),
            Geo::Rounded { points, r } => {
                point_in_polygon(p, points) || edges(points).any(|(a, b)| point_seg_dist(p, a, b) <= *r as f64)
            }
            Geo::Region { outer, holes } => {
                point_in_polygon(p, outer)
                    && !holes
                        .iter()
                        .any(|h| point_in_polygon(p, h) && edges(h).all(|(a, b)| point_seg_dist(p, a, b) > 0.5))
            }
        }
    }
}

/// Copper layers as a bit set (bit = [`LayerId`] number).
pub type LayerMask = u64;

pub fn layer_bit(l: LayerId) -> LayerMask {
    if l.is_copper() { 1 << l.0 } else { 0 }
}

#[derive(Clone, Debug)]
pub struct Copper {
    pub item: CopperItem,
    pub layers: LayerMask,
    pub geo: Geo,
    /// Where ratsnest lines attach (pad center, track end, via center).
    pub anchors: Vec<Point>,
    /// Island (set of touching items) index.
    pub island: u32,
    /// Net index into [`BoardConnectivity::nets`].
    pub net: Option<u32>,
    /// Tracks and vias that need attention after schematic changes.
    pub flag: Option<Flag>,
}

/// Why a track or via is flagged. Copper is never deleted because the schematic changed;
/// it is flagged instead, for the user to fix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flag {
    /// Its island connects pads of different nets.
    Short,
    /// It touches no pad (e.g. the component it was routed to was deleted).
    Unconnected,
}

/// An unrouted connection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RatsLine {
    pub net: u32,
    pub a: Point,
    pub b: Point,
}

#[derive(Clone, Debug, Default)]
pub struct BoardConnectivity {
    pub items: Vec<Copper>,
    /// Net names (schematic nets that have pads on the board).
    pub nets: Vec<String>,
    pub ratsnest: Vec<RatsLine>,
    /// Islands connecting pads of different nets: the nets and a point on the island.
    pub shorts: Vec<(Vec<String>, Point)>,
    /// Filled copper of the zones.
    pub fills: Vec<crate::zones::ZoneFill>,
    /// Non-plated drill holes (mounting holes, alignment pegs, mechanical slots), which
    /// have no copper layers but pass through every copper layer.
    pub npth_holes: Vec<NpthHole>,
    /// Zones that wait to be filled (see [`Self::build_filling`]).
    pub unfilled: Vec<Id>,
    /// How long each fill took.
    pub fill_times: Vec<(Id, web_time::Duration)>,
    index: HashMap<CopperItem, usize>,
    net_index: HashMap<String, u32>,
    /// Bounding boxes of `items`, built on the first [`BoardConnectivity::query`].
    spatial: std::sync::OnceLock<rstar::RTree<Bounds>>,
}

/// An item's bounding box in [`BoardConnectivity::spatial`].
#[derive(Clone, Debug, PartialEq)]
struct Bounds {
    item: usize,
    env: rstar::AABB<[i64; 2]>,
}

impl rstar::RTreeObject for Bounds {
    type Envelope = rstar::AABB<[i64; 2]>;
    fn envelope(&self) -> Self::Envelope {
        self.env
    }
}

fn aabb(r: Rect) -> rstar::AABB<[i64; 2]> {
    rstar::AABB::from_corners([r.min.x, r.min.y], [r.max.x, r.max.y])
}

impl BoardConnectivity {
    /// With all zones filled.
    pub fn build(project: &Project, sch: &Connectivity) -> BoardConnectivity {
        Self::build_filling(project, sch, &|_| true)
    }

    /// With the zones filled that `fill` is true for. The others ([`Self::unfilled`]) count as
    /// connecting what is inside their outline: their net's pads don't show as unrouted
    /// and stitching vias keep their net.
    pub fn build_filling(project: &Project, sch: &Connectivity, fill: &dyn Fn(&Zone) -> bool) -> BoardConnectivity {
        // Zone fills need the nets of tracks and vias, and connect copper themselves:
        // first without zones, then with the fills.
        let first = Self::build_with(project, sch, &[], &[]);
        if project.board.zones.is_empty() {
            return first;
        }
        let (fills, times) = crate::zones::fill_zones(project, &first, fill);
        let unfilled: Vec<&Zone> = project.board.zones.iter().filter(|z| !fill(z)).collect();
        let joined: Vec<Vec<usize>> = unfilled.iter().map(|z| first.inside(project, z)).collect();
        let mut bc = Self::build_with(project, sch, &fills, &joined);
        bc.fills = fills;
        bc.fill_times = times;
        bc.unfilled = unfilled.iter().map(|z| z.id).collect();
        bc
    }

    /// The items (their indices) a fill of `z` would likely connect: copper of its net, and
    /// vias without a net, inside its outline. Vias inside several zones go by the one with
    /// the highest priority.
    fn inside(&self, project: &Project, z: &Zone) -> Vec<usize> {
        let Some(net) = self.net_index(self.zone_net(z)) else { return Vec::new() };
        let within =
            |z: &Zone, p: Point| point_in_polygon(p, &z.outline) && !z.holes.iter().any(|h| point_in_polygon(p, h));
        let bit = layer_bit(z.layer);
        let above: Vec<&Zone> = (project.board.zones.iter())
            .filter(|o| o.layer == z.layer && o.priority > z.priority && self.zone_net(o) != self.zone_net(z))
            .collect();
        let connects = |c: &Copper| match c.item {
            CopperItem::Pad { .. } => c.net == Some(net) && z.connection != ZoneConnection::None,
            CopperItem::Track(_) => c.net == Some(net),
            CopperItem::Via(_) => c.net.is_none_or(|n| n == net),
            _ => false,
        };
        (0..self.items.len())
            .filter(|&i| {
                let c = &self.items[i];
                c.layers & bit != 0
                    && connects(c)
                    && c.anchors.iter().any(|&p| within(z, p) && !above.iter().any(|o| within(o, p)))
            })
            .collect()
    }

    /// `joined`: items that count as connected though they don't touch.
    fn build_with(
        project: &Project,
        sch: &Connectivity,
        fills: &[crate::zones::ZoneFill],
        joined: &[Vec<usize>],
    ) -> BoardConnectivity {
        let mut bc = BoardConnectivity::default();
        // Pad nets: (component, pad name) → net.
        let mut pad_net: HashMap<(Id, &str), u32> = HashMap::default();
        for net in &sch.nets {
            for pin in &net.pins {
                for pad in &pin.pads {
                    let n = bc.intern(&net.name);
                    pad_net.insert((pin.component, pad.as_str()), n);
                }
            }
        }
        let board = &project.board;

        // Items.
        let mut pad_nets: Vec<u32> = Vec::new();
        for f in board.footprints.iter() {
            let Some(fp) = crate::query::footprint_of_instance(project, f) else { continue };
            let component = project.schematic.components.get(f.component);
            let board_part =
                component.is_some_and(|c| project.library.parts.get(c.part).is_some_and(Part::is_board_part));
            let refdes = component.map_or("?", |c| c.refdes.as_str());
            let t = f.transform();
            for pad in fp.pads.iter() {
                let Some(layers) = pad_layers(board, f, pad) else {
                    if let Some(h) = crate::fab::pad_hole(pad, &t) {
                        let geo = Geo::Capsule { a: h.a, b: h.b, r: h.diameter / 2 };
                        bc.npth_holes.push(NpthHole { footprint: f.id, geo });
                    }
                    continue;
                };
                let center = t.point(pad.pos);
                // Pads without a pin (and all pads of board parts) get a net of their own.
                let net = match pad_net.get(&(f.component, pad.name.as_str())) {
                    Some(&n) if !board_part => n,
                    _ => bc.intern(&format!("unconnected-({refdes}-Pad{})", pad.name)),
                };
                bc.items.push(Copper {
                    item: CopperItem::Pad { footprint: f.id, pad: pad.id },
                    layers,
                    geo: pad_geo(pad, &t),
                    anchors: vec![center],
                    island: 0,
                    net: None,
                    flag: None,
                });
                pad_nets.push(net);
            }
        }
        let pads = bc.items.len();
        for tr in board.tracks.iter() {
            bc.items.push(Copper {
                item: CopperItem::Track(tr.id),
                layers: layer_bit(tr.layer),
                geo: track_geo(tr),
                anchors: vec![tr.a, tr.b],
                island: 0,
                net: None,
                flag: None,
            });
        }
        for v in board.vias.iter() {
            bc.items.push(Copper {
                item: CopperItem::Via(v.id),
                layers: via_layers(board, v),
                geo: Geo::Capsule { a: v.pos, b: v.pos, r: v.diameter / 2 },
                anchors: vec![v.pos],
                island: 0,
                net: None,
                flag: None,
            });
        }
        for fill in fills {
            for (part, shape) in fill.shapes.iter().enumerate() {
                let Some((outer, holes)) = shape.split_first() else { continue };
                bc.items.push(Copper {
                    item: CopperItem::Zone { zone: fill.zone, part: part as u32 },
                    layers: layer_bit(fill.layer),
                    geo: Geo::Region { outer: outer.clone(), holes: holes.to_vec() },
                    anchors: vec![outer[0]],
                    island: 0,
                    net: None,
                    flag: None,
                });
            }
        }
        for (object, layer, geos) in drawing_copper(project) {
            for (part, geo) in geos.into_iter().enumerate() {
                let anchor = geo.first_point();
                bc.items.push(Copper {
                    item: CopperItem::Drawing { object, part: part as u32 },
                    layers: layer_bit(layer),
                    geo,
                    anchors: vec![anchor],
                    island: 0,
                    net: None,
                    flag: None,
                });
            }
        }
        bc.index = bc.items.iter().enumerate().map(|(i, c)| (c.item, i)).collect();

        // Islands.
        let mut uf = UnionFind::new(bc.items.len());
        let bounds: Vec<Rect> = bc.items.iter().map(|c| c.geo.bounds()).collect();
        // Zone fills can have many thousand vertices: indexed.
        let regions: HashMap<usize, RegionIndex> = (0..bc.items.len())
            .filter_map(|i| match &bc.items[i].geo {
                Geo::Region { outer, holes } => Some((i, RegionIndex::new(outer, holes))),
                _ => None,
            })
            .collect();
        let grid = Grid::new(&bounds);
        grid.pairs(|i, j| {
            let (a, b) = (&bc.items[i], &bc.items[j]);
            if a.layers & b.layers == 0
                || !bounds[i].intersects(&bounds[j])
                || matches!(a.item, CopperItem::Drawing { .. })
                || matches!(b.item, CopperItem::Drawing { .. })
                || uf.find(i) == uf.find(j)
            {
                return;
            }
            let touch = match (regions.get(&i), regions.get(&j)) {
                (Some(r), Some(q)) => r.touches_region(q),
                (Some(r), None) => r.touches(&b.geo),
                (None, Some(q)) => q.touches(&a.geo),
                (None, None) => a.geo.touches(&b.geo),
            };
            if touch {
                uf.union(i, j);
            }
        });
        // Pads, tracks and vias come first in `items`, whatever is filled.
        for items in joined {
            for pair in items.windows(2) {
                uf.union(pair[0], pair[1]);
            }
        }
        let mut island_of_root: HashMap<usize, u32> = HashMap::default();
        for i in 0..bc.items.len() {
            let root = uf.find(i);
            let n = island_of_root.len() as u32;
            bc.items[i].island = *island_of_root.entry(root).or_insert(n);
        }

        // Island nets and shorts.
        let islands = island_of_root.len();
        let mut island_nets: Vec<Vec<u32>> = vec![Vec::new(); islands];
        for (i, &n) in pad_nets.iter().enumerate() {
            let v = &mut island_nets[bc.items[i].island as usize];
            if !v.contains(&n) {
                v.push(n);
            }
            bc.items[i].net = Some(n);
        }
        for c in &mut bc.items[pads..] {
            let nets = &island_nets[c.island as usize];
            c.net = nets.first().copied();
            c.flag = match nets.len() {
                _ if matches!(c.item, CopperItem::Zone { .. } | CopperItem::Drawing { .. }) => None,
                0 => Some(Flag::Unconnected),
                1 => None,
                _ => Some(Flag::Short),
            };
        }
        for (island, nets) in island_nets.iter().enumerate() {
            if nets.len() > 1 {
                let at = bc.items.iter().find(|c| c.island as usize == island).map_or(Point::ZERO, |c| c.anchors[0]);
                let mut names: Vec<String> = nets.iter().map(|&n| bc.nets[n as usize].clone()).collect();
                names.sort();
                bc.shorts.push((names, at));
            }
        }

        // Ratsnest per net: anchors of the net's copper, already-connected ones by island.
        let mut by_net: Vec<Vec<usize>> = vec![Vec::new(); bc.nets.len()];
        for (i, c) in bc.items.iter().enumerate() {
            if let Some(n) = c.net {
                by_net[n as usize].push(i);
            }
        }
        for (net, items) in by_net.iter().enumerate() {
            let pads_islands: std::collections::HashSet<u32> =
                items.iter().filter(|&&i| i < pads).map(|&i| bc.items[i].island).collect();
            if pads_islands.len() < 2 {
                continue;
            }
            let mut points = Vec::new();
            let mut island = Vec::new();
            for &i in items.iter().filter(|&&i| !matches!(bc.items[i].item, CopperItem::Zone { .. })) {
                for &p in &bc.items[i].anchors {
                    points.push([p.x as f64, p.y as f64]);
                    island.push(bc.items[i].island);
                }
            }
            for (a, b) in mst(&points, &island) {
                let pt = |k: usize| Point::new(points[k][0] as Coord, points[k][1] as Coord);
                bc.ratsnest.push(RatsLine { net: net as u32, a: pt(a), b: pt(b) });
            }
        }
        bc
    }

    fn intern(&mut self, name: &str) -> u32 {
        if let Some(&n) = self.net_index.get(name) {
            return n;
        }
        let n = self.nets.len() as u32;
        self.nets.push(name.to_string());
        self.net_index.insert(name.to_string(), n);
        n
    }

    pub fn get(&self, item: CopperItem) -> Option<&Copper> {
        self.index.get(&item).map(|&i| &self.items[i])
    }

    /// Net of a pad, track or via.
    pub fn net_of(&self, item: CopperItem) -> Option<&str> {
        self.get(item).and_then(|c| c.net).map(|n| self.nets[n as usize].as_str())
    }

    /// The clearance of each net's class, by net index.
    pub fn clearances(&self, rules: &DesignRules) -> Clearances {
        Clearances {
            nets: self.nets.iter().map(|n| rules.for_net(Some(n)).clearance).collect(),
            default: rules.clearance,
            max: rules.max_clearance(),
        }
    }

    pub fn net_index(&self, name: &str) -> Option<u32> {
        self.net_index.get(name).copied()
    }

    /// The net zone `z` is on now ("": none): the one called `z.net` while there is one,
    /// else its anchor pad's (the net was renamed in the schematic; the zone follows).
    /// A name no net has and no anchor: that name (the design rule check says so).
    pub fn zone_net<'a>(&'a self, z: &'a Zone) -> &'a str {
        if z.net.is_empty() || self.net_index(&z.net).is_some() {
            return &z.net;
        }
        let pad = z.anchor.map(|a| CopperItem::Pad { footprint: a.footprint, pad: a.pad });
        pad.and_then(|p| self.net_of(p)).unwrap_or(&z.net)
    }

    /// A pad of net `name` for a zone to remember it by ([`Zone::anchor`]).
    pub fn anchor_of(&self, name: &str) -> Option<PadRef> {
        self.items_of_net(self.net_index(name)?).find_map(|c| match c.item {
            CopperItem::Pad { footprint, pad } => Some(PadRef { footprint, pad }),
            _ => None,
        })
    }

    /// Copper of a net.
    pub fn items_of_net(&self, net: u32) -> impl Iterator<Item = &Copper> {
        self.items.iter().filter(move |c| c.net == Some(net))
    }

    /// Flagged tracks and vias.
    pub fn flagged(&self) -> impl Iterator<Item = &Copper> {
        self.items.iter().filter(|c| c.flag.is_some())
    }

    /// Number of unrouted connections.
    pub fn unrouted(&self) -> usize {
        self.ratsnest.len()
    }

    /// Copper whose bounding box intersects `r` (an R-tree, built on the first call).
    pub fn query(&self, r: Rect) -> impl Iterator<Item = &Copper> {
        let tree = self.spatial.get_or_init(|| {
            rstar::RTree::bulk_load(
                self.items.iter().enumerate().map(|(item, c)| Bounds { item, env: aabb(c.geo.bounds()) }).collect(),
            )
        });
        tree.locate_in_envelope_intersecting(aabb(r)).map(|b| &self.items[b.item])
    }

    /// The anchor (pad or via center, track end) on `layer` nearest to `p`, within `tol`.
    pub fn nearest_anchor(&self, p: Point, layer: LayerId, tol: Coord) -> Option<(Point, &Copper)> {
        let bit = layer_bit(layer);
        self.query(Rect::around(p, tol))
            .filter(|c| c.layers & bit != 0 && c.item.connects())
            .flat_map(|c| c.anchors.iter().map(move |&a| (a, c)))
            .map(|(a, c)| ((a - p).length(), a, c))
            .filter(|(d, _, _)| *d <= tol as f64)
            .min_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, a, c)| (a, c))
    }

    /// Copper on `layer` containing `p` (pads first, then vias, then tracks, then zone
    /// fills). Not drawings: they belong to no net and connect nothing (see
    /// [`drawing_at`](Self::drawing_at)).
    pub fn at(&self, p: Point, layer: LayerId) -> Option<&Copper> {
        let bit = layer_bit(layer);
        let rank = |c: &Copper| match c.item {
            CopperItem::Pad { .. } => 0,
            CopperItem::Via(_) => 1,
            CopperItem::Track(_) => 2,
            CopperItem::Zone { .. } | CopperItem::Drawing { .. } => 3,
        };
        self.query(Rect::around(p, 0))
            .filter(|c| c.layers & bit != 0 && !matches!(c.item, CopperItem::Drawing { .. }) && c.geo.contains(p))
            .min_by_key(|c| rank(c))
    }

    /// A drawing, text or image on copper layer `layer` containing `p`.
    pub fn drawing_at(&self, p: Point, layer: LayerId) -> Option<&Copper> {
        let bit = layer_bit(layer);
        self.query(Rect::around(p, 0))
            .find(|c| c.layers & bit != 0 && matches!(c.item, CopperItem::Drawing { .. }) && c.geo.contains(p))
    }

    /// [`at`](Self::at) without zones: the pad, via or track a track ending at `p`
    /// connects to. (A track's end inside a zone isn't joined to it by the router: the
    /// zone's fill decides that.)
    pub fn item_at(&self, p: Point, layer: LayerId) -> Option<&Copper> {
        // `at` ranks zones last: anything else there comes first.
        self.at(p, layer).filter(|c| !matches!(c.item, CopperItem::Zone { .. }))
    }
}

/// Clearances by net (see [`BoardConnectivity::clearances`]).
#[derive(Clone, Debug)]
pub struct Clearances {
    nets: Vec<Coord>,
    /// Of copper without a net (the Default class).
    pub default: Coord,
    /// The largest of any class, for search distances.
    pub max: Coord,
}

impl Clearances {
    /// The clearance of a net's copper.
    pub fn of(&self, net: Option<u32>) -> Coord {
        net.and_then(|n| self.nets.get(n as usize).copied()).unwrap_or(self.default)
    }

    /// The clearance between copper of two nets: the larger of their classes'.
    pub fn between(&self, a: Option<u32>, b: Option<u32>) -> Coord {
        self.of(a).max(self.of(b))
    }
}

/// Largest distance of an arc track's chords from the true arc; their capsules are
/// that much wider so the copper covers the arc.
pub const ARC_ERROR: Coord = 1_000;

/// Copper of a track: a capsule, or for arcs capsules along chords.
pub fn track_geo(tr: &Track) -> Geo {
    match tr.mid {
        None => Geo::Capsule { a: tr.a, b: tr.b, r: tr.width / 2 },
        Some(_) => {
            let points = tr.path(ARC_ERROR);
            if points.len() == 2 {
                Geo::Capsule { a: tr.a, b: tr.b, r: tr.width / 2 }
            } else {
                Geo::Path { points, r: tr.width / 2 + ARC_ERROR }
            }
        }
    }
}

/// Drawings, texts and images on copper layers, as the copper they leave: (object,
/// layer, shapes). Texts are their box (from the font's advance, cap height and
/// descender), images their box: obstacles needn't follow every glyph or stroke.
/// Dashed outlines count whole.
pub fn drawing_copper(project: &Project) -> Vec<(ObjectId, LayerId, Vec<Geo>)> {
    let board = &project.board;
    let mut out = Vec::new();
    for g in board.graphics.iter().filter(|g| g.layer.is_copper()) {
        out.push((ObjectId::BoardGraphic(g.id), g.layer, shape_geo(&g.shape)));
    }
    for t in board.texts.iter().filter(|t| t.layer.is_copper()) {
        if let Some(b) = text_box(&t.text, t.layer.is_bottom()) {
            out.push((ObjectId::BoardText(t.id), t.layer, vec![b]));
        }
    }
    for im in board.images.iter().filter(|i| i.layer.is_copper() && project.images.get(i.image).is_some()) {
        out.push((ObjectId::BoardImage(im.id), im.layer, vec![Geo::Polygon(im.at.corners().to_vec())]));
    }
    out
}

/// Width of strokes drawn with width 0 (as the Gerber export draws them).
const HAIRLINE: Coord = 100_000;

/// The copper of a drawing on a copper layer, as the Gerber export draws it.
pub fn shape_geo(shape: &Shape) -> Vec<Geo> {
    let r = |w: Coord| if w > 0 { w / 2 } else { HAIRLINE / 2 };
    let outline = |pts: Vec<Point>, width: Coord, fill: bool| {
        let mut out = Vec::new();
        if pts.is_empty() {
            return out;
        }
        if fill && pts.len() >= 3 {
            out.push(Geo::Polygon(pts.clone()));
            if width <= 0 {
                return out;
            }
        }
        let mut points = pts.clone();
        points.push(pts[0]);
        out.push(Geo::Path { points, r: r(width) });
        out
    };
    match shape {
        Shape::Line { a, b, width, .. } => vec![Geo::Capsule { a: *a, b: *b, r: r(*width) }],
        Shape::Arc { center, radius, start, sweep, width, .. } => {
            let points = crate::zones::arc_points(*center, *radius, *start, *sweep);
            vec![Geo::Path { points, r: r(*width) + ARC_ERROR }]
        }
        Shape::Circle { center, radius, width, fill: true, .. } => {
            vec![Geo::Capsule { a: *center, b: *center, r: radius + width.max(&0) / 2 }]
        }
        Shape::Circle { center, radius, width, .. } => {
            let points = crate::zones::arc_points(*center, *radius, Angle::ZERO, 360.0);
            vec![Geo::Path { points, r: r(*width) + ARC_ERROR }]
        }
        Shape::Rect { a, b, width, fill, radius, .. } => {
            let pts = if corner_radius(*a, *b, *radius) > 0 {
                rounded_rect_points(*a, *b, *radius)
            } else {
                vec![*a, Point::new(b.x, a.y), *b, Point::new(a.x, b.y)]
            };
            outline(pts, *width, *fill)
        }
        Shape::Polygon { points, width, fill, .. } => outline(points.clone(), *width, *fill),
    }
}

/// The box a text covers, placed (mirrored about its anchor first when `mirror`, as
/// texts on the bottom read from below). `None` when empty.
pub fn text_box(t: &Text, mirror: bool) -> Option<Geo> {
    if t.text.trim().is_empty() {
        return None;
    }
    let h = t.size as f64;
    let lines: Vec<&str> = t.text.split('\n').collect();
    // The metrics of the font the text is drawn in, in cap heights.
    let (advance, descent) = (font::advance() as f64, font::descent() as f64);
    let pitch = h * font::line_spacing() as f64;
    let below = (lines.len() - 1) as f64 * pitch;
    let first = match t.valign {
        VAlign::Bottom => below,
        VAlign::Center => (below - h) * 0.5,
        VAlign::Top => -h,
    };
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (row, line) in lines.iter().enumerate() {
        let w = line.chars().count() as f64 * advance * h;
        let x = match t.halign {
            HAlign::Left => 0.0,
            HAlign::Center => -w * 0.5,
            HAlign::Right => -w,
        };
        let y = first - row as f64 * pitch;
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y - descent * h), x1.max(x + w), y1.max(y + h));
    }
    if mirror {
        (x0, x1) = (-x1, -x0);
    }
    let (s, c) = t.rotation.radians().sin_cos();
    let corner =
        |x: f64, y: f64| t.pos + Point::new((x * c - y * s).round() as Coord, (x * s + y * c).round() as Coord);
    Some(Geo::Polygon(vec![corner(x0, y0), corner(x1, y0), corner(x1, y1), corner(x0, y1)]))
}

/// Copper layers of a placed pad; `None` for non-plated holes.
pub fn pad_layers(board: &Board, f: &FootprintInstance, pad: &Pad) -> Option<LayerMask> {
    match pad.kind {
        PadKind::Smd => Some(layer_bit(LayerId::for_footprint(FootprintLayer::Copper, pad.side(f.side)))),
        PadKind::ThroughHole { .. } => Some(board.copper_layers().fold(0, |a, l| a | layer_bit(l.id))),
        PadKind::NonPlatedHole { .. } => None,
    }
}

/// Copper layers a via spans.
pub fn via_layers(board: &Board, v: &Via) -> LayerMask {
    let (lo, hi) = (v.from.0.min(v.to.0), v.from.0.max(v.to.0));
    board.copper_layers().filter(|l| (lo..=hi).contains(&l.id.0)).fold(0, |a, l| a | layer_bit(l.id))
}

/// A non-plated drill hole ([`BoardConnectivity::npth_holes`]).
#[derive(Clone, Debug)]
pub struct NpthHole {
    /// The placed footprint it belongs to.
    pub footprint: Id,
    pub geo: Geo,
}

/// Copper of a via.
pub fn via_geo(v: &Via) -> Geo {
    Geo::Capsule { a: v.pos, b: v.pos, r: v.diameter / 2 }
}

/// The copper of every pad of a placed footprint: (pad id, layers, outline).
pub fn footprint_copper(project: &Project, f: &FootprintInstance) -> Vec<(Id, LayerMask, Geo)> {
    let Some(fp) = crate::query::footprint_of_instance(project, f) else { return Vec::new() };
    let t = f.transform();
    fp.pads.iter().filter_map(|pad| Some((pad.id, pad_layers(&project.board, f, pad)?, pad_geo(pad, &t)))).collect()
}

/// The corner radius of a round-rect pad (as [`crate::fab::pad_outline`] has it).
fn round_rect_radius(pad: &Pad, ratio: f64) -> Coord {
    let short = pad.size.w.min(pad.size.h);
    ((ratio.clamp(0.0, 0.5) * short as f64) as Coord).clamp(0, short / 2)
}

/// Outline of a placed pad: the shape [`crate::fab::pad_outline`] gives the painter
/// and the Gerber files, as copper geometry.
pub fn pad_geo(pad: &Pad, t: &Transform) -> Geo {
    let (w, h) = (pad.size.w, pad.size.h);
    let local = |x: Coord, y: Coord| t.point(pad.pos + Point::new(x, y).rotated(pad.rotation));
    match &pad.shape {
        PadShape::Circle => Geo::Capsule { a: t.point(pad.pos), b: t.point(pad.pos), r: w.min(h) / 2 },
        PadShape::Oval => {
            let r = w.min(h) / 2;
            let (dx, dy) = if w >= h { (w / 2 - r, 0) } else { (0, h / 2 - r) };
            Geo::Capsule { a: local(-dx, -dy), b: local(dx, dy), r }
        }
        // The rectangle between the corner centres, grown by the corner radius (as
        // `fab::pad_outline` has it: the painter and the Gerber files).
        PadShape::RoundRect { ratio } if round_rect_radius(pad, *ratio) > 0 => {
            let r = round_rect_radius(pad, *ratio);
            let (x, y) = (w / 2 - r, h / 2 - r);
            Geo::Rounded { points: vec![local(-x, -y), local(x, -y), local(x, y), local(-x, y)], r }
        }
        PadShape::Rect | PadShape::RoundRect { .. } => {
            let (x, y) = (w / 2, h / 2);
            Geo::Polygon(vec![local(-x, -y), local(x, -y), local(x, y), local(-x, y)])
        }
        PadShape::Polygon { points } => Geo::Polygon(points.iter().map(|&q| local(q.x, q.y)).collect()),
    }
}

// ---------------------------------------------------------------------------------------
// Geometry (f64; coordinates are nm, well within f64 precision)

fn f(p: Point) -> (f64, f64) {
    (p.x as f64, p.y as f64)
}

fn cross(o: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
}

pub fn point_seg_dist(p: Point, a: Point, b: Point) -> f64 {
    let (p, a, b) = (f(p), f(a), f(b));
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    ((a.0 + t * dx - p.0).powi(2) + (a.1 + t * dy - p.1).powi(2)).sqrt()
}

fn segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    let (a, b, c, d) = (f(a), f(b), f(c), f(d));
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0)) && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

pub fn seg_seg_dist(a: Point, b: Point, c: Point, d: Point) -> f64 {
    if segments_cross(a, b, c, d) {
        return 0.0;
    }
    point_seg_dist(a, c, d).min(point_seg_dist(b, c, d)).min(point_seg_dist(c, a, b)).min(point_seg_dist(d, a, b))
}

/// The closest point to `p` on segment `ab`.
fn seg_closest(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> (f64, f64) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0) };
    (a.0 + t * dx, a.1 + t * dy)
}

/// Distance between segments `ab` and `cd` and the closest points on each.
pub(crate) fn seg_seg_closest(a: Point, b: Point, c: Point, d: Point) -> (f64, (f64, f64), (f64, f64)) {
    let (fa, fb, fc, fd) = (f(a), f(b), f(c), f(d));
    if segments_cross(a, b, c, d) {
        // The crossing point.
        let r = (fb.0 - fa.0, fb.1 - fa.1);
        let s = (fd.0 - fc.0, fd.1 - fc.1);
        let den = r.0 * s.1 - r.1 * s.0;
        let t = ((fc.0 - fa.0) * s.1 - (fc.1 - fa.1) * s.0) / den;
        let x = (fa.0 + t * r.0, fa.1 + t * r.1);
        return (0.0, x, x);
    }
    let dist = |p: (f64, f64), q: (f64, f64)| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
    [
        (fa, seg_closest(fa, fc, fd)),
        (fb, seg_closest(fb, fc, fd)),
        (seg_closest(fc, fa, fb), fc),
        (seg_closest(fd, fa, fb), fd),
    ]
    .into_iter()
    .map(|(p, q)| (dist(p, q), p, q))
    .min_by(|x, y| x.0.total_cmp(&y.0))
    .unwrap()
}

pub fn point_in_polygon(p: Point, poly: &[Point]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let (px, py) = f(p);
    let mut inside = false;
    for i in 0..n {
        let (a, b) = (f(poly[i]), f(poly[(i + 1) % n]));
        if (a.1 > py) != (b.1 > py) && px < (b.0 - a.0) * (py - a.1) / (b.1 - a.1) + a.0 {
            inside = !inside;
        }
    }
    // Points on the boundary count as inside.
    inside || (0..n).any(|i| point_seg_dist(p, poly[i], poly[(i + 1) % n]) < 0.5)
}

/// A polygon with holes, with its edges in a grid for fast point and shape queries
/// (zone fills have thousands of vertices).
pub struct RegionIndex {
    edges: Vec<(Point, Point)>,
    first: Point,
    origin: Point,
    cell: Coord,
    nx: i64,
    ny: i64,
    /// Edges per cell (row-major).
    cells: Vec<Vec<u32>>,
}

impl RegionIndex {
    pub fn new(outer: &[Point], holes: &[Vec<Point>]) -> RegionIndex {
        let edges: Vec<(Point, Point)> =
            std::iter::once(outer).chain(holes.iter().map(Vec::as_slice)).flat_map(edges).collect();
        let b = Rect::union_all(outer.iter().map(|&p| Rect::from_points(p, p)))
            .unwrap_or(Rect::from_points(Point::ZERO, Point::ZERO));
        let n = ((edges.len() as f64).sqrt().ceil() as i64).clamp(1, 512);
        let cell = (b.width().max(b.height()) / n).max(1_000) + 1;
        let (nx, ny) = (b.width() / cell + 1, b.height() / cell + 1);
        let mut cells = vec![Vec::new(); (nx * ny) as usize];
        let mut index = RegionIndex {
            edges: Vec::new(),
            first: outer.first().copied().unwrap_or_default(),
            origin: b.min,
            cell,
            nx,
            ny,
            cells: Vec::new(),
        };
        for (k, &(a, c)) in edges.iter().enumerate() {
            index.for_cells(Rect::from_points(a, c), |i| cells[i].push(k as u32));
        }
        index.edges = edges;
        index.cells = cells;
        index
    }

    fn for_cells(&self, r: Rect, mut f: impl FnMut(usize)) {
        let cx = |x: Coord| ((x - self.origin.x) / self.cell).clamp(0, self.nx - 1);
        let cy = |y: Coord| ((y - self.origin.y) / self.cell).clamp(0, self.ny - 1);
        if r.max.x < self.origin.x || r.max.y < self.origin.y {
            return;
        }
        for y in cy(r.min.y)..=cy(r.max.y) {
            for x in cx(r.min.x)..=cx(r.max.x) {
                f((y * self.nx + x) as usize);
            }
        }
    }

    /// Edges whose cells overlap `r` (possibly repeated).
    fn edges_near(&self, r: Rect, mut f: impl FnMut((Point, Point)) -> bool) -> bool {
        let mut hit = false;
        self.for_cells(r, |i| {
            if !hit {
                hit = self.cells[i].iter().any(|&k| f(self.edges[k as usize]));
            }
        });
        hit
    }

    /// Is `p` inside (or on the boundary)? Crossings of a ray to the right, along the
    /// cells of `p`'s row.
    pub fn contains(&self, p: Point) -> bool {
        let row = Rect::from_points(p, Point::new(Coord::MAX / 4, p.y));
        let mut crossings = std::collections::HashSet::new();
        let mut on_edge = false;
        self.for_cells(row, |i| {
            for &k in &self.cells[i] {
                let (a, b) = self.edges[k as usize];
                if point_seg_dist(p, a, b) < 0.5 {
                    on_edge = true;
                }
                let (fa, fb, (px, py)) = (f(a), f(b), f(p));
                if (fa.1 > py) != (fb.1 > py) && px < (fb.0 - fa.0) * (py - fa.1) / (fb.1 - fa.1) + fa.0 {
                    crossings.insert(k);
                }
            }
        });
        on_edge || crossings.len() % 2 == 1
    }

    /// Does the shape overlap the region (not just lie in a hole)?
    pub fn touches(&self, g: &Geo) -> bool {
        if let Geo::Path { .. } = g {
            return g.capsules().any(|c| self.touches(&c));
        }
        let b = g.bounds();
        let crosses = match g {
            Geo::Capsule { a, b: c, r } => self.edges_near(b.grow(1), |(p, q)| seg_seg_dist(*a, *c, p, q) <= *r as f64),
            Geo::Path { .. } => unreachable!("split into capsules above"),
            Geo::Polygon(poly) | Geo::Region { outer: poly, .. } => edges(poly)
                .any(|(p, q)| self.edges_near(Rect::from_points(p, q), |(c, d)| seg_seg_dist(p, q, c, d) < 0.5)),
            Geo::Rounded { points, r } => edges(points).any(|(p, q)| {
                self.edges_near(Rect::from_points(p, q).grow(r + 1), |(c, d)| seg_seg_dist(p, q, c, d) <= *r as f64)
            }),
        };
        if crosses {
            return true;
        }
        // No boundary contact: entirely inside, entirely outside, or the region inside it.
        let probe = match g {
            Geo::Capsule { a, .. } => *a,
            Geo::Path { points, .. } => points[0],
            Geo::Polygon(p) | Geo::Rounded { points: p, .. } | Geo::Region { outer: p, .. } => p[0],
        };
        self.contains(probe) || g.contains(self.first)
    }

    pub fn touches_region(&self, other: &RegionIndex) -> bool {
        other
            .edges
            .iter()
            .any(|&(p, q)| self.edges_near(Rect::from_points(p, q), |(c, d)| seg_seg_dist(p, q, c, d) < 0.5))
            || self.contains(other.first)
            || other.contains(self.first)
    }
}

fn edges(poly: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..poly.len()).map(move |i| (poly[i], poly[(i + 1) % poly.len()]))
}

/// Is the shape strictly inside the hole (not touching its edge)?
fn geo_in_hole(g: &Geo, hole: &[Point]) -> bool {
    match g {
        Geo::Capsule { a, b, r } => {
            point_in_polygon(*a, hole) && edges(hole).all(|(c, d)| seg_seg_dist(*a, *b, c, d) > *r as f64)
        }
        Geo::Path { .. } => g.capsules().all(|c| geo_in_hole(&c, hole)),
        Geo::Polygon(p) | Geo::Region { outer: p, .. } => polygon_in_hole(p, hole),
        Geo::Rounded { points, r } => {
            points.first().is_some_and(|&v| point_in_polygon(v, hole))
                && edges(points).all(|(a, b)| edges(hole).all(|(c, d)| seg_seg_dist(a, b, c, d) > *r as f64))
        }
    }
}

fn polygon_in_hole(p: &[Point], hole: &[Point]) -> bool {
    p.first().is_some_and(|&v| point_in_polygon(v, hole))
        && edges(p).all(|(a, b)| edges(hole).all(|(c, d)| seg_seg_dist(a, b, c, d) > 0.0))
}

fn capsule_polygon(a: Point, b: Point, r: Coord, poly: &[Point]) -> bool {
    point_in_polygon(a, poly) || edges(poly).any(|(c, d)| seg_seg_dist(a, b, c, d) <= r as f64)
}

fn polygon_polygon(p: &[Point], q: &[Point]) -> bool {
    p.first().is_some_and(|&v| point_in_polygon(v, q))
        || q.first().is_some_and(|&v| point_in_polygon(v, p))
        || edges(p).any(|(a, b)| edges(q).any(|(c, d)| seg_seg_dist(a, b, c, d) == 0.0))
}

// ---------------------------------------------------------------------------------------
// Broad phase, minimum spanning tree

/// Uniform grid over item bounds for finding candidate pairs.
pub(crate) struct Grid {
    cells: HashMap<(i64, i64), Vec<usize>>,
    /// Items too large for the grid; tested against everything.
    large: Vec<usize>,
    n: usize,
}

impl Grid {
    pub(crate) fn new(bounds: &[Rect]) -> Grid {
        let cell: Coord = 2_000_000;
        let mut cells: HashMap<(i64, i64), Vec<usize>> = HashMap::default();
        let mut large = Vec::new();
        for (i, b) in bounds.iter().enumerate() {
            let (x0, y0, x1, y1) = (b.min.x / cell, b.min.y / cell, b.max.x / cell, b.max.y / cell);
            if (x1 - x0 + 1) * (y1 - y0 + 1) > 16_384 {
                large.push(i);
                continue;
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    cells.entry((x, y)).or_default().push(i);
                }
            }
        }
        Grid { cells, large, n: bounds.len() }
    }

    /// Calls `f(i, j)` for candidate pairs (possibly more than once per pair).
    pub(crate) fn pairs(&self, mut f: impl FnMut(usize, usize)) {
        for items in self.cells.values() {
            for (k, &i) in items.iter().enumerate() {
                for &j in &items[k + 1..] {
                    f(i, j);
                }
            }
        }
        for &i in &self.large {
            for j in 0..self.n {
                if j != i {
                    f(i, j);
                }
            }
        }
    }
}

/// Minimum spanning tree over `points`, where points of the same `island` are connected
/// already. Returns index pairs of the missing connections.
pub fn mst(points: &[[f64; 2]], island: &[u32]) -> Vec<(usize, usize)> {
    let k = points.len();
    if k < 2 {
        return Vec::new();
    }
    let mut uf = UnionFind::new(k);
    let mut first: HashMap<u32, usize> = HashMap::default();
    for (i, &isl) in island.iter().enumerate() {
        match first.get(&isl) {
            Some(&j) => uf.union(i, j),
            None => {
                first.insert(isl, i);
            }
        }
    }
    let d2 = |a: usize, b: usize| {
        let (p, q) = (points[a], points[b]);
        (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)
    };
    let mut edges: Vec<(f64, usize, usize)> = Vec::new();
    if k <= 32 {
        for a in 0..k {
            for b in a + 1..k {
                if island[a] != island[b] {
                    edges.push((d2(a, b), a, b));
                }
            }
        }
    } else {
        let pts: Vec<delaunator::Point> = points.iter().map(|p| delaunator::Point { x: p[0], y: p[1] }).collect();
        let tri = delaunator::triangulate(&pts);
        for t in tri.triangles.as_chunks::<3>().0 {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                edges.push((d2(a, b), a, b));
            }
        }
        // Points delaunator skipped (duplicates, collinear input): nearest neighbour.
        let mut seen = vec![false; k];
        for &i in &tri.triangles {
            seen[i] = true;
        }
        for i in (0..k).filter(|&i| !seen[i]) {
            if let Some(j) = (0..k).filter(|&j| island[j] != island[i]).min_by(|&a, &b| d2(i, a).total_cmp(&d2(i, b))) {
                edges.push((d2(i, j), i, j));
            }
        }
    }
    edges.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    for (_, a, b) in edges {
        let (ra, rb) = (uf.find(a), uf.find(b));
        if ra != rb {
            uf.union(ra, rb);
            out.push((a, b));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_touch() {
        let track = Geo::Capsule { a: Point::mm(0.0, 0.0), b: Point::mm(10.0, 0.0), r: 125_000 };
        let pad =
            Geo::Polygon(vec![Point::mm(9.0, -1.0), Point::mm(11.0, -1.0), Point::mm(11.0, 1.0), Point::mm(9.0, 1.0)]);
        assert!(track.touches(&pad));
        let far = Geo::Polygon(vec![
            Point::mm(20.0, -1.0),
            Point::mm(22.0, -1.0),
            Point::mm(22.0, 1.0),
            Point::mm(20.0, 1.0),
        ]);
        assert!(!track.touches(&far));
        // Crossing tracks on the same layer touch.
        let cross = Geo::Capsule { a: Point::mm(5.0, -5.0), b: Point::mm(5.0, 5.0), r: 125_000 };
        assert!(track.touches(&cross));
        // Parallel with a gap.
        let par = Geo::Capsule { a: Point::mm(0.0, 0.3), b: Point::mm(10.0, 0.3), r: 125_000 };
        assert!(!track.touches(&par));
        let par = Geo::Capsule { a: Point::mm(0.0, 0.25), b: Point::mm(10.0, 0.25), r: 125_000 };
        assert!(track.touches(&par), "edges touching");
        assert!(pad.touches(&pad.clone()));
    }

    #[test]
    fn mst_skips_connected_islands() {
        let pts = [[0.0, 0.0], [1.0, 0.0], [5.0, 0.0]];
        assert_eq!(mst(&pts, &[7, 7, 9]), vec![(1, 2)]);
        let grid: Vec<[f64; 2]> = (0..100).map(|i| [(i % 10) as f64, (i / 10) as f64]).collect();
        let islands: Vec<u32> = (0..100).collect();
        assert_eq!(mst(&grid, &islands).len(), 99);
        let line: Vec<[f64; 2]> = (0..50).map(|i| [i as f64, 0.0]).collect();
        assert_eq!(mst(&line, &(0..50).collect::<Vec<_>>()).len(), 49);
    }
}
