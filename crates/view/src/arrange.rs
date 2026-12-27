//! Arranging the selected parts (symbols or footprints) in a row or column and spacing
//! them evenly: the buttons in Properties. Only positions count, not sizes.

use std::collections::{BTreeSet, HashMap};

use editor_core::connectivity::Connectivity;
use editor_core::{Command, DocCore};
use model::*;

/// Symbols are spaced in steps of this, so their pins stay where wires can meet them.
const SCHEMATIC_STEP: Coord = 1_270_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    /// The same height for all: that of the middle one.
    Row,
    /// All below each other, where the middle one is.
    Column,
    /// Evenly from the leftmost to the rightmost.
    SpaceAcross,
    /// Evenly from the lowest to the topmost.
    SpaceDown,
}

impl Arrange {
    pub const ALL: [Arrange; 4] = [Arrange::Row, Arrange::Column, Arrange::SpaceAcross, Arrange::SpaceDown];

    pub fn tip(self) -> &'static str {
        match self {
            Arrange::Row => "Align in a row, through the middle part",
            Arrange::Column => "Align in a column, through the middle part",
            Arrange::SpaceAcross => "Space evenly between the leftmost and the rightmost part",
            Arrange::SpaceDown => "Space evenly between the topmost and the lowest part",
        }
    }

    /// Whether it changes x, not y.
    fn is_x(self) -> bool {
        matches!(self, Arrange::Column | Arrange::SpaceAcross)
    }

    /// How many parts it takes to change anything.
    fn needs(self) -> usize {
        match self {
            Arrange::Row | Arrange::Column => 2,
            Arrange::SpaceAcross | Arrange::SpaceDown => 3,
        }
    }
}

/// The parts among `ids` with their positions, and the step they are spaced in: the
/// symbols, or else the footprints.
fn parts(project: &Project, ids: &[ObjectId]) -> (Vec<(ObjectId, Point)>, Coord) {
    let symbol = |&id: &ObjectId| match id {
        ObjectId::Symbol(s) => project.schematic.symbols.get(s).map(|s| (id, s.pos)),
        _ => None,
    };
    let footprint = |&id: &ObjectId| match id {
        ObjectId::Footprint(f) => project.board.footprints.get(f).map(|f| (id, f.pos)),
        _ => None,
    };
    let symbols: Vec<_> = ids.iter().filter_map(symbol).collect();
    if symbols.is_empty() { (ids.iter().filter_map(footprint).collect(), 1) } else { (symbols, SCHEMATIC_STEP) }
}

/// Whether there is something to arrange: several parts.
pub fn applies(ids: &[ObjectId]) -> bool {
    let count = |f: fn(&ObjectId) -> bool| ids.iter().filter(|id| f(id)).take(2).count() == 2;
    count(|id| matches!(id, ObjectId::Symbol(_))) || count(|id| matches!(id, ObjectId::Footprint(_)))
}

/// Why `how` can't be done with `ids`.
pub fn refused(project: &Project, ids: &[ObjectId], how: Arrange) -> Option<&'static str> {
    let (parts, _) = parts(project, ids);
    let locked = |id: &ObjectId| matches!(id, ObjectId::Footprint(f) if project.board.footprints.get(*f).is_some_and(|f| f.locked));
    if parts.len() < how.needs() {
        return Some("Select three parts or more");
    }
    parts.iter().any(|(id, _)| locked(id)).then_some("A selected footprint is locked")
}

/// Arrange the parts among `ids` in one undo step. Returns a warning when wires that came
/// to lie on each other joined nets.
pub fn run(doc: &mut DocCore, ids: &[ObjectId], how: Arrange) -> Result<Option<String>, String> {
    let commands = arrange(doc.project(), ids, how);
    if commands.is_empty() {
        return Ok(None);
    }
    let before = doc.current_connectivity().clone();
    doc.execute_commands(commands).map_err(|e| e.to_string())?;
    let joined = joined(&before, doc.current_connectivity());
    Ok(joined.map(|(a, b)| format!("Wires now touch: this joined the nets {a} and {b}. Undo to go back.")))
}

/// Two nets of `before` that are one in `after`.
fn joined<'a>(before: &'a Connectivity, after: &Connectivity) -> Option<(&'a str, &'a str)> {
    let mut pins = HashMap::new();
    let mut labels = HashMap::new();
    for (i, n) in before.nets.iter().enumerate() {
        pins.extend(n.pins.iter().map(|p| ((p.symbol, p.pin), i)));
        labels.extend(n.labels.iter().map(|&l| (l, i)));
    }
    after.nets.iter().find_map(|n| {
        let pins = n.pins.iter().filter_map(|p| pins.get(&(p.symbol, p.pin)));
        let was: BTreeSet<usize> = pins.chain(n.labels.iter().filter_map(|l| labels.get(l))).copied().collect();
        let mut names = was.into_iter().map(|i| before.nets[i].name.as_str());
        Some((names.next()?, names.next()?))
    })
}

/// The moves that arrange the parts among `ids`, to run as one step; wires and tracks stay
/// attached.
pub fn arrange(project: &Project, ids: &[ObjectId], how: Arrange) -> Vec<Command> {
    let (mut parts, step) = parts(project, ids);
    if parts.len() < how.needs() {
        return Vec::new();
    }
    let at = |p: Point| if how.is_x() { p.x } else { p.y };
    let across = |p: Point| if how.is_x() { p.y } else { p.x };
    parts.sort_by_key(|&(_, p)| (at(p), across(p)));
    let last = parts.len() - 1;
    let (first, middle) = (at(parts[0].1), at(parts[last / 2].1));
    let span = at(parts[last].1) - first;
    let moves: Vec<(ObjectId, Coord)> = parts
        .iter()
        .enumerate()
        .map(|(i, &(id, p))| {
            let to = match how {
                Arrange::Row | Arrange::Column => middle,
                // The outermost stay, also when they are off the grid.
                _ if i == last => at(p),
                _ => {
                    let offset = span as f64 * i as f64 / last as f64;
                    first + (offset / step as f64).round() as Coord * step
                }
            };
            (id, to - at(p))
        })
        .collect();
    // One after another, each into room already left: a pin put on another's wire on the way
    // would join it. So those going up go from the top, those going down from the bottom.
    let up = moves.iter().rev().filter(|(_, d)| *d > 0);
    let down = moves.iter().filter(|(_, d)| *d < 0);
    up.chain(down)
        .map(|&(id, d)| Command::Move {
            ids: vec![id],
            delta: if how.is_x() { Point::new(d, 0) } else { Point::new(0, d) },
            keep_connected: true,
        })
        .collect()
}
