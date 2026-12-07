//! The loaded libraries of a session: the built-in one, the project's library files and
//! unsaved ones, kept in line with the project's list of library files
//! (`view::project_libs`). The project's own library is the project document's, not in
//! here.

use std::path::PathBuf;

use view::LibraryDoc;
use view::project_libs::{self, HasLibrary, MissingLibrary};

/// A loaded library. Its key stays for as long as it is loaded: what shells keep their
/// own state by (the app its item tabs).
pub struct Lib {
    pub key: u64,
    pub doc: LibraryDoc,
}

impl HasLibrary for Lib {
    fn library_doc(&self) -> &LibraryDoc {
        &self.doc
    }
}

/// The loaded libraries, in load order. Derefs to them.
pub struct Libraries {
    list: Vec<Lib>,
    /// The project's library files that could not be loaded.
    pub missing: Vec<MissingLibrary>,
    /// The project library list `list` was last synced with (`None`: sync again).
    synced: Option<Vec<PathBuf>>,
    next_key: u64,
}

impl Default for Libraries {
    fn default() -> Self {
        // Key 0 is the project's own library in the shells.
        Libraries { list: Vec::new(), missing: Vec::new(), synced: None, next_key: 1 }
    }
}

impl Libraries {
    pub fn by_key(&self, key: u64) -> Option<&Lib> {
        self.list.iter().find(|l| l.key == key)
    }

    pub fn by_key_mut(&mut self, key: u64) -> Option<&mut Lib> {
        self.list.iter_mut().find(|l| l.key == key)
    }

    /// The loaded library named `name`.
    pub fn by_name(&self, name: &str) -> Option<&Lib> {
        self.list.iter().find(|l| l.doc.name() == name)
    }

    /// The libraries' contents, for looking parts up.
    pub fn contents(&self) -> Vec<&model::Library> {
        self.list.iter().map(|l| l.doc.library()).collect()
    }

    /// Keep a library loaded. Returns its key.
    pub fn add(&mut self, doc: LibraryDoc) -> u64 {
        let key = self.next_key;
        self.next_key += 1;
        self.list.push(Lib { key, doc });
        key
    }

    /// Unload a library (unsaved changes are lost).
    pub fn remove(&mut self, key: u64) -> Option<Lib> {
        let i = self.list.iter().position(|l| l.key == key)?;
        Some(self.list.remove(i))
    }

    /// Sync again on the next [`Libraries::sync`] (a library file was saved or dropped).
    pub fn resync(&mut self) {
        self.synced = None;
    }

    /// Load and unload libraries to match the project's library files `wanted` (see
    /// `view::project_libs::sync`). Returns the libraries it unloaded.
    pub fn sync(&mut self, wanted: &[PathBuf]) -> Vec<Lib> {
        if self.synced.as_deref() == Some(wanted) {
            return Vec::new();
        }
        let mut next = self.next_key;
        let dropped = project_libs::sync(wanted, &mut self.list, &mut self.missing, |doc| {
            next += 1;
            Lib { key: next - 1, doc }
        });
        self.next_key = next;
        self.synced = Some(wanted.to_vec());
        dropped
    }
}

impl std::ops::Deref for Libraries {
    type Target = [Lib];

    fn deref(&self) -> &[Lib] {
        &self.list
    }
}

impl std::ops::DerefMut for Libraries {
    fn deref_mut(&mut self) -> &mut [Lib] {
        &mut self.list
    }
}
