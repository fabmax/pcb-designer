//! The Route and Via tools: tracks with their rule checks, the router's pushes and the
//! vias L adds while routing.

use editor_core::Command;
use editor_core::DocCore;
use editor_core::copper::{BoardConnectivity, CopperItem, layer_bit};
use editor_core::route_check::{Clash, Probe};
use editor_core::router::{self, RouteMode, Routed};
use model::*;

use super::{Ctx, PcbGhost, PcbSettings, ViaAt, chord_points, snap_to_copper};
use crate::bend::Posture;
use crate::step_back::take_back;

/// A via on the leg being drawn.
#[derive(Clone, Debug)]
struct ArmedVia {
    to: LayerId,
    span: Option<[LayerId; 2]>,
    diameter: Coord,
    layers: editor_core::copper::LayerMask,
}

/// The inputs of a clash check of a track leg: route revision, net, layer, width, the
/// leg's segments, how the leg is laid, the layer its via goes to and the corner or start that
/// is at.
type RouteKey = (u64, Option<String>, LayerId, Coord, Vec<Segment>, RouteMode, Option<LayerId>, Option<Point>);

/// A piece of a leg: from, to, a point on the arc.
type Segment = (Point, Point, Option<Point>);

/// A leg as it's laid.
#[derive(Clone, Debug)]
struct Laid {
    /// On the active layer; the via comes at its end. Empty with the via at the leg's start.
    first: Vec<Segment>,
    /// With a via at the leg's corner or start: the part after it, on the via's other layer.
    second: Vec<Segment>,
}

/// What a click adds to the track being routed.
#[derive(Clone, Debug)]
struct Leg {
    start: Point,
    /// The net and the active layer before the click.
    net: Option<String>,
    layer: LayerId,
    /// The layer the track goes on on.
    to: LayerId,
    width: Coord,
    mode: RouteMode,
    laid: Laid,
    /// Where the leg asked for turns (a rounded corner: where its arc starts).
    corner: Option<Point>,
    /// The via between [`Laid::first`] and [`Laid::second`].
    via: Option<ArmedVia>,
}

impl Leg {
    fn end(&self) -> Point {
        self.laid.second.last().or(self.laid.first.last()).map_or(self.start, |s| s.1)
    }

    fn commands(&self) -> Vec<Command> {
        let track = |layer, from, segs: &[Segment]| Command::AddTrack {
            layer,
            points: std::iter::once(from).chain(segs.iter().map(|s| s.1)).collect(),
            width: Some(self.width),
            mids: segs.iter().map(|s| s.2).collect(),
        };
        let Laid { first, second } = &self.laid;
        let via_at = first.last().map_or(self.start, |s| s.1);
        let mut commands = Vec::new();
        if !first.is_empty() {
            commands.push(track(self.layer, self.start, first));
        }
        if let Some(v) = &self.via {
            commands.push(Command::AddVia { pos: via_at, diameter: None, drill: None, span: v.span });
        }
        if !second.is_empty() {
            commands.push(track(self.to, via_at, second));
        }
        commands
    }

    /// Up to its corner, with a via that's not after it. `None`: it goes as a whole, as it
    /// has no corner (any more) or the router led it round that. (Not piece by piece: the
    /// router's way round something has many small ones.)
    fn shorter(&self) -> Option<Leg> {
        let mut leg = self.clone();
        let corner = leg.corner.take()?;
        let Laid { first, second } = &mut leg.laid;
        let at = |part: &[Segment]| part.iter().position(|s| s.1 == corner).map(|i| i + 1);
        if second.is_empty() {
            let n = at(first).filter(|&n| n < first.len() || leg.via.is_some())?;
            first.truncate(n);
            leg.via = None;
            leg.to = leg.layer;
        } else if let Some(n) = at(second) {
            second.truncate(n);
        } else if first.last()?.1 == corner {
            second.clear();
        } else {
            return None;
        }
        Some(leg)
    }

