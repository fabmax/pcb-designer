//! The editors' grid settings (size, fine grid, snapping, visibility), remembered with the
//! project next to its tools' settings (`ProjectState::tools`, saved in the workspace): one
//! family per kind of editor, which all editors of that kind share, in every window.
//!
//! Each editor notes the settings it last had in common with the project
//! ([`GridEditor::seen`]). That tells whose turn it is when the two differ: an editor that
//! moved away from its note was changed by the user, one that didn't is out of date.

use std::collections::BTreeMap;

use model::{Coord, mm};
use render::gpu::Background;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::units::{GridKind, Unit};

/// The kinds of editors with a grid of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Schematic,
    Board,
    Symbol,
    Footprint,
    Gerber,
}

impl Family {
    /// The key among the project's remembered settings.
    fn key(self) -> &'static str {
        match self {
            Family::Schematic => "schematic_grid",
            Family::Board => "board_grid",
            Family::Symbol => "symbol_grid",
            Family::Footprint => "footprint_grid",
            Family::Gerber => "gerber_grid",
        }
    }

    pub fn kind(self) -> GridKind {
        match self {
            Family::Schematic | Family::Symbol => GridKind::Schematic,
            Family::Board | Family::Footprint | Family::Gerber => GridKind::Board,
        }
    }

    pub fn default_grid(self) -> GridSettings {
        let (size, fine) = match self {
            Family::Schematic | Family::Symbol => (1.27, 0.635),
            Family::Board | Family::Gerber => (0.5, 0.1),
            Family::Footprint => (0.25, 0.05),
        };
        GridSettings { size: mm(size), fine: mm(fine), snap: true, show: true }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSettings {
    pub size: Coord,
    pub fine: Coord,
    pub snap: bool,
    pub show: bool,
}

/// Grid settings as saved, with the unit they were chosen in: under another one they are
/// rounded (0.5 mm shows as 25 mil), and back in the first they are as chosen.
#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    grid: GridSettings,
    unit: Unit,
}

/// The project's grid for `family` (the default if it has none), for `unit`.
fn stored(tools: &BTreeMap<String, Value>, family: Family, unit: Unit) -> GridSettings {
    let saved = tools.get(family.key()).and_then(|v| Saved::deserialize(v).ok());
    let Saved { mut grid, unit: chosen_in } =
        saved.unwrap_or(Saved { grid: family.default_grid(), unit: Unit::default() });
    for v in [&mut grid.size, &mut grid.fine] {
        // The range of the grid menu's fields: a zero from an edited file breaks snapping.
        *v = (*v).clamp(1_000, 100_000_000);
        if chosen_in != unit {
            *v = family.kind().nearest_preset(*v, unit);
        }
    }
    grid
}

/// An editor's grid settings, where it keeps them.
pub struct GridEditor<'a> {
    pub family: Family,
    pub size: &'a mut Coord,
    pub fine: &'a mut Coord,
    pub snap: &'a mut bool,
    pub background: &'a mut Background,
    /// What it last had in common with the project (`None`: a new editor, which takes the
    /// project's).
    pub seen: &'a mut Option<GridSettings>,
}

impl GridEditor<'_> {
    fn get(&self) -> GridSettings {
        GridSettings { size: *self.size, fine: *self.fine, snap: *self.snap, show: self.background.show_grid }
    }

    fn set(&mut self, g: GridSettings) {
        *self.size = g.size;
        *self.fine = g.fine;
        *self.snap = g.snap;
        self.background.show_grid = g.show;
        self.background.grid = Unit::Mm.value(g.size) as f32;
    }
}

/// What [`sync`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Synced {
    /// The user changed a grid: the project's settings have it now.
    pub stored: bool,
    /// An editor took other settings than it had.
    pub adopted: bool,
}

