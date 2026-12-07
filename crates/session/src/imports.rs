//! Bringing imported parts (KiCad's, LCSC's) into a session's libraries.

use model::{Footprint, Library, Part, Symbol};
use view::LibraryDoc;

use crate::Session;

impl Session {
    /// Put imported objects into a loaded library: `target` (by key) if it is loaded,
    /// else a new, unsaved one named `new_name` (with a number when the name is taken).
    /// Objects with the ids of ones there replace them. Returns the library's key and how
    /// many were added and replaced.
    pub fn import_into(
        &mut self,
        target: Option<u64>,
        new_name: &str,
        symbols: &[Symbol],
        footprints: &[Footprint],
        parts: &[Part],
    ) -> Result<(u64, usize, usize), String> {
        if symbols.is_empty() && footprints.is_empty() {
            return Err("nothing to import".into());
        }
        let key = match target.filter(|k| self.libraries.by_key(*k).is_some()) {
            Some(k) => k,
            None => {
                let name = std::iter::once(new_name.to_string())
                    .chain((2..).map(|i| format!("{new_name} {i}")))
                    .find(|n| self.libraries.by_name(n).is_none())
                    .expect("a free name");
                let mut lib = LibraryDoc::new(Library::new(name));
                lib.doc.mark_saved();
                self.libraries.add(lib)
            }
        };
        let lib = &mut self.libraries.by_key_mut(key).expect("found or added above").doc;
        let (added, replaced) = lib.upsert(symbols.to_vec(), footprints.to_vec(), parts.to_vec())?;
        Ok((key, added, replaced))
    }
}

/// Fetch LCSC parts through `cache` and convert them; parts that can't be fetched are
/// errors.
#[cfg(not(target_arch = "wasm32"))]
pub fn lcsc_fetch(client: &easyeda::api::Client, cache: &easyeda::cache::Cache, codes: &[String]) -> easyeda::Imported {
    let mut fetched = Vec::new();
    let mut errors = Vec::new();
    for code in codes {
        match cache.fetch(client, code) {
            Ok(f) => fetched.push(f),
            Err(e) => errors.push(format!("{code}: {e}")),
        }
    }
    let mut imported = easyeda::import(&fetched);
    errors.append(&mut imported.errors);
    imported.errors = errors;
    imported
}

#[cfg(test)]
mod tests {
    use super::*;
    use view::Document;

    #[test]
    fn imports_go_into_the_named_library_or_a_new_one() {
        let mut s = Session::new(Document::new(model::Project::new("p")));
        let lib = model::builtin::builtin_library();
        let symbol = lib.symbols.iter().next().unwrap().clone();
        assert!(s.import_into(None, "KiCad import", &[], &[], &[]).is_err());
        let (key, added, replaced) =
            s.import_into(None, "KiCad import", std::slice::from_ref(&symbol), &[], &[]).unwrap();
        assert_eq!((added, replaced), (1, 0));
        assert_eq!(s.libraries.by_key(key).unwrap().doc.name(), "KiCad import");
        // Again into the same library: replaced; without a target: a second library.
        assert_eq!(
            s.import_into(Some(key), "KiCad import", std::slice::from_ref(&symbol), &[], &[]).unwrap(),
            (key, 0, 1)
        );
        let (other, ..) = s.import_into(None, "KiCad import", &[symbol], &[], &[]).unwrap();
        assert_eq!(s.libraries.by_key(other).unwrap().doc.name(), "KiCad import 2");
    }
}