    /// Lay a shortened leg again on the board without it. In Shove mode the router pushes
    /// anew (for less). Returns its undo step; `None` when it doesn't fit.
    fn lay_again(&mut self, doc: &mut DocCore) -> Option<u64> {
        if self.mode == RouteMode::Shove {
            let from_via = self.laid.first.is_empty();
            let part = if from_via { &mut self.laid.second } else { &mut self.laid.first };
            let points = chord_points(self.start, part);
            doc.route_copper();
            let (project, copper) = doc.route_base();
            let via = self.via.as_ref().map(|v| (v.diameter, v.layers));
            let (net, mode, width) = (self.net.as_deref(), self.mode, self.width);
            let routed = if from_via {
                router::route_from_via(project, copper, mode, [self.layer, self.to], width, net, &points, via)
            } else {
                router::route(project, copper, mode, self.layer, width, net, &points, via)
            };
            if !routed.reached {
                return None;
            }
            if routed.points != points {
                *part = sections(&routed);
            }
            let pushes = routed.shoved.commands(project);
            if !pushes.is_empty() {
                doc.set_route_preview(pushes).ok()?;
            }
        }
        doc.commit_route(self.commands()).ok()?
    }
}

/// The router's path, section by section.
fn sections(r: &Routed) -> Vec<Segment> {
    r.points.windows(2).map(|w| (w[0], w[1], None)).collect()
}

/// A click of the track being routed: what it added, and its undo step (`None`: it only
/// changed the layer).
#[derive(Clone, Debug)]
struct Step {
    leg: Leg,
    undo: Option<u64>,
}

/// The Route tool.
#[derive(Clone, Debug, Default)]
pub(super) struct Route {
    /// Start of the track segment being routed.
    pub start: Option<Point>,
    /// Net being routed.
    pub net: Option<String>,
    /// The track's clicks so far, for Backspace.
    steps: Vec<Step>,
    /// The rule the leg (or the via at its end) breaks.
    pub clash: Option<Clash>,
    /// What `clash` was checked for (only checked again on changes).
    checked: Option<RouteKey>,
    /// The leg as the router lays it (not in Highlight mode); up to the via if that's at
    /// the corner.
    routed: Option<Routed>,
    /// The part after a via at the corner.
    routed_on: Option<Routed>,
    /// The layer the via on the leg being drawn goes to (L): where it is follows the leg
    /// and [`PcbSettings::via_at`], and the click places it.
    via_to: Option<LayerId>,
}

/// The track width: the tool's, else the class's of `net` (the design rules' without).
pub(super) fn track_width(s: &PcbSettings, doc: &DocCore, net: Option<&str>) -> Coord {
    s.width.unwrap_or_else(|| doc.project().board.rules.for_net(net).track_width)
}

fn via_diameter(doc: &DocCore, net: Option<&str>) -> Coord {
    doc.project().board.rules.for_net(net).via_diameter
}

impl Route {
    pub fn width(&self, s: &PcbSettings, doc: &DocCore) -> Coord {
        track_width(s, doc, self.net.as_deref())
    }

    /// Segments of the track leg from `start` to `p`: (start, end, point on an arc).
    fn leg(s: &PcbSettings, posture: &Posture, start: Point, p: Point) -> Vec<(Point, Point, Option<Point>)> {
        crate::bend::segments(start, p, s.corners, posture.second(s.bend))
    }

    /// The layer the via on the leg being drawn goes to (L armed it).
    pub fn via_to(&self) -> Option<LayerId> {
        self.via_to.filter(|_| self.start.is_some())
    }

    /// The corner of the leg to `p` if the armed via goes there, and the layer it goes on
    /// on.
    fn turn(&self, s: &PcbSettings, posture: &Posture, p: Point) -> Option<(Point, LayerId)> {
        let to = self.via_to().filter(|_| s.via_at == ViaAt::Corner)?;
        // Without the arc of rounded corners: the via takes its place.
        match crate::bend::path(self.start?, p, s.corners, posture.second(s.bend))[..] {
            [_, corner, _] => Some((corner, to)),
            _ => None,
        }
    }

    /// The layer all of the leg to `p` is on if the armed via goes to its start (also
    /// with the pointer still there).
    fn start_layer(&self, s: &PcbSettings, p: Point) -> Option<LayerId> {
        self.via_to().filter(|_| s.via_at == ViaAt::Start || self.start == Some(p))
    }

