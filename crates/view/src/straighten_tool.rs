//! Interactive click-and-box straightening tool for board tracks and schematic wires/buses,
//! with a cached live ghost preview of proposed paths and stubs/loops to be deleted.
//! Independent of the GUI toolkit.

use std::collections::{BTreeSet, HashMap, HashSet};

use editor_core::StraightenOutcome;
use editor_core::straighten::{StraightenOptions, plan_tracks_with, plan_wires_with};
use model::*;

use crate::interaction::{PointerInput, Target};
use crate::view::{ViewId, ViewKind};
use crate::view_set::ViewSet;
use editor_core::DocCore;

/// Maximum seed segments for live path planning preview while dragging a box (above this
/// we fall back to fast chain highlighting so 10k-footprint boards stay at 60 fps).
const MAX_PREVIEW_SEEDS: usize = 128;

/// Live preview of what clicking or releasing the drag box will do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StraightenPreview {
    /// Proposed new polylines (straightened/chamfered paths), with their world width (0
    /// on the schematic).
    pub paths: Vec<(Vec<Point>, Coord)>,
    /// Segments of dangling stubs or redundant bypass loops that will be deleted, with
    /// their world width (0 on the schematic).
    pub remove: Vec<(Point, Point, Coord)>,
    /// The group (a connected set of changes that is taken or left together) of each entry
    /// of `paths` and of `remove`.
    pub path_group: Vec<usize>,
    pub remove_group: Vec<usize>,
    /// Groups the user left out in the review after a drag box (drawn quiet, not applied).
    pub skipped: Vec<usize>,
}

impl StraightenPreview {
    pub fn has_changes(&self) -> bool {
        !self.paths.is_empty() || !self.remove.is_empty()
    }

    /// The group is left out of the review's result.
    pub fn is_skipped(&self, group: usize) -> bool {
        self.skipped.contains(&group)
    }

