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

/// What [`Session::reload`] did besides reading the project.
pub struct Reloaded {
    /// Libraries unloaded: the project no longer lists them.
    pub dropped: Vec<Lib>,
    /// Why libraries failed to load again.
    pub failed: Vec<String>,
}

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

    /// Read the project and the library files `libraries` again (git changed them; their
    /// unsaved edits are lost). Simulation results go. On an error the project stays as it
    /// was; a library that fails to load stays as it was too ([`Reloaded::failed`]).
    pub fn reload(&mut self, libraries: &[std::path::PathBuf]) -> Result<Reloaded, model::io::FileError> {
        self.project.doc.reload()?;
        self.sim.clear();
        let mut failed = Vec::new();
        for lib in self.libraries.iter_mut() {
            if lib.doc.path.as_ref().is_some_and(|p| libraries.contains(p))
                && let Err(e) = lib.doc.reload()
            {
                failed.push(e.to_string());
            }
        }
        self.libraries.resync();
        Ok(Reloaded { dropped: self.sync_libraries(), failed })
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

    #[test]
    fn reload_reads_the_project_and_its_libraries_again() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("p");
        let lib_path = tmp.path().join("mine.pcblib");
        model::io::save_library(&model::Library::new("mine"), &lib_path).unwrap();
        let mut project = view::demo::demo_project();
        project.libraries = vec![lib_path.clone()];
        model::io::save_project(&project, &dir).unwrap();
        let mut s = Session::new(DocCore::open(&dir).unwrap());
        let lib_key = s.libraries.iter().find(|l| l.doc.path.as_ref() == Some(&lib_path)).unwrap().key;

        // An edit, then the files change underneath (as a checkout would).
        let track = s.doc().project().board.tracks.iter().next().unwrap().id;
        s.doc_mut().execute(editor_core::Command::Delete { ids: vec![model::ObjectId::Track(track)] }).unwrap();
        let (revision, instance) = (s.doc().revision, s.doc().instance());
        project.name = "Renamed".into();
        model::io::save_project(&project, &dir).unwrap();
        let mut lib = model::Library::new("mine");
        lib.parts.insert(view::demo::demo_library().parts.iter().next().unwrap().clone());
        model::io::save_library(&lib, &lib_path).unwrap();

        let done = s.reload(std::slice::from_ref(&lib_path)).unwrap();
        assert!(done.dropped.is_empty() && done.failed.is_empty());
        assert_eq!(s.doc().project().name, "Renamed");
        assert!(s.doc().project().board.tracks.contains(track), "the edit went with the history");
        assert!(!s.doc().is_modified() && s.doc().editor().history().undo_label().is_none());
        assert!(s.doc().revision > revision && s.doc().instance() != instance, "followers start over");
        assert_eq!(s.libraries.by_key(lib_key).map(|l| l.doc.library().parts.len()), Some(1), "same key");

        // A broken file leaves the project as it was.
        std::fs::write(dir.join(model::io::BOARD_FILE), "{").unwrap();
        assert!(s.reload(&[]).is_err());
        assert_eq!(s.doc().project().name, "Renamed");
    }
}