    /// The via on the leg to `p`, if L armed one. None at the leg's start where a via or
    /// through-hole pad joins both layers already.
    fn armed_via(&self, s: &PcbSettings, doc: &DocCore, p: Point) -> Option<ArmedVia> {
        let to = self.via_to()?;
        if self.start_layer(s, p).is_some() && joined(doc.route_base().1, self.start?, s.layer, to) {
            return None;
        }
        let span = s.via_pair.then_some([s.layer, to]).filter(|s| !is_through(s));
        Some(ArmedVia {
            to,
            span,
            diameter: via_diameter(doc, self.net.as_deref()),
            layers: span_mask(doc.project(), span),
        })
    }

    /// Where the router stopped short of the pointer (Walk around mode).
    pub fn stopped_short(&self, s: &PcbSettings) -> Option<&Routed> {
        let short = |r: &&Routed| s.route_mode != RouteMode::Highlight && !r.reached;
        self.routed.as_ref().filter(short).or(self.routed_on.as_ref().filter(short))
    }

    /// What the leg to `p` adds: the router's path (straight segments; the leg's own
    /// when the router left it as it was), else the leg.
    fn laid(&self, s: &PcbSettings, posture: &Posture, start: Point, p: Point) -> Laid {
        if let Some((corner, _)) = self.turn(s, posture, p) {
            return match &self.routed {
                Some(r) if s.route_mode != RouteMode::Highlight => {
                    Laid { first: sections(r), second: self.routed_on.as_ref().map(sections).unwrap_or_default() }
                }
                _ => Laid { first: vec![(start, corner, None)], second: vec![(corner, p, None)] },
            };
        }
        let from_start = self.start_layer(s, p).is_some();
        if from_start && p == start {
            return Laid { first: Vec::new(), second: Vec::new() }; // just the via
        }
        let leg = Self::leg(s, posture, start, p);
        let leg = match &self.routed {
            Some(r) if s.route_mode != RouteMode::Highlight && r.points != chord_points(start, &leg) => sections(r),
            _ => leg,
        };
        if from_start { Laid { first: Vec::new(), second: leg } } else { Laid { first: leg, second: Vec::new() } }
    }

    /// The cursor at `raw` (grid: `snapped`): on copper within `tol` when snapping to
    /// objects. Returns it and whether it is on copper.
    pub fn hover(
        &mut self,
        ctx: &mut Ctx,
        doc: &mut DocCore,
        (raw, snapped): (Point, Point),
        tol: Coord,
        objects: bool,
    ) -> (Point, bool) {
        // After a via at the corner or the start the leg ends on the other layer.
        let on_from_start = self.via_to().filter(|_| ctx.s.via_at == ViaAt::Start);
        let near_start = self.start.filter(|&s| on_from_start.is_some() && (raw - s).length() <= tol as f64);
        let (q, on) = if let Some(start) = near_start.filter(|_| objects) {
            // What the leg starts on may not be on that layer: still snap to it.
            (start, false)
        } else if objects {
            let turn = self.turn(ctx.s, ctx.posture, snapped).map(|(_, to)| to);
            let layer = on_from_start.or(turn).unwrap_or(ctx.s.layer);
            let (q, item) = snap_to_copper(doc, raw, snapped, layer, tol);
            (q, item.is_some())
        } else {
            (snapped, false)
        };
        self.update_clash(ctx, doc, Some(q));
        (q, on)
    }

