//! What a window without widgets still has of each view: its interaction (the selection,
//! the grid, a drag going on). A shell with canvases keeps these with its panes; a host
//! without a window keeps them here.

use model::{ObjectId, Project};
use view::{Interaction, ViewId};

/// The interactions of the board's and the sheets' views, made when first asked for.
#[derive(Default)]
pub struct Interactions {
    list: Vec<(ViewId, Interaction<ObjectId>)>,
}

impl Interactions {
    /// The interaction of `view`; a new one takes the grid of its editor's others.
    pub fn get(&mut self, view: ViewId) -> &mut Interaction<ObjectId> {
        let i = match self.list.iter().position(|(v, _)| *v == view) {
            Some(i) => i,
            None => {
                let mut it = Interaction::for_view(view.kind());
                if let Some((_, other)) = self.list.iter().find(|(v, _)| v.kind() == view.kind()) {
                    (it.grid, it.fine, it.snap) = (other.grid, other.fine, other.snap);
                }
                self.list.push((view, it));
                self.list.len() - 1
            }
        };
        &mut self.list[i].1
    }

    /// The selection in `view`.
    pub fn selection(&self, view: ViewId) -> Vec<ObjectId> {
        self.list.iter().find(|(v, _)| *v == view).map(|(_, it)| it.selection.clone()).unwrap_or_default()
    }

    /// Drop the interactions of sheets that no longer exist.
    pub fn retain_sheets(&mut self, project: &Project) {
        self.list.retain(|(v, _)| v.sheet().is_none_or(|s| project.schematic.sheets.contains(s)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use view::Document;

    #[test]
    fn a_selection_is_kept_per_view_and_only_of_what_exists() {
        let mut doc = Document::new(view::demo::demo_project());
        let mut its = Interactions::default();
        let board = ViewId::Board;
        let track = ObjectId::Track(doc.project().board.tracks.iter().next().unwrap().id);
        let gone = ObjectId::Track(model::Id::new());
        its.get(board).set_selection(&mut doc.target(board), vec![track, gone]);
        assert_eq!(its.selection(board), vec![track]);
        assert!(its.selection(doc.root()).is_empty());
        // A sheet's interaction goes with its sheet.
        let root = doc.root();
        its.get(root);
        its.retain_sheets(&model::Project::new("other"));
        assert_eq!(its.list.len(), 1);
    }
}
