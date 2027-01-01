//! Backspace while drawing: taking back what a tool's own click added.

use editor_core::{ChangeSet, Command, CommandError, DocCore};

/// Run `command` as an undo step of its own; returns that step's serial too, for
/// [`take_back`] (`None`: nothing changed).
pub fn execute(doc: &mut DocCore, command: Command) -> Result<(ChangeSet, Option<u64>), CommandError> {
    let before = doc.editor().history().top_serial();
    let changes = doc.execute(command)?;
    Ok((changes, added(doc, before)))
}

/// The top undo step, if it's another one than `before`.
pub fn added(doc: &DocCore, before: Option<u64>) -> Option<u64> {
    doc.editor().history().top_serial().filter(|&s| Some(s) != before)
}

/// Undo the step `serial` of a tool's click. False when there is nothing to undo: the
/// click changed nothing, or ⌘Z took it back already. Refused when something else was
/// edited after it (by an agent, say): that is not the tool's to undo.
pub fn take_back(doc: &mut DocCore, serial: Option<u64>) -> Result<bool, String> {
    let Some(serial) = serial else { return Ok(false) };
    doc.drop_route_preview();
    let history = doc.editor().history();
    if history.top_serial() == Some(serial) {
        doc.undo();
        return Ok(true);
    }
    if history.is_done(serial) {
        return Err("Something else was edited since: undo that first".into());
    }
    Ok(false)
}