    /// Check what a click at `cursor` would add.
    pub fn update_clash(&mut self, ctx: &mut Ctx, doc: &mut DocCore, cursor: Option<Point>) {
        let Some(p) = cursor else {
            self.clash = None;
            return;
        };
        let layer = ctx.s.layer;
        let segments = match self.start {
            Some(start) => Self::leg(ctx.s, ctx.posture, start, p),
            None => vec![(p, p, None)],
        };
        let mode = ctx.s.route_mode;
        let width = self.width(ctx.s, doc);
        let turn = self.turn(ctx.s, ctx.posture, p);
        let via_to = self.via_to();
        let from_start = self.start_layer(ctx.s, p);
        let via_pos = turn.map(|t| t.0).or(self.start.filter(|_| from_start.is_some()));
        let key = (doc.route_revision(), self.net.clone(), layer, width, segments, mode, via_to, via_pos);
        if self.checked.as_ref() == Some(&key) {
            return;
        }
        self.checked = Some(key);
        self.clash = None;
        self.routed = None;
        self.routed_on = None;
        // The router works on the board without the last step's pushes.
        doc.clear_route_preview();
        let Some(start) = self.start else { return };
        if mode != RouteMode::Highlight {
            let points = chord_points(start, &Self::leg(ctx.s, ctx.posture, start, p));
            doc.route_copper();
            let via = self.armed_via(ctx.s, doc, p);
            let (project, copper) = doc.route_base();
            let pushing = via.as_ref().map(|v| (v.diameter, v.layers));
            let net = self.net.as_deref();
            let (routed, on) = match (turn, pushing) {
                (_, pushing) if let Some(to) = from_start => {
                    (router::route_from_via(project, copper, mode, [layer, to], width, net, &points, pushing), None)
                }
                (Some((corner, to)), Some(via)) => {
                    let (layers, points) = ([layer, to], [start, corner, p]);
                    router::route_through_via(project, copper, mode, layers, width, net, points, via)
                }
                _ => (router::route(project, copper, mode, layer, width, net, &points, pushing), None),
            };
            // The via where the leg ends or starts: its own rules (what can't be pushed).
            let at = if from_start.is_some() { Some(&start) } else { routed.points.last() };
            if let (Some(v), Some(&end)) = (&via, at) {
                let shove = mode == RouteMode::Shove;
                self.clash = router::check_via(project, copper, layer, net, end, v.diameter, v.layers, shove);
            }
            let commands = routed.shoved.commands(project);
            let shown = if commands.is_empty() { Ok(()) } else { doc.set_route_preview(commands) };
            self.routed = Some(match shown {
                Ok(()) => {
                    self.routed_on = on;
                    routed
                }
                // Not expected: the router's pushes are valid commands.
                Err(message) => Routed {
                    points: vec![start],
                    reached: false,
                    blocked: Some(Clash { at: start, message }),
                    shoved: Default::default(),
                },
            });
        } else {
            let laid = self.laid(ctx.s, ctx.posture, start, p);
            let via_at = laid.first.last().map_or(start, |s| s.1);
            let end = from_start.or(turn.map(|(_, to)| to)).unwrap_or(layer);
            let probe = |layer| move |(a, b, mid)| Probe::Track { layer, a, b, mid, width };
            let mut probes: Vec<Probe> = laid.first.into_iter().map(probe(layer)).collect();
            probes.extend(laid.second.into_iter().map(probe(end)));
            doc.route_copper();
            if let Some(v) = self.armed_via(ctx.s, doc, p) {
                probes.push(Probe::Via { pos: via_at, diameter: v.diameter, layers: v.layers });
            }
            if probes.is_empty() {
                return;
            }
            self.clash = doc.route_clash(&probes, self.net.as_deref(), &[(layer, start), (end, p)]);
        }
    }

    /// A layer key while routing: a via on the leg being drawn (where:
    /// [`PcbSettings::via_at`]; through, or just the two layers: [`PcbSettings::via_pair`])
    /// to layer `to`; the leg's own layer: none. The click places it, the active layer
    /// stays until then. False when no track is being routed.
    pub fn go_to_layer(&mut self, ctx: &mut Ctx, doc: &mut DocCore, cursor: Option<Point>, to: LayerId) -> bool {
        if self.start.is_none() {
            return false;
        }
        self.via_to = Some(to).filter(|&to| to != ctx.s.layer);
        self.checked = None;
        self.update_clash(ctx, doc, cursor);
        true
    }

    /// Backspace while routing takes back the last thing: the armed via, else the last
    /// leg up to its corner, then the rest of it (with its via and pushes), else the track's start. False when no
    /// track is being routed; refused when something else was edited since the click.
    pub fn step_back(&mut self, ctx: &mut Ctx, doc: &mut DocCore, cursor: Option<Point>) -> Result<bool, String> {
        if self.start.is_none() {
            return Ok(false);
        }
        if self.via_to.take().is_none() {
            let undo = self.steps.last().and_then(|s| s.undo);
            let undone = take_back(doc, undo)?;
            match self.steps.pop() {
                Some(Step { leg, .. }) => {
                    self.start = Some(leg.start);
                    self.net = leg.net.clone();
                    ctx.s.layer = leg.layer;
                    // The leg again, up to its last corner.
                    if undone
                        && let Some(mut leg) = leg.shorter()
                        && let Some(undo) = leg.lay_again(doc)
                    {
                        self.go_on_from(ctx, doc, leg, Some(undo));
                    }
                }
                None => {
                    self.start = None;
                    self.net = None;
                }
            }
            ctx.posture.start();
        }
        self.checked = None;
        self.update_clash(ctx, doc, cursor);
        Ok(true)
    }