/// Stores what the user changed in one of `editors` in the project's settings, and gives
/// every editor the project's.
pub fn sync(editors: &mut [GridEditor<'_>], tools: &mut BTreeMap<String, Value>, unit: Unit) -> Synced {
    let mut done = Synced::default();
    for e in editors.iter() {
        let grid = e.get();
        if e.seen.is_some_and(|seen| seen != grid) && stored(tools, e.family, unit) != grid {
            tools.insert(e.family.key().into(), view::tool_memory::remember(&Saved { grid, unit }));
            done.stored = true;
        }
    }
    for e in editors {
        let grid = stored(tools, e.family, unit);
        if e.get() != grid {
            e.set(grid);
            done.adopted = true;
        }
        *e.seen = Some(grid);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(Family, GridSettings, Background, Option<GridSettings>);

    impl Fake {
        fn new(family: Family) -> Fake {
            Fake(family, family.default_grid(), Background::default(), None)
        }

        fn grid(&self) -> GridSettings {
            GridSettings { show: self.2.show_grid, ..self.1 }
        }
    }

    type Tools = BTreeMap<String, Value>;

    fn run(fakes: &mut [&mut Fake], tools: &mut Tools, unit: Unit) -> Synced {
        let mut editors: Vec<GridEditor> = fakes
            .iter_mut()
            .map(|f| GridEditor {
                family: f.0,
                size: &mut f.1.size,
                fine: &mut f.1.fine,
                snap: &mut f.1.snap,
                background: &mut f.2,
                seen: &mut f.3,
            })
            .collect();
        sync(&mut editors, tools, unit)
    }

    #[test]
    fn a_change_is_stored_and_comes_back() {
        let mut tools = Tools::new();
        let (mut a, mut b, mut board) =
            (Fake::new(Family::Schematic), Fake::new(Family::Schematic), Fake::new(Family::Board));
        assert!(!run(&mut [&mut a, &mut b, &mut board], &mut tools, Unit::Mm).stored);
        assert!(tools.is_empty(), "defaults aren't saved");

        // Changed in the second sheet: the first follows, the board doesn't.
        (b.1.size, b.1.snap, b.2.show_grid) = (mm(2.0), false, false);
        assert_eq!(
            run(&mut [&mut a, &mut b, &mut board], &mut tools, Unit::Mm),
            Synced { stored: true, adopted: true }
        );
        assert_eq!(a.grid(), b.grid());
        assert_eq!((a.grid().size, a.grid().snap, a.grid().show, a.2.grid), (mm(2.0), false, false, 2.0));
        assert_eq!(board.grid(), Family::Board.default_grid());
        assert_eq!(run(&mut [&mut a, &mut b, &mut board], &mut tools, Unit::Mm), Synced::default());

        // After a restart, a new editor takes them, through the saved file.
        let mut tools: Tools = serde_json::from_str(&serde_json::to_string(&tools).unwrap()).unwrap();
        let mut new = Fake::new(Family::Schematic);
        assert_eq!(run(&mut [&mut new], &mut tools, Unit::Mm), Synced { stored: false, adopted: true });
        assert_eq!(new.grid(), a.grid());

        // Back to the default is a choice too; another project's settings replace it.
        new.1 = Family::Schematic.default_grid();
        new.2.show_grid = true;
        assert!(run(&mut [&mut new], &mut tools, Unit::Mm).stored);
        assert!(!run(&mut [&mut a], &mut tools, Unit::Mm).stored, "another window follows");
        assert_eq!(a.grid(), Family::Schematic.default_grid());
    }

    #[test]
    fn another_unit_rounds_without_forgetting() {
        let mut tools = Tools::new();
        let mut e = Fake::new(Family::Board);
        run(&mut [&mut e], &mut tools, Unit::Mm);
        e.1.size = mm(0.3);
        run(&mut [&mut e], &mut tools, Unit::Mm);
        assert!(!run(&mut [&mut e], &mut tools, Unit::Mil).stored);
        assert_eq!(e.grid().size, Unit::Mil.to_nm(10.0));
        run(&mut [&mut e], &mut tools, Unit::Mm);
        assert_eq!(e.grid().size, mm(0.3));
    }

    #[test]
    fn unusable_values_fall_back() {
        let mut tools = Tools::new();
        tools.insert("board_grid".into(), serde_json::json!({ "size": "wide" }));
        assert_eq!(stored(&tools, Family::Board, Unit::Mm), Family::Board.default_grid());
        let zero = serde_json::json!({ "size": 0, "fine": -5, "snap": true, "show": true, "unit": "mm" });
        tools.insert("board_grid".into(), zero);
        let g = stored(&tools, Family::Board, Unit::Mm);
        assert_eq!((g.size, g.fine), (1_000, 1_000));
    }
}