    fn clear(&mut self) {
        self.paths.clear();
        self.remove.clear();
        self.path_group.clear();
        self.remove_group.clear();
        self.skipped.clear();
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
enum State {
    #[default]
    Idle,
    Pressed {
        start: Point,
        start_screen: Option<[f64; 2]>,
        hit: Option<ObjectId>,
    },
    Boxing {
        start: Point,
        current: Point,
        crossing: bool,
        found: Vec<ObjectId>,
    },
    /// After a drag box: the proposed changes stay on screen; a click on a run leaves it
    /// out or takes it in again, Enter applies the rest, Esc cancels.
    Review {
        found: Vec<ObjectId>,
        revision: u64,
    },
    /// After a drag box over too many runs to preview: waits for the app to ask whether to
    /// straighten them all anyway ([`StraightenTool::take_large`], then `confirm` or
    /// `cancel`). `asked` is set once the question is out.
    Large {
        found: Vec<ObjectId>,
        revision: u64,
        asked: bool,
    },
}

type CacheKey = (u64, ViewId, StraightenOptions, Vec<ObjectId>);

/// Interactive click-and-box straightening tool.
///
/// - Hovering a wire, bus or unlocked straight track computes a cached live preview of
///   the straightened path and any stubs/loops that would be deleted (already-clean runs
///   stay quiet so only actionable connections light up).
/// - A single click straightens the hovered chain with `options`.
/// - Dragging a box previews every chain inside (with Alt: touching) and keeps the
///   proposal on screen for review: a click on a run leaves it out (or takes it in
///   again), Enter straightens the rest in one undo step, Esc cancels. Over too many runs
///   to preview, the app asks before straightening them all ([`Self::take_large`]).
#[derive(Clone, Debug, Default)]
pub struct StraightenTool {
    state: State,
    /// Chains currently highlighted (only chains that would actually change when within
    /// the live preview budget).
    highlighted: Vec<ObjectId>,
    /// Live ghost preview of proposed paths and deletions.
    preview: StraightenPreview,
    /// Cache key for `preview` and `highlighted`.
    cache_key: Option<CacheKey>,
    /// Objects of each preview group (parallel to the group numbers of `preview`).
    groups: Vec<Vec<ObjectId>>,
    /// Groups left out in the review.
    skipped: BTreeSet<usize>,
}

impl StraightenTool {
    /// A press or drag box is in progress.
    pub fn is_engaged(&self) -> bool {
        !matches!(self.state, State::Idle)
    }

    /// A drag box is waiting for Enter or Esc: how many groups of changes are taken and
    /// how many there are.
    /// A drag box covered too many runs to preview: how many, once (the app asks whether to
    /// go ahead, then calls [`Self::confirm`] or [`Self::cancel`]).
    pub fn take_large(&mut self) -> Option<usize> {
        match &mut self.state {
            State::Large { found, asked: asked @ false, .. } => {
                *asked = true;
                Some(found.len())
            }
            _ => None,
        }
    }

    pub fn review(&self) -> Option<(usize, usize)> {
        matches!(self.state, State::Review { .. }).then(|| (self.groups.len() - self.skipped.len(), self.groups.len()))
    }

    /// Hovering an actionable wire, bus or track (or boxing over some).
    pub fn is_hovering(&self) -> bool {
        !self.highlighted.is_empty()
    }

    /// Current live preview of proposed new paths and segments to delete.
    pub fn preview(&self) -> &StraightenPreview {
        &self.preview
    }

    /// Active drag box: rectangle and whether it is a crossing (Alt held) box.
    pub fn box_rect(&self) -> Option<(Rect, bool)> {
        match self.state {
            State::Boxing { start, current, crossing, .. } => Some((Rect::from_points(start, current), crossing)),
            _ => None,
        }
    }

    /// Cancel an in-progress press or drag box. Returns true if something was cancelled.
    pub fn cancel(&mut self) -> bool {
        if matches!(self.state, State::Idle) {
            return false;
        }
        self.reset();
        true
    }

    /// Forget any gesture and preview state (when leaving the tool).
    pub fn reset(&mut self) {
        self.state = State::Idle;
        self.highlighted.clear();
        self.preview.clear();
        self.cache_key = None;
        self.groups.clear();
        self.skipped.clear();
    }

    /// Enter in the review: straightens everything not left out, in one undo step.
    pub fn confirm(
        &mut self,
        core: &mut DocCore,
        views: &mut ViewSet,
        view: ViewId,
        options: StraightenOptions,
    ) -> Result<Option<StraightenOutcome>, String> {
        let (found, revision) = match std::mem::take(&mut self.state) {
            State::Review { found, revision } | State::Large { found, revision, .. } => (found, revision),
            _ => return Ok(None),
        };
        let skip: HashSet<ObjectId> =
            self.skipped.iter().filter_map(|&g| self.groups.get(g)).flatten().copied().collect();
        let all_skipped = !self.groups.is_empty() && self.skipped.len() >= self.groups.len();
        self.reset();
        if revision != core.revision || all_skipped {
            views.target(core, view).highlight(&[], None);
            return Ok(None);
        }
        let outcome = core.straighten_except(&found, options, &skip)?;
        views.target(core, view).highlight(&[], None);
        Ok(Some(outcome))
    }

    /// Handle one frame of pointer input. Returns `Ok(Some(outcome))` when a click or
    /// drag box attempted to straighten one or more targets, `Ok(None)` otherwise.
    pub fn pointer(
        &mut self,
        core: &mut DocCore,
        views: &mut ViewSet,
        view: ViewId,
        input: &PointerInput,
        options: StraightenOptions,
    ) -> Result<Option<StraightenOutcome>, String> {
        let mut applied: Option<Vec<ObjectId>> = None;
        let mut reviewing: Option<Vec<ObjectId>> = None;
        let state = std::mem::replace(&mut self.state, State::Idle);
        let mut preview_targets: Vec<ObjectId> = Vec::new();
        self.state = match (state, input.world) {
            (State::Idle, Some(p)) => {
                let hit = hit_target(core, views, view, p, input.tolerance);
                if let Some(id) = hit {
                    preview_targets.push(id);
                }
                if input.pressed { State::Pressed { start: p, start_screen: input.screen, hit } } else { State::Idle }
            }
            (State::Idle, None) => State::Idle,
            (State::Pressed { start, start_screen, hit }, p) => {
                let p = p.unwrap_or(start);
                let moved = match (start_screen, input.screen) {
                    (Some(a), Some(b)) if input.nm_per_point > 0.0 => {
                        let (dx, dy) = ((b[0] - a[0]) * input.nm_per_point, (b[1] - a[1]) * input.nm_per_point);
                        Point::new(dx.round() as Coord, -dy.round() as Coord)
                    }
                    _ => p - start,
                };
                if input.released || !input.down {
                    if let Some(id) = hit {
                        applied = Some(vec![id]);
                    }
                    State::Idle
                } else if moved.length() > input.drag_threshold as f64 {
                    let found = box_targets(core, views, view, Rect::from_points(start, p), input.alt);
                    preview_targets = found.clone();
                    State::Boxing { start, current: p, crossing: input.alt, found }
                } else {
                    if let Some(id) = hit {
                        preview_targets.push(id);
                    }
                    State::Pressed { start, start_screen, hit }
                }
            }
            (State::Review { found, revision }, p) => {
                if revision != core.revision {
                    self.skipped.clear();
                    State::Idle
                } else if input.pressed {
                    match p.and_then(|p| self.group_at(core, views, view, p, input.tolerance)) {
                        Some(g) => {
                            if !self.skipped.remove(&g) {
                                self.skipped.insert(g);
                            }
                            preview_targets = found.clone();
                            State::Review { found, revision }
                        }
                        None => {
                            // A press on nothing starts over: a new click or box.
                            self.skipped.clear();
                            match p {
                                Some(p) => {
                                    let hit = hit_target(core, views, view, p, input.tolerance);
                                    preview_targets.extend(hit);
                                    State::Pressed { start: p, start_screen: input.screen, hit }
                                }
                                None => State::Idle,
                            }
                        }
                    }
                } else {
                    preview_targets = found.clone();
                    State::Review { found, revision }
                }
            }
            // The question is the app's (modal): the pointer waits for its answer.
            (State::Large { found, revision, asked }, _) => {
                preview_targets = found.clone();
                State::Large { found, revision, asked }
            }
            (State::Boxing { start, current: old, crossing: was, mut found }, p) => {
                let current = p.unwrap_or(old);
                let crossing = input.alt;
                if current != old || crossing != was {
                    found = box_targets(core, views, view, Rect::from_points(start, current), crossing);
                }
                if input.released || !input.down {
                    if !found.is_empty() {
                        reviewing = Some(found);
                    }
                    State::Idle
                } else {
                    preview_targets = found.clone();
                    State::Boxing { start, current, crossing, found }
                }
            }
        };

        if let Some(found) = reviewing {
            // The box is let go: review the proposal when there is one to look at.
            self.skipped.clear();
            self.update_preview(core, view, options, found.clone());
            if found.len() > MAX_PREVIEW_SEEDS {
                preview_targets = found.clone();
                self.state = State::Large { found, revision: core.revision, asked: false };
            } else if !self.groups.is_empty() {
                self.state = State::Review { found: found.clone(), revision: core.revision };
                preview_targets = found;
            } else {
                // Nothing to change: says so in the status bar.
                applied = Some(found);
            }
        }

        let result = match applied {
            Some(ids) => {
                let outcome = core.straighten_with(&ids, options)?;
                // Refresh hover preview after modifying the document.
                let next_targets: Vec<ObjectId> =
                    input.world.and_then(|p| hit_target(core, views, view, p, input.tolerance)).into_iter().collect();
                self.update_preview(core, view, options, next_targets);
                Ok(Some(outcome))
            }
            None => {
                self.update_preview(core, view, options, preview_targets);
                Ok(None)
            }
        };
        self.preview.skipped = self.skipped.iter().copied().collect();
        views.target(core, view).highlight(&self.highlighted, None);
        result
    }

    fn update_preview(
        &mut self,
        core: &mut DocCore,
        view: ViewId,
        options: StraightenOptions,
        mut targets: Vec<ObjectId>,
    ) {
        if targets.is_empty() {
            self.highlighted.clear();
            self.preview.clear();
            self.groups.clear();
            self.cache_key = None;
            return;
        }
        targets.sort();
        targets.dedup();
        let key = (core.revision, view, options, targets);
        if self.cache_key.as_ref() == Some(&key) {
            return;
        }
        let targets = &key.3;
        self.preview.clear();
        self.highlighted.clear();
        self.groups.clear();

        if targets.len() > MAX_PREVIEW_SEEDS {
            self.highlighted = expand_chains(core.project(), targets);
            self.cache_key = Some(key);
            return;
        }

        // The changes' objects, paths first and then removals, for grouping.
        let mut items: Vec<Vec<ObjectId>> = Vec::new();
        match view.kind() {
            ViewKind::Board => {
                let track_ids: Vec<Id> = targets
                    .iter()
                    .filter_map(|id| match id {
                        ObjectId::Track(t) => Some(*t),
                        _ => None,
                    })
                    .collect();
                core.current_copper();
                let project = core.project();
                let plan = plan_tracks_with(project, core.copper(), &track_ids, options);
                for &oid in &plan.remove {
                    self.highlighted.push(oid);
                    if let ObjectId::Track(tid) = oid
                        && let Some(t) = project.board.tracks.get(tid)
                    {
                        self.preview.remove.push((t.a, t.b, t.width));
                    }
                }
                for tp in plan.paths {
                    let width = tp.tracks.first().and_then(|&id| project.board.tracks.get(id)).map_or(0, |t| t.width);
                    for &tid in &tp.tracks {
                        self.highlighted.push(ObjectId::Track(tid));
                    }
                    self.preview.paths.push((tp.path, width));
                    items.push(tp.tracks.iter().map(|&t| ObjectId::Track(t)).collect());
                }
                for &oid in &plan.remove {
                    items.push(vec![oid]);
                }
                self.group(project, items);
            }
            ViewKind::Schematic => {
                let project = core.project();
                let plan = plan_wires_with(project, targets, options);
                for &oid in &plan.remove {
                    self.highlighted.push(oid);
                    match oid {
                        ObjectId::Wire(wid) => {
                            if let Some(w) = project.schematic.wires.get(wid) {
                                self.preview.remove.push((w.a, w.b, 0));
                            }
                        }
                        ObjectId::BusWire(wid) => {
                            if let Some(w) = project.schematic.bus_wires.get(wid) {
                                self.preview.remove.push((w.a, w.b, 0));
                            }
                        }
                        _ => {}
                    }
                }
                for wp in plan.paths {
                    for &wid in &wp.wires {
                        self.highlighted.push(wid);
                    }
                    self.preview.paths.push((wp.path, 0));
                    items.push(wp.wires.clone());
                }
                for &oid in &plan.remove {
                    items.push(vec![oid]);
                }
                self.group(project, items);
            }
        }
        self.cache_key = Some(key);
    }
}

impl StraightenTool {
    /// Groups the changes (see `update_preview`): those that touch at an end go together,
    /// as a stub's removal and the path it joins depend on each other.
    fn group(&mut self, project: &Project, items: Vec<Vec<ObjectId>>) {
        type End = (Option<LayerId>, Point);
        let ends = |id: ObjectId| -> Vec<End> {
            match id {
                ObjectId::Track(t) => {
                    project.board.tracks.get(t).map(|t| vec![(Some(t.layer), t.a), (Some(t.layer), t.b)])
                }
                ObjectId::Wire(w) => project.schematic.wires.get(w).map(|w| vec![(None, w.a), (None, w.b)]),
                ObjectId::BusWire(w) => project.schematic.bus_wires.get(w).map(|w| vec![(None, w.a), (None, w.b)]),
                _ => None,
            }
            .unwrap_or_default()
        };
        // Union-find over the items, joined by a shared end.
        let mut parent: Vec<usize> = (0..items.len()).collect();
        fn find(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        let mut at: HashMap<(End, u8), usize> = HashMap::new();
        for (i, ids) in items.iter().enumerate() {
            for &id in ids {
                for end in ends(id) {
                    // Wires and bus wires never join each other.
                    let key = (end, matches!(id, ObjectId::BusWire(_)) as u8);
                    match at.get(&key) {
                        Some(&j) => {
                            let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                            parent[a] = b;
                        }
                        None => {
                            at.insert(key, i);
                        }
                    }
                }
            }
        }
        let mut number: HashMap<usize, usize> = HashMap::new();
        let mut item_group = Vec::with_capacity(items.len());
        for (i, ids) in items.iter().enumerate() {
            let root = find(&mut parent, i);
            let next = number.len();
            let g = *number.entry(root).or_insert(next);
            if g == self.groups.len() {
                self.groups.push(Vec::new());
            }
            self.groups[g].extend(ids.iter().copied());
            item_group.push(g);
        }
        let paths = self.preview.paths.len();
        self.preview.path_group = item_group[..paths].to_vec();
        self.preview.remove_group = item_group[paths..].to_vec();
    }

    /// The group under the pointer: one of its objects, or its proposed path.
    fn group_at(&self, core: &DocCore, views: &mut ViewSet, view: ViewId, p: Point, tol: Coord) -> Option<usize> {
        if let Some(id) = hit_target(core, views, view, p, tol)
            && let Some(g) = self.groups.iter().position(|ids| ids.contains(&id))
        {
            return Some(g);
        }
        let near = |a: Point, b: Point| segment_distance(p, a, b) <= tol as f64;
        for (i, (path, _)) in self.preview.paths.iter().enumerate() {
            if path.windows(2).any(|w| near(w[0], w[1])) {
                return self.preview.path_group.get(i).copied();
            }
        }
        for (i, &(a, b, _)) in self.preview.remove.iter().enumerate() {
            if near(a, b) {
                return self.preview.remove_group.get(i).copied();
            }
        }
        None
    }
}

/// Distance from `p` to the segment `a`–`b` (nm).
fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (px, py) = (p.x as f64, p.y as f64);
    let (ax, ay) = (a.x as f64, a.y as f64);
    let (dx, dy) = (b.x as f64 - ax, b.y as f64 - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0) };
    ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
}

fn is_target(project: &Project, view: ViewId, id: ObjectId) -> bool {
    match (view.kind(), id) {
        (ViewKind::Board, ObjectId::Track(t)) => {
            project.board.tracks.get(t).is_some_and(|t| !t.locked && t.mid.is_none())
        }
        (ViewKind::Schematic, ObjectId::Wire(_) | ObjectId::BusWire(_)) => true,
        _ => false,
    }
}

fn hit_target(core: &DocCore, views: &mut ViewSet, view: ViewId, p: Point, tol: Coord) -> Option<ObjectId> {
    let project = core.project();
    views.view(core, view).hits(project, p, tol).into_iter().find(|&id| is_target(project, view, id))
}

fn box_targets(core: &DocCore, views: &mut ViewSet, view: ViewId, r: Rect, crossing: bool) -> Vec<ObjectId> {
    let project = core.project();
    views
        .view(core, view)
        .select_rect(project, r, crossing)
        .into_iter()
        .filter(|&id| is_target(project, view, id))
        .collect()
}

fn expand_chains(project: &Project, ids: &[ObjectId]) -> Vec<ObjectId> {
    let mut seen: HashSet<ObjectId> = HashSet::new();
    let mut out = Vec::new();
    for &id in ids {
        if seen.contains(&id) {
            continue;
        }
        let chain: Vec<ObjectId> = match id {
            ObjectId::Wire(_) | ObjectId::BusWire(_) => editor_core::query::wire_chain(project, id),
            ObjectId::Track(t) => {
                editor_core::query::track_chain(project, t).into_iter().map(ObjectId::Track).collect()
            }
            _ => continue,
        };
        for c in chain {
            if seen.insert(c) {
                out.push(c);
            }
        }
    }
    out
}