    /// A click at `p`: starts a track, adds a leg (and the via L armed on it; just the via
    /// at the same point), ends on copper or at the same point again. Returns true when the track ended.
    pub fn click(&mut self, ctx: &mut Ctx, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        let layer = ctx.s.layer;
        let Some(start) = self.start else {
            self.start = Some(p);
            self.steps.clear();
            self.via_to = None;
            ctx.posture.start();
            let copper = doc.route_copper();
            self.net = copper.item_at(p, layer).and_then(|c| copper.net_of(c.item)).map(str::to_string);
            return Ok(false);
        };
        let from_start = self.start_layer(ctx.s, p);
        if start == p && from_start.is_none() {
            self.start = None;
            return Ok(true);
        }
        ctx.refuse(&self.clash, p)?;
        let Laid { first, second } = self.laid(ctx.s, ctx.posture, start, p);
        if first.is_empty() && second.is_empty() && start != p {
            let why = self.routed.as_ref().and_then(|r| r.blocked.as_ref());
            return Err(why.map_or("No room for a track here".into(), |c| format!("No room: {}", c.message)));
        }
        doc.route_copper();
        let armed = self.armed_via(ctx.s, doc, p);
        let via_at = first.last().map_or(start, |s| s.1);
        // Where it ends, and on which layer.
        let on = from_start.or(armed.as_ref().filter(|_| !second.is_empty()).map(|v| v.to));
        let layer_to = on.unwrap_or(layer);
        let (p_asked, p) = (p, second.last().map_or(via_at, |s| s.1));
        let ends = p != start && doc.route_copper().item_at(p, layer_to).is_some();
        // With the via at its end (not on copper: the track ends there), its corner or its
        // start, and what all of it pushed (the preview), as one undo step.
        let via = armed.filter(|_| !ends || on.is_some());
        let to = on.or(via.as_ref().map(|v| v.to)).unwrap_or(layer);
        let (net, width, mode) = (self.net.clone(), self.width(ctx.s, doc), ctx.s.route_mode);
        let asked = Self::leg(ctx.s, ctx.posture, start, p_asked);
        let corner = match self.turn(ctx.s, ctx.posture, p_asked) {
            Some((corner, _)) => Some(corner),
            None => asked.first().filter(|s| asked.len() > 1 && s.2.is_none()).map(|s| s.1),
        };
        let leg = Leg { start, net, layer, to, width, mode, laid: Laid { first, second }, corner, via };
        let undo = doc.commit_route(leg.commands()).map_err(|e| e.to_string())?;
        self.via_to = None;
        ctx.posture.start();
        self.clash = None;
        self.checked = None;
        self.routed = None;
        self.routed_on = None;
        if ends {
            ctx.s.layer = to;
            self.start = None;
            self.net = None;
            self.steps.clear();
        } else {
            self.go_on_from(ctx, doc, leg, undo);
        }
        Ok(ends)
    }

    /// The track goes on from the end of `leg`, which was added as undo step `undo`.
    fn go_on_from(&mut self, ctx: &mut Ctx, doc: &mut DocCore, leg: Leg, undo: Option<u64>) {
        let end = leg.end();
        ctx.s.layer = leg.to;
        self.start = Some(end);
        if self.net.is_none() {
            // Started in free space: the net is known once connected.
            let copper = doc.current_copper();
            self.net = copper.item_at(end, leg.to).and_then(|c| copper.net_of(c.item)).map(str::to_string);
        }
        self.steps.push(Step { leg, undo });
    }

