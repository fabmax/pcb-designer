//! Toolkit-independent selection and manipulation: click/shift-click selection, box
//! selection, hover, dragging with grid snapping (one undo step per drag), rotate, mirror,
//! flip, delete.

use editor_core::loose_end::LooseEnd;
use editor_core::track_band::DragStop;
use model::*;

/// Pointer state for one frame, in world coordinates.
#[derive(Clone, Copy, Debug, Default)]
pub struct PointerInput {
    /// Cursor position; `None` when the pointer is outside the canvas.
    pub world: Option<Point>,
    /// Primary button went down / up this frame.
    pub pressed: bool,
    pub released: bool,
    /// Primary button is held.
    pub down: bool,
    /// Add to the selection.
    pub shift: bool,
    /// Toggle in the selection (Cmd on macOS, Ctrl elsewhere).
    pub command: bool,
    /// Alt (Option): a box selects what it touches, not only what it encloses.
    pub alt: bool,
    /// Hit test tolerance (a few pixels, in nm).
    pub tolerance: Coord,
    /// Distance the pointer must move before a press becomes a drag (nm).
    pub drag_threshold: Coord,
    /// Cursor position on screen (points, y down), if known. A press becomes a drag only
    /// when the hand moves the pointer, not when the view moves under a still pointer
    /// (a panel changing width shifts the canvas).
    pub screen: Option<[f64; 2]>,
    /// World length of one screen point (nm); 0 if unknown.
    pub nm_per_point: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    /// A quarter turn.
    Rotate,
    /// An eighth turn (board and footprints).
    Rotate45,
    Mirror,
    Flip,
    Delete,
    Escape,
    SelectAll,
}

/// An edit requested by the interaction, applied by the [`Target`].
#[derive(Clone, Debug, PartialEq)]
pub enum Edit<I> {
    Move {
        ids: Vec<I>,
        delta: Point,
    },
    Rotate {
        ids: Vec<I>,
        center: Point,
        angle: Angle,
    },
    Mirror {
        ids: Vec<I>,
        axis_x: Coord,
    },
    /// Board side flip (footprints); targets without sides may treat it like `Mirror`.
    Flip {
        ids: Vec<I>,
        axis_x: Coord,
    },
    Delete {
        ids: Vec<I>,
    },
    /// Carrying a paste: the edit moves only these objects; schematic wires attached to
    /// them don't follow (they belong to whatever the paste passes over).
    Carry(Box<Edit<I>>),
}

impl<I> Edit<I> {
    /// Wrapped in [`Edit::Carry`] if `carry`.
    fn carried(self, carry: bool) -> Self {
        if carry { Edit::Carry(Box::new(self)) } else { self }
    }
}

/// Something editable on a canvas: a schematic or board view of a project, a symbol, a
/// footprint. [`Interaction`] implements the generic behavior on top of it.
pub trait Target {
    type Id: Copy + Eq + Ord + std::hash::Hash + std::fmt::Debug;

