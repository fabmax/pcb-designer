//! Projects saved by released versions keep loading, and nothing in them is lost: every
//! value of an old file (after its migrations) is still there when the loaded project is
//! saved again. `tests/saved/VERSION/` holds each release's examples, written by
//! `cargo run -p view --example save_examples -- --release VERSION`.
//!
//! A failure here means a format change breaks older files: add a migration
//! (`model::io::MIGRATIONS`, with the kind's `current_version` bumped) instead of
//! changing these files.

use std::path::{Path, PathBuf};

use model::io::{self, FileKind, MIGRATIONS};
use serde_json::Value;

fn saved_projects() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/saved");
    let mut out = Vec::new();
    for version in std::fs::read_dir(&root).unwrap() {
        for project in std::fs::read_dir(version.unwrap().path()).unwrap() {
            out.push(project.unwrap().path());
        }
    }
    out.sort();
    out
}

/// Where `old` has a value `new` lacks or contradicts (objects by key, arrays by index).
fn missing(old: &Value, new: &Value, at: &str) -> Option<String> {
    match (old, new) {
        (Value::Object(o), Value::Object(n)) => o.iter().find_map(|(k, v)| match n.get(k) {
            Some(nv) => missing(v, nv, &format!("{at}.{k}")),
            None => Some(format!("{at}.{k}: {v}")),
        }),
        (Value::Array(o), Value::Array(n)) if o.len() == n.len() => {
            o.iter().zip(n).enumerate().find_map(|(i, (v, nv))| missing(v, nv, &format!("{at}[{i}]")))
        }
        _ if old == new => None,
        _ => Some(format!("{at}: {old} became {new}")),
    }
}

#[test]
fn projects_saved_by_releases_load_without_losing_anything() {
    let projects = saved_projects();
    assert!(!projects.is_empty());
    let out = tempfile::tempdir().unwrap();
    for dir in projects {
        let project = io::load_project(&dir).unwrap_or_else(|e| panic!("{e}"));
        let again = out.path().join(dir.file_name().unwrap());
        io::save_project(&project, &again).unwrap();
        for kind in [FileKind::Project, FileKind::Library, FileKind::Schematic, FileKind::Board] {
            let file = |d: &Path| match kind {
                // `project.json` until 0.4.0.
                FileKind::Project => io::project_file(d).unwrap(),
                FileKind::Library => d.join(io::LIBRARY_FILE),
                FileKind::Schematic => d.join(io::SCHEMATIC_FILE),
                FileKind::Board => d.join(io::BOARD_FILE),
            };
            let read = |d: &Path| {
                let path = file(d);
                io::upgrade(&std::fs::read_to_string(&path).unwrap(), kind, MIGRATIONS, &path).unwrap()
            };
            if let Some(lost) = missing(&read(&dir), &read(&again), "") {
                panic!("{}: {lost}", file(&dir).display());
            }
        }
    }
}

/// The migrations keep embedded parts up to date with their library: an unedited part's
/// content still hashes to the hash stored when it was imported.
#[test]
fn migrated_parts_keep_their_content_hash() {
    for dir in saved_projects() {
        let project = io::load_project(&dir).unwrap_or_else(|e| panic!("{e}"));
        for part in project.library.parts.iter() {
            let Some(source) = &part.source else { continue };
            assert_eq!(
                project.library.content_hash(part.id).as_ref(),
                Some(&source.content_hash),
                "{}: part {}",
                dir.display(),
                part.name
            );
        }
    }
}

/// Graphics and texts got ids in library format 3. A project's copy of a built-in symbol
/// or footprint migrates to the ids the built-in library has now (both derive them from
/// the owner and the place in the list), so the copy doesn't count as changed.
#[test]
fn migrated_elements_get_the_ids_the_builtin_library_has() {
    let builtin = model::builtin::builtin_library();
    let mut compared = 0;
    for dir in saved_projects() {
        let project = io::load_project(&dir).unwrap_or_else(|e| panic!("{e}"));
        for s in project.library.symbols.iter() {
            let Some(b) = builtin.symbols.get(s.id) else { continue };
            if (s.graphics.len(), s.texts.len()) != (b.graphics.len(), b.texts.len()) {
                continue; // The built-in symbol was redrawn since that release.
            }
            assert!(s.graphics.ids().eq(b.graphics.ids()) && s.texts.ids().eq(b.texts.ids()), "{}", s.name);
            compared += 1;
        }
        for f in project.library.footprints.iter() {
            let Some(b) = builtin.footprints.get(f.id) else { continue };
            if (f.graphics.len(), f.texts.len()) != (b.graphics.len(), b.texts.len()) {
                continue;
            }
            assert!(f.graphics.ids().eq(b.graphics.ids()) && f.texts.ids().eq(b.texts.ids()), "{}", f.name);
            compared += 1;
        }
    }
    assert!(compared > 10, "{compared} built-in items compared");
}
