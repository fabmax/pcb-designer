//! Schematic → board sync, run inside every command's transaction so undo reverts both.
//!
//! The board only stores *placements* of components. Which footprint a placement shows
//! is derived from the component's part variant, so changing between variants with a
//! footprint needs no board edit but the reference and value texts, which go where the new
//! footprint has them. Else this module only creates and removes placements: a
//! component is on the board exactly when its variant has a footprint. Changed
//! components and components of changed parts are checked; copper at removed
//! placements stays.

use std::collections::{HashMap, HashSet};

use model::*;

use crate::CommandError;
use crate::transaction::Transaction;

/// Gap between the board and the staging area for new footprints.
const STAGING_GAP: Coord = 10 * MM;
/// Width of the staging area: footprints fill it in rows, then it grows downwards.
const STAGING_WIDTH: Coord = 100 * MM;
/// Column width of the staging area's packing, and the grid footprints land on.
const STAGING_STEP: Coord = 1_270_000;
/// Space kept around each footprint in the staging area.
const STAGING_MARGIN: Coord = 2_540_000;

pub(crate) fn sync_board(tx: &mut Transaction) -> Result<(), CommandError> {
    let mut touched: Vec<Id> = Vec::new();
    let mut parts: HashSet<Id> = HashSet::new();
    for c in tx.changes() {
        match c.id {
            ObjectId::Component(id) => touched.push(id),
            ObjectId::LibPart(id) => drop(parts.insert(id)),
            _ => {}
        }
    }
    let footprint_before = footprints_before(tx);
    let p = tx.project();
    if !parts.is_empty() {
        touched.extend(p.schematic.components.iter().filter(|c| parts.contains(&c.part)).map(|c| c.id));
    }
    if touched.is_empty() {
        return Ok(());
    }
    let mut placements: HashMap<Id, Vec<Id>> = HashMap::new();
    for f in p.board.footprints.iter() {
        placements.entry(f.component).or_default().push(f.id);
    }
    let mut new_components = Vec::new();
    let mut removed = Vec::new();
    let mut swapped = HashSet::new();
    let mut seen = HashSet::new();
    for id in touched {
        if !seen.insert(id) {
            continue;
        }
        let variant = p.schematic.components.get(id).and_then(|c| p.library.parts.get(c.part)?.variant(c.variant));
        let on_board = variant.is_some_and(|v| v.footprint.is_some());
        match placements.remove(&id) {
            None if on_board => new_components.push(id),
            Some(fs) if !on_board => removed.extend(fs),
            Some(fs) if footprint_before(id).is_some_and(|f| Some(f) != variant.and_then(|v| v.footprint)) => {
                swapped.extend(fs);
            }
            _ => {}
        }
    }
    for &f in &removed {
        tx.remove(ObjectId::Footprint(f))?;
    }
    crate::command::remove_fields(tx, &removed.into_iter().collect())?;
    crate::command::reset_fields(tx, &swapped)?;
    if new_components.is_empty() {
        return Ok(());
    }
    let mut staging = Staging::new(tx.project());
    for component in new_components {
        let p = tx.project();
        let c = p.schematic.components.get(component);
        let extent = c.and_then(|c| p.library.footprint_of(c.part, c.variant)).map(crate::query::footprint_extent);
        let pos = staging.place(extent.unwrap_or(Rect::around(Point::ZERO, MM)));
        let fp =
            FootprintInstance { id: Id::new(), component, pos, rotation: Angle::ZERO, side: Side::Top, locked: false };
        let id = fp.id;
        tx.insert(Object::Footprint(fp))?;
        crate::command::insert_fields(tx, id)?;
    }
    Ok(())
}

/// The footprint each component had before this command (`None`: none, or a new component).
fn footprints_before(tx: &Transaction) -> impl Fn(Id) -> Option<Id> + use<> {
    // The first change of an object holds what it was.
    let mut components: HashMap<Id, Option<(Id, Id)>> = HashMap::new();
    let mut variants: HashMap<Id, HashMap<Id, Option<Id>>> = HashMap::new();
    let of = |p: &Part| p.variants.iter().map(|v| (v.id, v.footprint)).collect();
    for c in tx.changes() {
        let before = c.before.as_ref().map(|(_, o)| o);
        match (c.id, before) {
            (ObjectId::Component(id), Some(Object::Component(c))) => {
                components.entry(id).or_insert(Some((c.part, c.variant)));
            }
            (ObjectId::Component(id), _) => {
                components.entry(id).or_insert(None);
            }
            (ObjectId::LibPart(id), Some(Object::LibPart(p))) => {
                variants.entry(id).or_insert_with(|| of(p));
            }
            _ => {}
        }
    }
    let p = tx.project();
    // Components that changed only with their part, and parts that didn't change.
    for c in p.schematic.components.iter().filter(|c| variants.contains_key(&c.part)) {
        components.entry(c.id).or_insert(Some((c.part, c.variant)));
    }
    for (part, _) in components.values().flatten() {
        if let Some(p) = p.library.parts.get(*part) {
            variants.entry(*part).or_insert_with(|| of(p));
        }
    }
    move |component| {
        let (part, variant) = (*components.get(&component)?)?;
        *variants.get(&part)?.get(&variant)?
    }
}