    /// Every item at `p` (within `tol`), topmost first.
    fn hits(&self, p: Point, tol: Coord) -> Vec<Self::Id>;
    /// Topmost item at `p` (within `tol`).
    fn hit(&self, p: Point, tol: Coord) -> Option<Self::Id> {
        self.hits(p, tol).into_iter().next()
    }
    /// Items inside `r` (fully, or touching when `crossing`).
    fn in_rect(&self, r: Rect, crossing: bool) -> Vec<Self::Id>;
    fn all(&self) -> Vec<Self::Id>;
    fn bounds(&self, id: Self::Id) -> Option<Rect>;
    fn exists(&self, id: Self::Id) -> bool;
    /// Point that snaps to the grid when the item is dragged; `None` if it can't move.
    fn anchor(&self, id: Self::Id) -> Option<Point>;
    /// Apply an edit, as part of undo group `group` if given. `Ok(Some(note))`: applied,
    /// with a remark for the user (e.g. some items were skipped).
    fn edit(&mut self, edit: Edit<Self::Id>, group: Option<u64>) -> Result<Option<String>, String>;
    fn close_group(&mut self);
    fn undo(&mut self);
    /// Take back the open undo group `group` without a redo step (see
    /// [`DocCore::retract`](editor_core::DocCore::retract)).
    fn retract(&mut self, group: u64);
    /// Show `selection` as selected (ids may repeat) and `hover` as hovered.
    fn highlight(&mut self, selection: &[Self::Id], hover: Option<Self::Id>);
    /// Whether a drag from `p` on `id` (a hit within `tol`) may move it. A zone grips by
    /// its outline only: from inside it, a drag draws a selection box.
    fn grips(&self, _id: Self::Id, _p: Point, _tol: Coord) -> bool {
        true
    }
    /// What a drag on `id` moves while `id` isn't selected: another item stands in for one
    /// that is dragged on purpose only (a part for its reference text).
    fn drag_handle(&self, id: Self::Id) -> Self::Id {
        id
    }
    /// What a double click on `id` selects (a wire: its whole chain).
    fn chain(&self, id: Self::Id) -> Vec<Self::Id> {
        vec![id]
    }
    /// What a triple click on `id` selects (a wire: every wire connected to it).
    fn connected(&self, id: Self::Id) -> Vec<Self::Id> {
        self.chain(id)
    }
    /// The only direction dragging `ids` may move them in (a single straight segment
    /// moves perpendicular to itself): a vector along it, or `None` if free.
    fn drag_axis(&self, _ids: &[Self::Id]) -> Option<Point> {
        None
    }
    /// Offsets a drag of `ids` along its axis snaps to: a section next to them is gone there.
    fn drag_stops(&self, _ids: &[Self::Id]) -> Vec<DragStop> {
        Vec::new()
    }
    /// How far towards `offset` a drag of `ids` along its axis goes: less where they would
    /// come too close to something. Asked with the drag's last step (in undo group `group`)
    /// taken back. With `end`, the drag moves only that end.
    fn clear_offset(&mut self, _ids: &[Self::Id], _end: Option<&LooseEnd>, offset: Point, _group: u64) -> Point {
        offset
    }
    /// The loose end of `id` (a hit within `tol`) at `p`: a drag from there moves only it,
    /// along its line.
    fn loose_end(&self, _id: Self::Id, _p: Point, _tol: Coord) -> Option<LooseEnd> {
        None
    }
    /// Offsets a drag of the loose `end` of `id` snaps to.
    fn end_stops(&self, _id: Self::Id, _end: &LooseEnd) -> Vec<DragStop> {
        Vec::new()
    }
    /// Move the loose `end` of `id` by `by` (up to its other end: then it's gone), as part
    /// of undo group `group`.
    fn stretch(&mut self, _id: Self::Id, _end: &LooseEnd, _by: Point, _group: u64) -> Result<(), String> {
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
enum State<I> {
    Idle,
    /// Primary button down, not moved far enough to be a drag yet.
    Pressed {
        start: Point,
        /// The pointer's screen position at the press (if known).
        start_screen: Option<[f64; 2]>,
        hit: Option<I>,
        was_selected: bool,
        /// What a click here selects instead of `hit`, which it already selected: the next
        /// item under the pointer (see [`Interaction::under`]).
        next: Option<I>,
        /// A drag from here may move `hit` (see [`Target::grips`]); if not, the hit is
        /// selected on release (a click) and a drag boxes, unless `hit` is selected with
        /// other objects, which it then moves along with.
        grip: bool,
        /// What a drag from here moves instead of `hit`, which isn't selected (see
        /// [`Target::drag_handle`]); a click selects `hit` on release.
        handle: Option<I>,
        /// A drag from here moves only this loose end of `hit`.
        end: Option<LooseEnd>,
    },
    Dragging(Drag<I>),
    Boxing {
        start: Point,
        current: Point,
        /// Alt is held: the box selects what it touches, not only what it encloses.
        crossing: bool,
        /// Shift or Cmd is held: the box adds to the selection.
        add: bool,
        /// What the box selects as it stands, shown as selected while dragging.
        found: Vec<I>,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct Drag<I> {
    ids: Vec<I>,
    start: Point,
    /// Reference point of the grabbed item; it is snapped to the grid.
    anchor: Point,
    /// Total offset applied so far.
    moved: Point,
    /// The offset last asked for, and whether it kept clear of things: `moved` is less
    /// where there was no room (see [`Target::clear_offset`]).
    asked: (Point, bool),
    /// Rotation applied so far (about `anchor`, before the offset).
    angle: Angle,
    /// Direction a single segment is constrained to (see [`Target::drag_axis`]).
    axis: Option<Point>,
    /// Offsets along it to snap to (see [`Target::drag_stops`]).
    stops: Vec<DragStop>,
    /// Only this loose end of the (single) object moves, `axis` being across it.
    end: Option<LooseEnd>,
    group: u64,
    /// Something was executed in `group` (and can be undone on cancel).
    executed: bool,
    /// Pasted objects following the pointer without a button held; a click drops them.
    carry: bool,
}

pub use editor_core::new_group;

/// The modifier keys that change snapping while placing, drawing or dragging (held
/// keys, set by the app every frame).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapKeys {
    /// The secondary (fine) grid instead of the primary one (Shift).
    pub fine: bool,
    /// The grid only: no snapping to objects (pins, pads, wire ends, corners, angles),
    /// and the grid even when snapping is off (Alt).
    pub grid_only: bool,
    /// No snapping at all (Ctrl): wins over the others.
    pub free: bool,
}

impl SnapKeys {
    /// Snap to objects (then the grid), as when nothing is held.
    pub fn objects(self) -> bool {
        !self.grid_only && !self.free
    }
}

/// Selection state and pointer/keyboard handling for one canvas.
pub struct Interaction<I> {
    pub selection: Vec<I>,
    pub hover: Option<I>,
    /// The loose end of the hovered wire or track a drag from here would move.
    hover_end: Option<LooseEnd>,
    /// Snap grid in nm (0 disables snapping).
    pub grid: Coord,
    /// The secondary grid in nm, used while Shift is held ([`SnapKeys::fine`]).
    pub fine: Coord,
    /// Snap to the grid (off: positions are free; the grid stays for display).
    pub snap: bool,
    /// The snapping keys held (see [`SnapKeys`]).
    pub keys: SnapKeys,
    state: State<I>,
    /// Last error or remark from an edit (e.g. moving a locked footprint), for the status bar.
    pub message: Option<String>,
    /// Everything under the pointer, topmost first (when idle).
    pub under: Vec<I>,
    /// Where the last click selected something: clicking there again cycles through
    /// what lies under it.
    last_click: Option<Point>,
    /// The area (a zone) selected by a click inside it: maybe by accident, so it makes way
    /// for what is added to the selection. Selected by its outline, it stays.
    inside: Option<I>,
    /// What the last presses hit, oldest first (at most three): a double or triple click
    /// acts on what its first press hit, though that press may have cycled on.
    presses: Vec<Option<I>>,
}

impl Interaction<ObjectId> {
    /// The interaction of a schematic sheet's or the board's view, on that editor's
    /// usual grid (1.27 mm, fine 0.635 mm; the board 0.5 mm, fine 0.1 mm).
    pub fn for_view(kind: crate::view::ViewKind) -> Self {
        let (grid, fine) = match kind {
            crate::view::ViewKind::Schematic => (1_270_000, 635_000),
            crate::view::ViewKind::Board => (500_000, 100_000),
        };
        let mut it = Interaction::new(grid);
        it.fine = fine;
        it
    }
}

impl<I: Copy + Eq + Ord + std::hash::Hash + std::fmt::Debug> Interaction<I> {
    pub fn new(grid: Coord) -> Self {
        Interaction {
            selection: Vec::new(),
            hover: None,
            hover_end: None,
            grid,
            fine: grid,
            snap: true,
            keys: SnapKeys::default(),
            state: State::Idle,
            message: None,
            under: Vec::new(),
            last_click: None,
            inside: None,
            presses: Vec::new(),
        }
    }

    /// `p` on the grid in effect (the fine one with Shift), or `p` itself when snapping is
    /// off (unless Alt) or Ctrl is held.
    pub fn snap(&self, p: Point) -> Point {
        let g = self.step();
        if !self.snaps() || g <= 0 {
            return p;
        }
        let s = |v: Coord| (v as f64 / g as f64).round() as Coord * g;
        Point::new(s(p.x), s(p.y))
    }

    /// The grid in effect: the fine one while Shift is held.
    pub fn step(&self) -> Coord {
        if self.keys.fine { self.fine } else { self.grid }
    }

    /// Positions snap to the grid now: snapping is on (or Alt forces it) and Ctrl isn't
    /// held.
    pub fn snaps(&self) -> bool {
        !self.keys.free && (self.snap || self.keys.grid_only)
    }

    /// No press, drag or box selection in progress.
    pub fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// Where the dragged objects are: the grabbed one's reference point (a footprint's or
    /// symbol's origin, snapped to the grid), while a drag or a carried paste goes on.
    pub fn drag_position(&self) -> Option<Point> {
        match &self.state {
            State::Dragging(d) => Some(d.anchor + d.moved),
            _ => None,
        }
    }

    /// The loose wire or track end under the pointer, or the one pressed or being dragged (where
    /// it is now), which a drag moves along its line.
    pub fn loose_end(&self) -> Option<LooseEnd> {
        match &self.state {
            State::Idle => self.hover.and(self.hover_end),
            State::Pressed { end, .. } => *end,
            State::Dragging(d) => d.end.map(|e| LooseEnd { at: e.at + d.moved, ..e }),
            State::Boxing { .. } => None,
        }
    }

    /// The primary button is down where it was pressed (no drag yet).
    pub fn is_pressed(&self) -> bool {
        matches!(self.state, State::Pressed { .. })
    }

    /// End a press without a click (a long press opens a list instead), returning where
    /// it was.
    pub fn take_press(&mut self) -> Option<Point> {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Pressed { start, .. } => Some(start),
            other => {
                self.state = other;
                None
            }
        }
    }

    /// Select `id`, picked from a list of what lies under `at`: a click at `at` goes on
    /// with the item after it.
    pub fn pick<T: Target<Id = I>>(&mut self, t: &mut T, id: I, at: Point) {
        self.selection = vec![id];
        self.inside = None;
        self.last_click = Some(at);
        self.refresh(t);
    }

    pub fn is_dragging(&self) -> bool {
        matches!(self.state, State::Dragging(_))
    }

    /// Pasted objects are following the pointer.
    pub fn is_carrying(&self) -> bool {
        matches!(&self.state, State::Dragging(d) if d.carry)
    }

    /// The undo group of the objects being carried.
    pub fn carry_group(&self) -> Option<u64> {
        match &self.state {
            State::Dragging(d) if d.carry => Some(d.group),
            _ => None,
        }
    }

    /// Let `ids`, just pasted in undo group `group` with their reference point at
    /// `anchor`, follow the pointer (now at `pointer`) until a click drops them. Moves
    /// join `group`; Esc undoes it, paste included.
    pub fn carry<T: Target<Id = I>>(&mut self, t: &mut T, ids: Vec<I>, anchor: Point, pointer: Point, group: u64) {
        self.selection = ids.clone();
        self.inside = None;
        self.hover = None;
        self.message = None;
        self.state = State::Dragging(Drag {
            ids,
            start: pointer,
            anchor,
            moved: Point::ZERO,
            asked: (Point::ZERO, false),
            angle: Angle::ZERO,
            axis: None,
            stops: Vec::new(),
            end: None,
            group,
            executed: true,
            carry: true,
        });
        self.refresh(t);
    }

    /// Active box selection: rectangle and whether it is a crossing (Alt held) box.
    pub fn box_rect(&self) -> Option<(Rect, bool)> {
        match self.state {
            State::Boxing { start, current, crossing, .. } => Some((Rect::from_points(start, current), crossing)),
            _ => None,
        }
    }

    pub fn set_selection<T: Target<Id = I>>(&mut self, t: &mut T, ids: Vec<I>) {
        self.inside = self.inside.filter(|&i| ids == [i]);
        self.selection = ids;
        self.refresh(t);
    }

    /// Something joins the selection: an area selected by a click inside it goes.
    fn drop_inside(&mut self) {
        if let Some(i) = self.inside.take() {
            self.selection.retain(|&s| s != i);
        }
    }

    /// Forget selection and any gesture in progress (e.g. when the target is replaced).
    pub fn reset(&mut self) {
        self.selection.clear();
        self.hover = None;
        self.state = State::Idle;
        self.message = None;
        self.under.clear();
        self.last_click = None;
        self.inside = None;
        self.presses.clear();
    }

    /// Drop stale ids (after undo, delete, file reload) and push highlights to the target.
    pub fn refresh<T: Target<Id = I>>(&mut self, t: &mut T) {
        self.selection.retain(|&id| t.exists(id));
        if self.hover.is_some_and(|h| !t.exists(h)) {
            self.hover = None;
        }
        let hover = if matches!(self.state, State::Idle) { self.hover } else { None };
        match &mut self.state {
            // The selection the box would leave, live.
            State::Boxing { add, found, .. } => {
                found.retain(|&id| t.exists(id));
                // Ids may repeat: `highlight` takes them as a set.
                let kept: &[I] = if *add { &self.selection } else { &[] };
                let shown: Vec<I> = kept.iter().chain(found.iter()).copied().collect();
                t.highlight(&shown, None);
            }
            _ => t.highlight(&self.selection, hover),
        }
    }

    pub fn pointer<T: Target<Id = I>>(&mut self, t: &mut T, input: &PointerInput) {
        let state = std::mem::replace(&mut self.state, State::Idle);
        self.state = match (state, input.world) {
            (State::Idle, Some(p)) => {
                self.under = t.hits(p, input.tolerance);
                // Where the last click picked something, the pointer is on what it picked
                // (a later click there cycles on), else on the topmost item.
                let held = match self.selection[..] {
                    [s] if self.last_click.is_some_and(|c| (c - p).length() <= input.tolerance as f64)
                        && self.under.contains(&s) =>
                    {
                        Some(s)
                    }
                    _ => None,
                };
                self.hover = held.or(self.under.first().copied());
                // With other objects selected too, a drag moves them all.
                self.hover_end = self
                    .hover
                    .filter(|h| {
                        let others = self.selection.iter().any(|s| s != h);
                        !others || !(input.shift || input.command || self.selection.contains(h))
                    })
                    .and_then(|h| t.loose_end(h, p, input.tolerance));
                if input.pressed {
                    let hit = self.hover;
                    if self.presses.len() == 3 {
                        self.presses.remove(0);
                    }
                    self.presses.push(hit);
                    let next = held.and_then(|h| {
                        let i = self.under.iter().position(|&u| u == h)?;
                        Some(self.under[(i + 1) % self.under.len()]).filter(|&n| n != h)
                    });
                    let was_selected = hit.is_some_and(|h| self.selection.contains(&h));
                    let grip = hit.is_none_or(|h| t.grips(h, p, input.tolerance));
                    let handle = hit.filter(|_| !was_selected).map(|h| t.drag_handle(h)).filter(|&o| Some(o) != hit);
                    if let Some(h) = hit
                        && !was_selected
                        && grip
                        && handle.is_none()
                    {
                        if !(input.shift || input.command) {
                            self.selection.clear();
                        }
                        self.drop_inside();
                        self.selection.push(h);
                    }
                    State::Pressed {
                        start: p,
                        start_screen: input.screen,
                        hit,
                        was_selected,
                        next,
                        grip,
                        handle,
                        end: self.hover_end,
                    }
                } else {
                    State::Idle
                }
            }
            (State::Idle, None) => {
                self.hover = None;
                self.under.clear();
                State::Idle
            }
            (State::Pressed { start, start_screen, hit, was_selected, next, grip, handle, end }, p) => {
                let p = p.unwrap_or(start);
                // How far the hand moved, in world units: on screen when known.
                let moved = match (start_screen, input.screen) {
                    (Some(a), Some(b)) if input.nm_per_point > 0.0 => {
                        let (dx, dy) = ((b[0] - a[0]) * input.nm_per_point, (b[1] - a[1]) * input.nm_per_point);
                        Point::new(dx.round() as Coord, -dy.round() as Coord)
                    }
                    _ => p - start,
                };
                if input.released || !input.down {
                    // Click without drag.
                    let plain = !(input.shift || input.command);
                    match hit {
                        // Again where the last click was: the next item under it.
                        Some(_) if plain && next.is_some() => {
                            self.selection = next.into_iter().collect();
                            self.inside = next.filter(|&n| !t.grips(n, start, input.tolerance));
                        }
                        Some(h) if was_selected && input.command => self.selection.retain(|&s| s != h),
                        Some(h) if was_selected && !input.shift => {
                            self.selection = vec![h];
                            self.inside = hit.filter(|_| !grip);
                        }
                        // Shift or Cmd inside an area doesn't add it to other objects, which
                        // would then take it along.
                        Some(_) if !was_selected && !grip && !plain && !self.selection.is_empty() => {
                            // (Nor does a double click.)
                            if let Some(press) = self.presses.last_mut() {
                                *press = None;
                            }
                            self.message = Some("Click an area's outline to add it to the selection".into());
                        }
                        Some(h) if !was_selected && (!grip || handle.is_some()) => {
                            if !(input.shift || input.command) {
                                self.selection.clear();
                            }
                            self.drop_inside();
                            self.selection.push(h);
                            self.inside = hit.filter(|_| !grip);
                        }
                        Some(_) => {}
                        None if plain => self.selection.clear(),
                        None => {}
                    }
                    self.last_click = hit.filter(|_| plain).map(|_| start);
                    State::Idle
                } else if moved.length() > input.drag_threshold as f64 {
                    self.last_click = None;
                    if let Some(o) = handle
                        && !self.selection.contains(&o)
                    {
                        if !(input.shift || input.command) {
                            self.selection.clear();
                        }
                        self.drop_inside();
                        self.selection.push(o);
                    }
                    match handle.or(hit) {
                        // Grabbed where the pointer is now, less the hand's motion: if the
                        // view moved meanwhile, the object doesn't jump with it.
                        Some(h) if grip || (was_selected && self.selection.len() > 1) => {
                            self.start_drag(t, p - moved, h, end).map_or(State::Idle, State::Dragging)
                        }
                        _ => {
                            self.drop_inside();
                            State::Boxing {
                                start,
                                current: p,
                                crossing: input.alt,
                                add: input.shift || input.command,
                                found: t.in_rect(Rect::from_points(start, p), input.alt),
                            }
                        }
                    }
                } else {
                    State::Pressed { start, start_screen, hit, was_selected, next, grip, handle, end }
                }
            }
            (State::Dragging(mut drag), p) => {
                if let Some(p) = p {
                    self.drag_to(t, &mut drag, p);
                }
                if drag.carry {
                    if input.pressed && p.is_some() {
                        // Dropped; Idle ignores this click's release.
                        t.close_group();
                        State::Idle
                    } else {
                        State::Dragging(drag)
                    }
                } else if input.released || !input.down {
                    t.close_group();
                    State::Idle
                } else {
                    State::Dragging(drag)
                }
            }
            (State::Boxing { start, current: old, crossing: was, mut found, .. }, p) => {
                let current = p.unwrap_or(old);
                // Modifiers may go down or up during the drag; their state at the release
                // counts. The box is only searched again when it changed.
                let (crossing, add) = (input.alt, input.shift || input.command);
                if current != old || crossing != was {
                    found = t.in_rect(Rect::from_points(start, current), crossing);
                }
                if input.released || !input.down {
                    found.sort();
                    if !add {
                        self.selection.clear();
                    }
                    for id in found {
                        if !self.selection.contains(&id) {
                            self.selection.push(id);
                        }
                    }
                    State::Idle
                } else {
                    State::Boxing { start, current, crossing, add, found }
                }
            }
        };
        self.refresh(t);
    }

    fn start_drag<T: Target<Id = I>>(
        &mut self,
        t: &T,
        start: Point,
        grabbed: I,
        end: Option<LooseEnd>,
    ) -> Option<Drag<I>> {
        let ids: Vec<I> = self.selection.iter().copied().filter(|&id| t.anchor(id).is_some()).collect();
        if ids.is_empty() {
            self.message = Some("Nothing movable selected (locked items stay in place)".into());
            return None;
        }
        // It moves: looked up again once the pointer hovers after the drag.
        self.hover_end = None;
        let (mut anchor, mut axis) = (t.anchor(grabbed).unwrap_or(start), t.drag_axis(&ids));
        let stops = match &end {
            Some(e) => {
                // Along the line, as the axis is across it.
                let d = e.far - e.at;
                anchor = e.at;
                axis = Some(Point::new(-d.y, d.x));
                t.end_stops(grabbed, e)
            }
            None if axis.is_some() => t.drag_stops(&ids),
            None => Vec::new(),
        };
        Some(Drag {
            ids,
            start,
            anchor,
            moved: Point::ZERO,
            asked: (Point::ZERO, false),
            angle: Angle::ZERO,
            axis,
            stops,
            end,
            group: new_group(),
            executed: false,
            carry: false,
        })
    }

    /// Offset of a drag to pointer `p`: to where a section next to the segment is gone if
    /// it would be shorter than half a grid step, else as [`Self::grid_offset`].
    fn drag_offset(&self, drag: &Drag<I>, p: Point) -> Point {
        let target = self.grid_offset(drag, p);
        let Some(axis) = drag.axis.filter(|_| drag.angle == Angle::ZERO && self.keys.objects()) else {
            return target;
        };
        let length = |x: f64, y: f64| x.hypot(y);
        let (nx, ny) = (-axis.y as f64, axis.x as f64);
        let free = p - drag.start;
        let k = (free.x as f64 * nx + free.y as f64 * ny) / (nx * nx + ny * ny);
        let (x, y) = (k * nx, k * ny);
        let near = |s: &DragStop| {
            let (sx, sy) = (s.offset.x as f64, s.offset.y as f64);
            // How long the section would be at the pointer, and on the grid.
            let at_pointer = length(x - sx, y - sy);
            let on_grid = length(target.x as f64 - sx, target.y as f64 - sy);
            // The start stays in reach, however short the section is there.
            let at_start = length(x, y) < at_pointer;
            let shortest = if target == Point::ZERO { at_pointer } else { at_pointer.min(on_grid) };
            (!at_start && shortest * s.growth < self.step() as f64 / 2.0).then_some((at_pointer, s.offset))
        };
        drag.stops.iter().filter_map(near).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(target, |s| s.1)
    }

    /// Offset of a drag to pointer `p`: on the grid, and along the segment's axis if any.
    fn grid_offset(&self, drag: &Drag<I>, p: Point) -> Point {
        let free = p - drag.start;
        let Some(axis) = drag.axis.filter(|_| drag.angle == Angle::ZERO) else {
            return self.snap(drag.anchor + free) - drag.anchor;
        };
        // Perpendicular to the segment.
        let n = Point::new(-axis.y, axis.x);
        if n.x == 0 || n.y == 0 {
            let snapped = self.snap(drag.anchor + free) - drag.anchor;
            return if n.x == 0 { Point::new(0, snapped.y) } else { Point::new(snapped.x, 0) };
        }
        let (nx, ny) = (n.x as f64, n.y as f64);
        let k = (free.x as f64 * nx + free.y as f64 * ny) / (nx * nx + ny * ny);
        let g = self.step();
        if n.x.abs() == n.y.abs() && self.snaps() && g > 0 {
            // 45°: whole grid steps on both axes.
            let unit = Point::new(n.x.signum(), n.y.signum());
            let steps = (k * nx.abs() / g as f64).round() as Coord;
            return Point::new(unit.x * steps * g, unit.y * steps * g);
        }
        Point::new((k * nx).round() as Coord, (k * ny).round() as Coord)
    }

    fn drag_to<T: Target<Id = I>>(&mut self, t: &mut T, drag: &mut Drag<I>, p: Point) {
        let target = self.drag_offset(drag, p);
        let target = drag.end.map_or(target, |e| e.limit(target));
        // Alt and Ctrl drag across what's in the way.
        let asked = (target, drag.axis.is_some() && self.keys.objects());
        if if drag.carry { target == drag.moved } else { asked == drag.asked } {
            return;
        }
        drag.asked = asked;
        if drag.carry {
            // A carried paste moves by steps: its undo group holds the paste itself.
            let step = target - drag.moved;
            match t.edit(Edit::Move { ids: drag.ids.clone(), delta: step }.carried(true), Some(drag.group)) {
                Ok(note) => {
                    drag.moved = target;
                    drag.executed = true;
                    if note.is_some() {
                        self.message = note;
                    }
                }
                Err(e) => self.message = Some(e),
            }
            return;
        }
        let last = drag.moved;
        drag.moved = target;
        // Back at the start there is nothing to replay: that's no refusal.
        if !self.replay(t, drag) && last != Point::ZERO {
            // Refused (e.g. a shove that can't push something aside): stay where it last
            // went, keeping the message.
            let message = self.message.take();
            drag.moved = last;
            drag.asked.0 = last; // tried again, and said again, while the pointer stays
            self.replay(t, drag);
            self.message = message;
        }
    }

    /// Redo a drag from its start: undo what it did so far and apply its whole rotation
    /// and offset at once. What stays attached is then decided by the geometry at the
    /// start, never by what the drag passed over. False if an edit was refused.
    fn replay<T: Target<Id = I>>(&mut self, t: &mut T, drag: &mut Drag<I>) -> bool {
        if drag.executed {
            t.retract(drag.group);
            drag.executed = false;
        }
        if drag.asked.1 && drag.angle == Angle::ZERO && drag.moved != Point::ZERO {
            drag.moved = t.clear_offset(&drag.ids, drag.end.as_ref(), drag.moved, drag.group);
        }
        if let Some(end) = &drag.end {
            if drag.moved == Point::ZERO {
                return true;
            }
            return match t.stretch(drag.ids[0], end, drag.moved, drag.group) {
                Ok(()) => {
                    drag.executed = true;
                    // Drawn back to nothing, it was dropped from the selection.
                    if self.selection.is_empty() {
                        self.selection = drag.ids.clone();
                    }
                    true
                }
                Err(e) => {
                    self.message = Some(e);
                    false
                }
            };
        }
        let mut edits = Vec::new();
        if drag.angle != Angle::ZERO {
            edits.push(Edit::Rotate { ids: drag.ids.clone(), center: drag.anchor, angle: drag.angle });
        }
        if drag.moved != Point::ZERO {
            edits.push(Edit::Move { ids: drag.ids.clone(), delta: drag.moved });
        }
        for edit in edits {
            match t.edit(edit, Some(drag.group)) {
                Ok(note) => {
                    drag.executed = true;
                    if note.is_some() {
                        self.message = note;
                    }
                }
                Err(e) => {
                    self.message = Some(e);
                    return false;
                }
            }
        }
        true
    }

    /// Double click: select the chain of the item under the pointer (with `add`, add it
    /// to the selection).
    /// What a click of `count` clicks (2: double) is on: what its first press hit, not
    /// what that press cycled on to.
    pub fn clicked_on(&self, count: usize) -> Option<I> {
        match self.presses.len().checked_sub(count) {
            Some(i) => self.presses[i],
            None => self.hover,
        }
    }

    pub fn double_click<T: Target<Id = I>>(&mut self, t: &mut T, add: bool) {
        self.select_run(t, add, false);
    }

    /// Triple click: select everything connected to the item under the pointer (with
    /// `add`, add it to the selection).
    pub fn triple_click<T: Target<Id = I>>(&mut self, t: &mut T, add: bool) {
        self.select_run(t, add, true);
    }

    fn select_run<T: Target<Id = I>>(&mut self, t: &mut T, add: bool, connected: bool) {
        let Some(h) = self.clicked_on(if connected { 3 } else { 2 }) else { return };
        match self.state {
            State::Idle => {}
            // The second press may not have been released yet: the double click uses it up.
            State::Pressed { .. } => self.state = State::Idle,
            _ => return,
        }
        let chain = if connected { t.connected(h) } else { t.chain(h) };
        if add {
            self.drop_inside();
        } else {
            self.selection.clear();
            self.inside = self.inside.filter(|&i| chain == [i]);
        }
        for id in chain {
            if !self.selection.contains(&id) {
                self.selection.push(id);
            }
        }
        self.refresh(t);
    }

    pub fn key<T: Target<Id = I>>(&mut self, t: &mut T, action: KeyAction) {
        self.message = None;
        match action {
            KeyAction::Escape => match std::mem::replace(&mut self.state, State::Idle) {
                State::Dragging(drag) => {
                    if drag.executed {
                        t.retract(drag.group);
                    }
                    t.close_group();
                }
                State::Boxing { .. } | State::Pressed { .. } => {}
                State::Idle => self.selection.clear(),
            },
            KeyAction::SelectAll => {
                let mut ids = t.all();
                ids.sort();
                self.selection = ids;
                self.inside = None;
            }
            KeyAction::Delete => {
                if !self.is_dragging() && !self.selection.is_empty() {
                    let ids = self.selection.clone();
                    self.run(t, Edit::Delete { ids }, None);
                }
            }
            KeyAction::Rotate | KeyAction::Rotate45 => {
                let angle = if action == KeyAction::Rotate { Angle::DEG90 } else { Angle::deg(45.0) };
                if let State::Dragging(drag) = &mut self.state {
                    if drag.end.is_some() {
                        return; // a loose end only moves along its line
                    }
                    if drag.carry {
                        let center = drag.anchor + drag.moved;
                        let edit = Edit::Carry(Box::new(Edit::Rotate { ids: drag.ids.clone(), center, angle }));
                        match t.edit(edit, Some(drag.group)) {
                            Ok(_) => drag.executed = true,
                            Err(e) => self.message = Some(e),
                        }
                    } else {
                        // Rotating about the anchor, then moving, is the same as moving,
                        // then rotating about the moved anchor.
                        drag.angle = drag.angle.rotated_by(angle);
                        let mut drag = drag.clone();
                        self.replay(t, &mut drag);
                        self.state = State::Dragging(drag);
                    }
                } else if let Some(center) = self.pivot(t) {
                    let ids = self.selection.clone();
                    self.run(t, Edit::Rotate { ids, center, angle }, None);
                }
            }
            KeyAction::Mirror | KeyAction::Flip => {
                if let State::Dragging(drag) = &mut self.state {
                    if drag.carry {
                        let axis_x = (drag.anchor + drag.moved).x;
                        let ids = drag.ids.clone();
                        let edit = if action == KeyAction::Mirror {
                            Edit::Mirror { ids, axis_x }
                        } else {
                            Edit::Flip { ids, axis_x }
                        };
                        match t.edit(Edit::Carry(Box::new(edit)), Some(drag.group)) {
                            Ok(_) => drag.executed = true,
                            Err(e) => self.message = Some(e),
                        }
                        self.refresh(t);
                    }
                    return;
                }
                let Some(center) = self.pivot(t) else { return };
                let ids = self.selection.clone();
                let edit = if action == KeyAction::Mirror {
                    Edit::Mirror { ids, axis_x: center.x }
                } else {
                    Edit::Flip { ids, axis_x: center.x }
                };
                self.run(t, edit, None);
            }
        }
        self.refresh(t);
    }

    fn run<T: Target<Id = I>>(&mut self, t: &mut T, edit: Edit<I>, group: Option<u64>) {
        match t.edit(edit, group) {
            Ok(note) => self.message = note,
            Err(e) => self.message = Some(e),
        }
    }

    /// Rotation/mirror pivot: the anchor of a single item, otherwise the snapped center of
    /// the selection bounds.
    fn pivot<T: Target<Id = I>>(&self, t: &T) -> Option<Point> {
        if let [id] = self.selection[..]
            && let Some(p) = t.anchor(id)
        {
            return Some(p);
        }
        let bounds = Rect::union_all(self.selection.iter().filter_map(|&id| t.bounds(id)))?;
        Some(self.snap(bounds.center()))
    }
}

/// The point that snaps to the grid when an object is dragged.
pub fn reference_point(project: &Project, id: ObjectId) -> Option<Point> {
    let s = &project.schematic;
    let b = &project.board;
    match id {
        ObjectId::Sheet(i) => s.sheets.get(i).map(|o| o.pos),
        ObjectId::Symbol(i) => s.symbols.get(i).map(|o| o.pos),
        ObjectId::Wire(i) => s.wires.get(i).map(|o| o.a),
        ObjectId::BusWire(i) => s.bus_wires.get(i).map(|o| o.a),
        ObjectId::BusEntry(i) => s.bus_entries.get(i).map(|o| o.pos),
        ObjectId::Junction(i) => s.junctions.get(i).map(|o| o.pos),
        ObjectId::NoConnect(i) => s.no_connects.get(i).map(|o| o.pos),
        ObjectId::PowerFlag(i) => s.power_flags.get(i).map(|o| o.pos),
        ObjectId::Label(i) => s.labels.get(i).map(|o| o.pos),
        ObjectId::SchText(i) => s.texts.get(i).map(|o| o.text.pos),
        ObjectId::SchGraphic(i) => s.graphics.get(i).map(|o| shape_anchor(&o.shape)),
        ObjectId::Footprint(i) => b.footprints.get(i).map(|o| o.pos),
        ObjectId::SymbolField(i) => {
            let f = s.fields.get(i)?;
            s.symbols.get(f.symbol).map(|sym| sym.transform().point(f.text.pos))
        }
        ObjectId::FootprintField(i) => {
            let f = b.fields.get(i)?;
            b.footprints.get(f.footprint).map(|fp| fp.transform().point(f.text.pos))
        }
        ObjectId::Track(i) => b.tracks.get(i).map(|o| o.a),
        ObjectId::Via(i) => b.vias.get(i).map(|o| o.pos),
        ObjectId::Zone(i) => b.zones.get(i).and_then(|o| o.outline.first().copied()),
        ObjectId::Keepout(i) => b.keepouts.get(i).and_then(|o| o.outline.first().copied()),
        ObjectId::BoardGraphic(i) => b.graphics.get(i).map(|o| shape_anchor(&o.shape)),
        ObjectId::BoardText(i) => b.texts.get(i).map(|o| o.text.pos),
        ObjectId::BoardImage(i) => b.images.get(i).map(|o| o.at.pos),
        ObjectId::SchImage(i) => s.images.get(i).map(|o| o.at.pos),
        _ => None,
    }
}

/// The point of a drawing that snaps to the grid when it's dragged.
fn shape_anchor(s: &Shape) -> Point {
    match s {
        Shape::Line { a, .. } | Shape::Rect { a, .. } => *a,
        Shape::Arc { center, .. } | Shape::Circle { center, .. } => *center,
        Shape::Polygon { points, .. } => points.first().copied().unwrap_or_default(),
    }
}
