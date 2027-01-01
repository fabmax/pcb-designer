//! [`Editor`]: a project plus its undo history. All modifications go through
//! [`Editor::execute`], [`Editor::undo`] and [`Editor::redo`], which return the effective
//! changes so views and derived data (connectivity, render scenes) can update
//! incrementally.

use model::{ObjectId, Project};

use crate::CommandError;
use crate::command::Command;
use crate::history::History;
use crate::sync::sync_board;
use crate::transaction::{ChangeSet, Transaction, apply_forward, apply_reverse};

pub struct Editor {
    project: Project,
    history: History,
}

/// What [`Editor::execute_all`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    /// The changes of all commands, as one set.
    pub changes: ChangeSet,
    /// The commands' labels, in order.
    pub labels: Vec<String>,
}

/// A command of [`Editor::execute_all`] failed; nothing was changed.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchError {
    /// Which command (from 0).
    pub index: usize,
    pub error: CommandError,
}

/// A command with what follows every command: wires and tracks tidied, the board synced.
fn run(command: Command, tx: &mut Transaction) -> Result<(), CommandError> {
    let tidy = command.tidy_keep();
    command.apply(tx)?;
    if let Some(keep) = tidy {
        crate::segment_tidy::tidy(tx, &keep)?;
    }
    sync_board(tx)
}

impl Editor {
    pub fn new(project: Project) -> Self {
        Self { project, history: History::default() }
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn into_project(self) -> Project {
        self.project
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// Run a command atomically: on error nothing changes.
    pub fn execute(&mut self, command: Command) -> Result<ChangeSet, CommandError> {
        self.execute_grouped(command, None)
    }

    /// Like [`Editor::execute`], but consecutive commands with the same `group` (e.g. the
    /// per-frame moves of one drag) become a single undo step. Call
    /// [`Editor::close_group`] when the interaction ends.
    pub fn execute_grouped(&mut self, command: Command, group: Option<u64>) -> Result<ChangeSet, CommandError> {
        let label = command.label();
        self.transact(label, group, |tx| run(command, tx))
    }

    /// Like [`Editor::execute_grouped`], with the commands `then` makes from the project
    /// and the objects `command` changed run in the same transaction (a drag step and the
    /// pushes it causes). Wires and tracks are tidied once, after all of them, keeping the
    /// ids `command` keeps.
    pub fn execute_then(
        &mut self,
        command: Command,
        group: Option<u64>,
        then: impl FnOnce(&Project, &[ObjectId]) -> Result<Vec<Command>, CommandError>,
    ) -> Result<ChangeSet, CommandError> {
        let label = command.label();
        self.transact(label, group, |tx| {
            let tidy = command.tidy_keep();
            command.apply(tx)?;
            let mut ids: Vec<ObjectId> = tx.changes().iter().map(|c| c.id).collect();
            ids.sort();
            ids.dedup();
            for c in then(tx.project(), &ids)? {
                c.apply(tx)?;
            }
            if let Some(keep) = tidy {
                crate::segment_tidy::tidy(tx, &keep)?;
            }
            sync_board(tx)
        })
    }

    /// How far towards `offset` a drag may move track `id` (see
    /// [`track_band::clear_offset`](crate::track_band)); changes nothing.
    pub(crate) fn clear_offset(
        &mut self,
        copper: &crate::copper::BoardConnectivity,
        id: model::Id,
        end: Option<&crate::loose_end::LooseEnd>,
        offset: model::Point,
    ) -> model::Point {
        crate::track_band::clear_offset(&mut self.project, copper, id, end, offset)
    }

    /// Run several commands as one transaction and one undo step: if one fails, nothing
    /// changes (the history neither: no undo or redo step comes or goes). Each step makes
    /// its command from the project as the earlier ones left it (a command naming a sheet
    /// an earlier one added), and runs like a command of its own (tidied and synced to the
    /// board before the next).
    pub fn execute_all<S>(&mut self, steps: impl IntoIterator<Item = S>) -> Result<Batch, BatchError>
    where
        S: FnOnce(&Project) -> Result<Command, CommandError>,
    {
        let mut labels = Vec::new();
        let mut failed = 0;
        let mut tx = Transaction::new(&mut self.project);
        let result = steps.into_iter().enumerate().try_for_each(|(i, step)| {
            failed = i;
            let command = step(tx.project())?;
            labels.push(command.label());
            tx.next_command();
            run(command, &mut tx)
        });
        match result {
            Ok(()) => {
                let changes = tx.finish();
                if !changes.is_empty() {
                    let label = match &labels[..] {
                        [one] => one.clone(),
                        _ => format!("{} (and {} more)", labels[0], labels.len() - 1),
                    };
                    self.history.push(label, changes.clone());
                }
                Ok(Batch { changes, labels })
            }
            Err(error) => {
                tx.rollback();
                Err(BatchError { index: failed, error })
            }
        }
    }

    /// Run `f` in a transaction: its changes become an undo step (merged into the open
    /// `group`), or are rolled back when it fails.
    fn transact(
        &mut self,
        label: String,
        group: Option<u64>,
        f: impl FnOnce(&mut Transaction) -> Result<(), CommandError>,
    ) -> Result<ChangeSet, CommandError> {
        let mut tx = Transaction::new(&mut self.project);
        match f(&mut tx) {
            Ok(()) => {
                let changes = tx.finish();
                if !changes.is_empty() {
                    self.history.push_grouped(label, changes.clone(), group);
                }
                Ok(changes)
            }
            Err(e) => {
                tx.rollback();
                Err(e)
            }
        }
    }

    /// Parse a JSON command (as sent by scripts or MCP clients) and execute it.
    pub fn execute_json(&mut self, json: &str) -> Result<ChangeSet, CommandError> {
        let command: Command = serde_json::from_str(json).map_err(|e| CommandError::Invalid(e.to_string()))?;
        self.execute(command)
    }

    pub fn undo(&mut self) -> Option<ChangeSet> {
        let entry = self.history.pop_undo()?;
        let effective = apply_reverse(&mut self.project, &entry.changes);
        self.history.push_redo(entry);
        Some(effective)
    }

    /// Take back the top undo step if it is the open group `group`, without a redo step
    /// (a drag replaying itself from its start).
    pub fn retract(&mut self, group: u64) -> Option<ChangeSet> {
        if self.history.open_group() != Some(group) {
            return None;
        }
        let entry = self.history.pop_undo()?;
        Some(apply_reverse(&mut self.project, &entry.changes))
    }

    pub fn redo(&mut self) -> Option<ChangeSet> {
        let entry = self.history.pop_redo()?;
        let effective = apply_forward(&mut self.project, &entry.changes);
        self.history.push_undo(entry);
        Some(effective)
    }

    pub fn close_group(&mut self) {
        self.history.close_group();
    }

    /// Rename the project's library. Metadata, not an undoable edit (library files take the
    /// name of the file they are saved to).
    pub fn set_library_name(&mut self, name: String) {
        self.project.library.name = name;
    }

    pub fn mark_saved(&mut self) {
        self.history.mark_saved();
    }

    /// See [`History::mark_unsaved`].
    pub fn mark_unsaved(&mut self) {
        self.history.mark_unsaved();
    }

    pub fn is_modified(&self) -> bool {
        self.history.is_modified()
    }
}