/// The staging area to the right of the board outline, packed as a skyline: columns
/// `STAGING_STEP` wide, each holding how far down it is taken. A footprint goes where it
/// sits highest (then leftmost), so footprints fill rows and small ones tuck in beside
/// tall ones. Footprints already there (anything right of the board) take their room.
struct Staging {
    /// Left edge of the area.
    x: Coord,
    /// Per column: the top of the free room below what is there.
    sky: Vec<Coord>,
}

impl Staging {
    fn new(project: &Project) -> Staging {
        let board = &project.board;
        let outline =
            Rect::union_all(board.graphics.iter().filter(|g| g.layer == LayerId::OUTLINE).map(|g| g.shape.bounds()));
        let (right, top) = outline.map_or((0, 0), |r| (r.max.x, r.max.y));
        let x = right + STAGING_GAP;
        let mut sky = vec![top; (STAGING_WIDTH / STAGING_STEP) as usize];
        // How far any footprint reaches from its origin (whatever its rotation): those
        // whose origin is farther left of the area than that are skipped cheaply.
        let reach = project
            .library
            .footprints
            .iter()
            .map(|f| {
                let r = crate::query::footprint_extent(f);
                [r.min.x, r.min.y, r.max.x, r.max.y].iter().map(|v| v.abs()).max().unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        for f in board.footprints.iter().filter(|f| f.pos.x + 2 * reach > x) {
            let Some(def) = crate::query::footprint_of_instance(project, f) else { continue };
            let r = crate::query::footprint_extent(def);
            let t = f.transform();
            let corners = [r.min, Point::new(r.max.x, r.min.y), r.max, Point::new(r.min.x, r.max.y)];
            let Some(r) = Rect::union_all(corners.map(|c| t.point(c)).map(|c| Rect::from_points(c, c))) else {
                continue;
            };
            // Only what reaches into the staging area.
            if r.max.x <= x {
                continue;
            }
            let first = ((r.min.x - x).max(0) / STAGING_STEP) as usize;
            let last = ((r.max.x - x + STAGING_MARGIN) / STAGING_STEP).max(0) as usize;
            for c in sky.iter_mut().take(last + 1).skip(first) {
                *c = (*c).min(r.min.y - STAGING_MARGIN);
            }
        }
        Staging { x, sky }
    }

    /// Take room for a footprint covering `extent` (around its origin); returns its
    /// position, on the `STAGING_STEP` grid.
    fn place(&mut self, extent: Rect) -> Point {
        let cols = self.sky.len();
        let w = extent.max.x - extent.min.x + STAGING_MARGIN;
        // Columns taken, one more for the snap to the grid below.
        let n = (((w + STAGING_STEP - 1) / STAGING_STEP) as usize + 1).clamp(1, cols);
        let (mut best, mut best_top) = (0, Coord::MIN);
        for first in 0..=cols - n {
            let top = self.sky[first..first + n].iter().copied().min().unwrap();
            if top > best_top {
                (best, best_top) = (first, top);
            }
        }
        // The extent's top left corner at the free room's (x up to the next grid line,
        // y down to the one below), so the origin is on the grid.
        let snap_up = |v: Coord| {
            v.div_euclid(STAGING_STEP) * STAGING_STEP + if v.rem_euclid(STAGING_STEP) == 0 { 0 } else { STAGING_STEP }
        };
        let x = snap_up(self.x + best as Coord * STAGING_STEP - extent.min.x);
        let y = (best_top - extent.max.y).div_euclid(STAGING_STEP) * STAGING_STEP;
        let bottom = y + extent.min.y - STAGING_MARGIN;
        for c in &mut self.sky[best..best + n] {
            *c = bottom;
        }
        Point::new(x, y)
    }
}