    /// Escape: the armed via goes, else the track being routed ends. False when there
    /// was neither.
    pub fn escape(&mut self) -> bool {
        if self.via_to().is_some() {
            self.via_to = None;
            self.checked = None;
            return true; // the via goes, the track goes on
        }
        if self.start.take().is_some() {
            self.net = None;
            return true;
        }
        false
    }

    pub fn ghosts(
        &self,
        (s, posture): (&PcbSettings, &Posture),
        doc: &DocCore,
        p: Point,
        on_copper: bool,
        g: &mut Vec<PcbGhost>,
    ) {
        if let Some(start) = self.start {
            let width = self.width(s, doc);
            let bad = self.clash.is_some();
            let Laid { first, second } = self.laid(s, posture, start, p);
            let end = first.last().map_or(start, |s| s.1);
            let track = |layer| move |(a, b, mid)| PcbGhost::Track { layer, a, b, mid, width, bad };
            g.extend(first.into_iter().map(track(s.layer)));
            if let Some(to) = self.via_to() {
                g.extend(second.into_iter().map(track(to)));
            }
            if let Some(v) = self.armed_via(s, doc, p) {
                g.push(PcbGhost::Via { pos: end, diameter: v.diameter, bad });
            }
        }
        if on_copper {
            g.push(PcbGhost::Target(p));
        }
        g.extend(self.clash.as_ref().map(|c| PcbGhost::Clash(c.at)));
        // Where the router stopped: the leg ends here.
        if let Some(r) = self.stopped_short(s) {
            g.extend(r.points.last().map(|&q| PcbGhost::Clash(q)));
        }
    }
}

/// The Via tool.
#[derive(Clone, Debug, Default)]
pub(super) struct Via {
    /// The net under the cursor (its class sizes the via).
    net: Option<String>,
    /// The rule the via at the cursor breaks.
    pub clash: Option<Clash>,
    /// What `clash` was checked for: route revision, position, span.
    checked: Option<(u64, Point, [LayerId; 2])>,
}

impl Via {
    /// Check what a click at `p` would add.
    pub fn update_clash(&mut self, ctx: &Ctx, doc: &mut DocCore, p: Point) {
        let key = (doc.route_revision(), p, ctx.s.via_span);
        if self.checked == Some(key) {
            return;
        }
        self.checked = Some(key);
        doc.clear_route_preview();
        let layers = span_mask(doc.project(), tool_span(ctx.s, doc));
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
        let diameter = via_diameter(doc, net.as_deref());
        self.clash = doc.route_clash(&[Probe::Via { pos: p, diameter, layers }], net.as_deref(), &ends);
        self.net = net;
    }

    pub fn click(&mut self, ctx: &mut Ctx, doc: &mut DocCore, p: Point) -> Result<bool, String> {
        ctx.refuse(&self.clash, p)?;
        let span = tool_span(ctx.s, doc);
        doc.execute(Command::AddVia { pos: p, diameter: None, drill: None, span }).map_err(|e| e.to_string())?;
        self.update_clash(ctx, doc, p);
        Ok(false)
    }

    pub fn ghosts(&self, doc: &DocCore, p: Point, g: &mut Vec<PcbGhost>) {
        let diameter = via_diameter(doc, self.net.as_deref());
        g.push(PcbGhost::Via { pos: p, diameter, bad: self.clash.is_some() });
        g.extend(self.clash.as_ref().map(|c| PcbGhost::Clash(c.at)));
    }
}

/// Span of the via tool's vias (`None`: through).
fn tool_span(s: &PcbSettings, doc: &DocCore) -> Option<[LayerId; 2]> {
    let span = s.via_span;
    let on_board = |l: LayerId| doc.project().board.copper_layers().any(|c| c.id == l);
    (span[0] != span[1] && on_board(span[0]) && on_board(span[1]) && !is_through(&span)).then_some(span)
}

/// A via or pad at `p` joins layers `a` and `b` already.
fn joined(copper: &BoardConnectivity, p: Point, a: LayerId, b: LayerId) -> bool {
    let both = layer_bit(a) | layer_bit(b);
    copper.query(Rect::around(p, 0)).any(|c| {
        matches!(c.item, CopperItem::Via(_) | CopperItem::Pad { .. }) && c.anchors[0] == p && c.layers & both == both
    })
}

/// Spans top to bottom.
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
