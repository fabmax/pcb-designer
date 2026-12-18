//! What one open project is, without a GUI: between the editing core and the shells (the
//! app's windows, the MCP host without one). It grows by taking over what the shells
//! each held a copy of; see design/session.md.

pub mod background;
#[cfg(not(target_arch = "wasm32"))]
pub mod git;
pub mod imports;
pub mod interactions;
pub mod kicad_libs;
#[cfg(not(target_arch = "wasm32"))]
pub mod lcsc;
pub mod libraries;
pub mod plot_layout;
pub mod sim_runner;

pub use interactions::Interactions;
pub use kicad_libs::KicadLibraries;
pub use libraries::{Lib, Libraries};
pub use sim_runner::SimRunner;

use view::{DocCore, LibraryDoc};

/// One open project: its document and the libraries loaded with it. Nothing in here is
/// per window.
pub struct Session {
    /// The project, as the library document its own library is edited through (its
    /// `path` stays `None`: the project's folder is the document's).
    pub project: LibraryDoc,
    /// The loaded libraries (the built-in one first).
    pub libraries: Libraries,
    /// The simulation runs.
    pub sim: SimRunner,
}

impl Session {
    /// A session of `doc`, with the built-in library and the project's library files
    /// loaded.
    pub fn new(doc: DocCore) -> Self {
        Session::with_builtin(doc, LibraryDoc::builtin())
    }

    /// [`Session::new`] with `builtin` as the built-in library (the app's isn't read-only
    /// as a document: its editors refuse edits and offer to save a copy).
    pub fn with_builtin(doc: DocCore, builtin: LibraryDoc) -> Self {
        let mut session = Session {
            project: LibraryDoc { doc, path: None },
            libraries: Libraries::default(),
            sim: SimRunner::default(),
        };
        session.libraries.add(builtin);
        session.sync_libraries();
        session
    }

    pub fn doc(&self) -> &DocCore {
        &self.project.doc
    }

    pub fn doc_mut(&mut self) -> &mut DocCore {
        &mut self.project.doc
    }

    /// Bring the loaded libraries in line with the project's library files (after opening
    /// a project, adding or removing a library, undo and redo of those). Returns the
    /// libraries it unloaded.
    pub fn sync_libraries(&mut self) -> Vec<Lib> {
        self.libraries.sync(&self.project.doc.project().libraries)
    }

    /// Replace the project (another one was opened): the libraries follow its list.
    pub fn replace_project(&mut self, doc: DocCore) -> Vec<Lib> {
        self.project = LibraryDoc { doc, path: None };
        self.sim.clear();
        self.libraries.resync();
        self.sync_libraries()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_loads_the_builtin_library_and_keeps_keys() {
        let mut s = Session::new(DocCore::new(model::Project::new("p")));
        assert_eq!(s.libraries.len(), 1);
        assert!(s.libraries[0].doc.is_builtin());
        let key = s.libraries.add(LibraryDoc::new(model::Library::new("Mine")));
        assert_ne!(key, s.libraries[0].key);
        assert_eq!(s.libraries.by_name("Mine").map(|l| l.key), Some(key));
        // An unsaved library stays through a sync; unloading it gives it back.
        assert!(s.sync_libraries().is_empty());
        assert_eq!(s.libraries.remove(key).map(|l| l.doc.name().to_string()).as_deref(), Some("Mine"));
        assert_eq!(s.libraries.contents().len(), 1);
    }
}
