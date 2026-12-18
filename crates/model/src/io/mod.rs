//! Project folders and library files.
//!
//! A project is a folder of any name, recognised by its `project.pcbproj` (JSON like the
//! others), with one file per part of the document:
//!
//! ```text
//! project.pcbproj name, library files (relative to the folder)
//! library.json    embedded copies of used parts, symbols and footprints
//! schematic.json  schematic
//! board.json      board
//! images/         the SVG files of images (listed in project.pcbproj)
//! ```
//!
//! A library is a single `*.pcblib` JSON file. Every file starts with
//! `"format": "pcb-designer/<kind>"` and `"version": N`. Older versions can be upgraded on
//! load by the migrations in [`MIGRATIONS`]: files saved by a released version keep
//! loading (`view/tests/all/saved_files.rs` checks the releases' examples). Files are written with stable field order,
//! integer coordinates, and short scalar arrays (like points) kept on one line, so they
//! diff well in git. Writes go through a temporary file and a rename.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::board::Board;
use crate::image::ImageFile;
use crate::library::Library;
use crate::project::Project;
use crate::schematic::Schematic;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Project,
    Library,
    Schematic,
    Board,
}

impl FileKind {
    pub fn format(self) -> &'static str {
        match self {
            FileKind::Project => "pcb-designer/project",
            FileKind::Library => "pcb-designer/library",
            FileKind::Schematic => "pcb-designer/schematic",
            FileKind::Board => "pcb-designer/board",
        }
    }

    /// Version written by this build.
    pub fn current_version(self) -> u32 {
        match self {
            // 2: pins without numbers (`migrations::pins_without_numbers`).
            // 3: graphics and texts of symbols and footprints have ids (`migrations::element_ids`).
            // 4: switches and potentiometers say so (`migrations::declared_controls`).
            FileKind::Library => 4,
            _ => 1,
        }
    }
}

pub const PROJECT_FILE: &str = "project.pcbproj";
/// The project file's name until 0.4.0: still read, replaced on save.
pub const OLD_PROJECT_FILE: &str = "project.json";
pub const LIBRARY_FILE: &str = "library.json";
pub const SCHEMATIC_FILE: &str = "schematic.json";
pub const BOARD_FILE: &str = "board.json";

/// Upgrades a file of `kind` from version `from` to `from + 1`.
pub struct Migration {
    pub kind: FileKind,
    pub from: u32,
    pub apply: fn(&mut Value) -> Result<(), String>,
}

/// All known migrations, oldest first.
pub const MIGRATIONS: &[Migration] = &[
    Migration { kind: FileKind::Library, from: 1, apply: migrations::pins_without_numbers },
    Migration { kind: FileKind::Library, from: 2, apply: migrations::element_ids },
    Migration { kind: FileKind::Library, from: 3, apply: migrations::declared_controls },
];

mod migrations;

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("{path}: invalid JSON: {source}")]
    Json { path: PathBuf, source: serde_json::Error },
    #[error("{path}: expected format {expected:?}, found {found:?}")]
    Format { path: PathBuf, expected: &'static str, found: String },
    #[error("{path}: version {found} is newer than supported version {supported}")]
    TooNew { path: PathBuf, found: u32, supported: u32 },
    #[error("{path}: cannot upgrade from version {from}: {reason}")]
    Migration { path: PathBuf, from: u32, reason: String },
}

#[derive(Serialize, serde::Deserialize)]
struct ProjectFile {
    name: String,
    /// Library files, relative to the project folder where possible, with `/` separators.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    libraries: Vec<String>,
    /// Images (ids and file names in `images/`) that the schematic or board show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<ImageEntry>,
}

/// An image in `project.pcbproj`: its file is `images/<name>`.
#[derive(Serialize, serde::Deserialize)]
struct ImageEntry {
    id: crate::Id,
    name: String,
}

/// The folder of a project's image files.
pub const IMAGES_DIR: &str = "images";

/// The project file of a project folder: `project.pcbproj`, or an older project's
/// `project.json`. `None` when `dir` holds no project.
pub fn project_file(dir: &Path) -> Option<PathBuf> {
    [PROJECT_FILE, OLD_PROJECT_FILE].into_iter().map(|name| dir.join(name)).find(|path| {
        // A `project.json` counts only when it's ours (not, say, an npm project's).
        crate::fs::is_file(path)
            && (path.ends_with(PROJECT_FILE)
                || crate::fs::read_to_string(path).is_ok_and(|text| is_format(&text, FileKind::Project)))
    })
}

/// Whether `dir` is a project folder.
pub fn is_project_dir(dir: &Path) -> bool {
    project_file(dir).is_some()
}

/// The project folder `path` names: the folder itself, or the folder of its project file
/// (`…/project.pcbproj`, opened from a file manager or the command line).
pub fn project_dir(path: &Path) -> PathBuf {
    match (path.file_name(), path.parent()) {
        (Some(name), Some(parent)) if crate::fs::is_file(path) && name == PROJECT_FILE => parent.to_path_buf(),
        _ => path.to_path_buf(),
    }
}

fn is_format(text: &str, kind: FileKind) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v.get("format").and_then(Value::as_str) == Some(kind.format()))
}

/// Save to the folder `dir`, created if needed. A folder that already holds files of the
/// same names (`board.json`, …) but no project is refused rather than overwritten.
pub fn save_project(project: &Project, dir: impl AsRef<Path>) -> Result<(), FileError> {
    let dir = dir.as_ref();
    if !is_project_dir(dir)
        && let Some(name) = [PROJECT_FILE, LIBRARY_FILE, SCHEMATIC_FILE, BOARD_FILE]
            .into_iter()
            .find(|n| crate::fs::exists(dir.join(n)))
    {
        return Err(FileError::Io {
            path: dir.join(name),
            source: std::io::Error::new(std::io::ErrorKind::AlreadyExists, "exists, and the folder is no project"),
        });
    }
    crate::fs::create_dir_all(dir).map_err(|e| FileError::Io { path: dir.into(), source: e })?;
    let files = project_texts(project, dir)?;
    if files.iter().any(|(name, _)| name.starts_with(IMAGES_DIR)) {
        let folder = dir.join(IMAGES_DIR);
        crate::fs::create_dir_all(&folder).map_err(|e| FileError::Io { path: folder.clone(), source: e })?;
    }
    for (name, text) in &files {
        let path = dir.join(name);
        if name.starts_with(IMAGES_DIR) {
            // Images are written only when they changed (they're never deleted).
            if crate::fs::read_to_string(&path).is_ok_and(|old| old == *text) {
                continue;
            }
            crate::fs::write(&path, text).map_err(|e| FileError::Io { path, source: e })?;
        } else {
            write_text(&path, text)?;
        }
    }
    // An older project's file, now replaced by `project.pcbproj`.
    let old = dir.join(OLD_PROJECT_FILE);
    if crate::fs::read_to_string(&old).is_ok_and(|text| is_format(&text, FileKind::Project)) {
        crate::fs::remove_file(&old).map_err(|e| FileError::Io { path: old, source: e })?;
    }
    Ok(())
}

/// The files [`save_project`] writes into `dir`, by their paths relative to it (with `/`):
/// the project, library, schematic and board files, then the images something shows.
pub fn project_texts(project: &Project, dir: &Path) -> Result<Vec<(String, String)>, FileError> {
    let text = |name: &str, kind, data: &dyn erased::Ser| {
        data.to_text(kind)
            .map(|t| (name.to_string(), t))
            .map_err(|e| FileError::Json { path: dir.join(name), source: e })
    };
    let libraries = project.libraries.iter().map(|p| stored_path(p, dir)).collect();
    let images = used_images(project);
    let entries = images.iter().map(|i| ImageEntry { id: i.id, name: i.name.clone() }).collect();
    let meta = ProjectFile { name: project.name.clone(), libraries, images: entries };
    let mut files = vec![
        text(PROJECT_FILE, FileKind::Project, &meta)?,
        text(LIBRARY_FILE, FileKind::Library, &project.library)?,
        text(SCHEMATIC_FILE, FileKind::Schematic, &project.schematic)?,
        text(BOARD_FILE, FileKind::Board, &project.board)?,
    ];
    files.extend(images.into_iter().filter(|i| !i.svg.is_empty()).map(|i| (format!("{IMAGES_DIR}/{}", i.name), i.svg)));
    Ok(files)
}

/// Serializing the four kinds of file through one closure.
mod erased {
    use super::{FileKind, to_file_string};

    pub trait Ser {
        fn to_text(&self, kind: FileKind) -> Result<String, serde_json::Error>;
    }

    impl<T: serde::Serialize> Ser for T {
        fn to_text(&self, kind: FileKind) -> Result<String, serde_json::Error> {
            to_file_string(kind, self)
        }
    }
}

/// Load the project folder `dir` (or the folder of a `project.pcbproj` it names).
pub fn load_project(dir: impl AsRef<Path>) -> Result<Project, FileError> {
    let dir = &project_dir(dir.as_ref());
    let read = |name: &str| {
        let path = dir.join(name);
        crate::fs::read_to_string(&path).map_err(|e| FileError::Io { path, source: e })
    };
    let project_file = project_file(dir).ok_or_else(|| FileError::Io {
        path: dir.clone(),
        source: std::io::Error::new(std::io::ErrorKind::NotFound, "not a project folder (no project.pcbproj)"),
    })?;
    let files = ProjectFiles {
        project: &crate::fs::read_to_string(&project_file)
            .map_err(|e| FileError::Io { path: project_file, source: e })?,
        library: &read(LIBRARY_FILE)?,
        schematic: &read(SCHEMATIC_FILE)?,
        board: &read(BOARD_FILE)?,
    };
    let mut project = project_from_files(&files, dir)?;
    // A missing or unreadable image file leaves the image empty: it shows as an error
    // where it's placed, and the rest of the project still opens.
    for image in project.images.iter_mut() {
        image.svg = crate::fs::read_to_string(dir.join(IMAGES_DIR).join(&image.name)).unwrap_or_default();
    }
    Ok(project)
}

/// The project's images that something shows, in stored order. Images nothing shows any
/// more (their last copy deleted) are kept in memory for undo, but not saved.
fn used_images(project: &Project) -> Vec<ImageFile> {
    let used: std::collections::HashSet<_> = (project.board.images.iter().map(|i| i.image))
        .chain(project.schematic.images.iter().map(|i| i.image))
        .collect();
    project.images.iter().filter(|i| used.contains(&i.id)).cloned().collect()
}

/// The texts of a project folder's files (for projects embedded in the binary, such as
/// the examples).
#[derive(Clone, Copy, Debug)]
pub struct ProjectFiles<'a> {
    pub project: &'a str,
    pub library: &'a str,
    pub schematic: &'a str,
    pub board: &'a str,
}

/// Parse a project from its files' texts. `dir` is the folder they stand for: library
/// paths are relative to it, and errors name files in it.
pub fn project_from_files(files: &ProjectFiles, dir: &Path) -> Result<Project, FileError> {
    let meta: ProjectFile = from_file_str(files.project, FileKind::Project, MIGRATIONS, &dir.join(PROJECT_FILE))?;
    Ok(Project {
        name: meta.name,
        library: from_file_str(files.library, FileKind::Library, MIGRATIONS, &dir.join(LIBRARY_FILE))?,
        schematic: from_file_str::<Schematic>(
            files.schematic,
            FileKind::Schematic,
            MIGRATIONS,
            &dir.join(SCHEMATIC_FILE),
        )?,
        board: from_file_str::<Board>(files.board, FileKind::Board, MIGRATIONS, &dir.join(BOARD_FILE))?,
        libraries: meta.libraries.iter().map(|p| normalize(&absolute(dir).join(p))).collect(),
        images: meta.images.into_iter().map(|i| ImageFile { id: i.id, name: i.name, svg: String::new() }).collect(),
    })
}

/// `path` as written to `project.pcbproj`: relative to `dir` with `/` separators, or
/// absolute when there is no relative path (another drive on Windows).
pub fn stored_path(path: &Path, dir: &Path) -> String {
    let path = normalize(&absolute(path));
    let dir = normalize(&absolute(dir));
    match relative_path(&path, &dir) {
        Some(rel) => rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
        None => path.to_string_lossy().into_owned(),
    }
}

/// `path` relative to `base` (both absolute and normalized), if they share a root.
fn relative_path(path: &Path, base: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut p = path.components().peekable();
    let mut b = base.components().peekable();
    // Same prefix (drive) and root, else no relative path exists.
    while let (Some(x @ (Component::Prefix(_) | Component::RootDir)), Some(y)) = (p.peek(), b.peek()) {
        if x != y {
            return None;
        }
        p.next();
        b.next();
    }
    while let (Some(x), Some(y)) = (p.peek(), b.peek()) {
        if x != y {
            break;
        }
        p.next();
        b.next();
    }
    let mut out: PathBuf = b.map(|_| Component::ParentDir).collect();
    out.extend(p);
    Some(out)
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Resolve `.` and `..` without touching the file system (the file may not exist).
pub fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c);
                }
            }
            c => out.push(c),
        }
    }
    out
}

pub fn save_library(library: &Library, path: impl AsRef<Path>) -> Result<(), FileError> {
    write_file(path.as_ref(), FileKind::Library, library)
}

pub fn load_library(path: impl AsRef<Path>) -> Result<Library, FileError> {
    read_file(path.as_ref(), FileKind::Library, MIGRATIONS)
}

/// Serialize `data` with the file header into the stable text format.
pub fn to_file_string<T: Serialize>(kind: FileKind, data: &T) -> Result<String, serde_json::Error> {
    let mut map = Map::new();
    map.insert("format".into(), Value::from(kind.format()));
    map.insert("version".into(), Value::from(kind.current_version()));
    match serde_json::to_value(data)? {
        Value::Object(fields) => map.extend(fields),
        other => {
            map.insert("data".into(), other);
        }
    }
    let mut out = String::new();
    write_value(&mut out, &Value::Object(map), 0);
    out.push('\n');
    Ok(out)
}

/// Parse a file's text: check header, apply migrations, deserialize.
pub fn from_file_str<T: DeserializeOwned>(
    text: &str,
    kind: FileKind,
    migrations: &[Migration],
    path: &Path,
) -> Result<T, FileError> {
    let value = upgrade(text, kind, migrations, path)?;
    serde_json::from_value(value).map_err(|e| FileError::Json { path: path.into(), source: e })
}

/// A file's JSON in the current version: checked against `kind`, migrated, without its
/// `format` and `version` fields.
pub fn upgrade(text: &str, kind: FileKind, migrations: &[Migration], path: &Path) -> Result<Value, FileError> {
    let json_err = |e| FileError::Json { path: path.into(), source: e };
    let mut value: Value = serde_json::from_str(text).map_err(json_err)?;
    let obj = value.as_object_mut().ok_or_else(|| FileError::Format {
        path: path.into(),
        expected: kind.format(),
        found: "non-object".into(),
    })?;
    let format = obj.remove("format").and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
    if format != kind.format() {
        return Err(FileError::Format { path: path.into(), expected: kind.format(), found: format });
    }
    let mut version = obj.remove("version").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let target = kind.current_version();
    if version > target {
        return Err(FileError::TooNew { path: path.into(), found: version, supported: target });
    }
    while version < target {
        let m = migrations.iter().find(|m| m.kind == kind && m.from == version).ok_or_else(|| {
            FileError::Migration { path: path.into(), from: version, reason: "no migration available".into() }
        })?;
        (m.apply)(&mut value).map_err(|reason| FileError::Migration { path: path.into(), from: version, reason })?;
        version += 1;
    }
    Ok(value)
}

fn write_file<T: Serialize>(path: &Path, kind: FileKind, data: &T) -> Result<(), FileError> {
    let text = to_file_string(kind, data).map_err(|e| FileError::Json { path: path.into(), source: e })?;
    write_text(path, &text)
}

/// Writes `text` to a temporary file first, then renames it: a crash leaves the old file.
fn write_text(path: &Path, text: &str) -> Result<(), FileError> {
    let tmp = path.with_extension("json.tmp");
    let io_err = |e| FileError::Io { path: path.into(), source: e };
    crate::fs::write(&tmp, text).map_err(io_err)?;
    crate::fs::rename(&tmp, path).map_err(io_err)
}

fn read_file<T: DeserializeOwned>(path: &Path, kind: FileKind, migrations: &[Migration]) -> Result<T, FileError> {
    let text = crate::fs::read_to_string(path).map_err(|e| FileError::Io { path: path.into(), source: e })?;
    from_file_str(&text, kind, migrations, path)
}

/// Pretty printer: objects one field per line, arrays of scalars inline.
fn write_value(out: &mut String, v: &Value, indent: usize) {
    const STEP: usize = 2;
    match v {
        Value::Object(map) if map.is_empty() => out.push_str("{}"),
        Value::Object(map) => {
            out.push_str("{\n");
            for (i, (k, val)) in map.iter().enumerate() {
                pad(out, indent + STEP);
                out.push_str(&Value::String(k.clone()).to_string());
                out.push_str(": ");
                write_value(out, val, indent + STEP);
                if i + 1 < map.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            pad(out, indent);
            out.push('}');
        }
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Array(items) if items.iter().all(|i| !i.is_object() && !i.is_array()) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                let _ = write!(out, "{item}");
            }
            out.push(']');
        }
        Value::Array(items) => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                pad(out, indent + STEP);
                write_value(out, item, indent + STEP);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            pad(out, indent);
            out.push(']');
        }
        scalar => {
            let _ = write!(out, "{scalar}");
        }
    }
}

fn pad(out: &mut String, n: usize) {
    out.extend(std::iter::repeat_n(' ', n));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin;

    #[test]
    fn library_paths_are_stored_relative_to_the_project() {
        let dir = Path::new("/work/boards/amp");
        assert_eq!(stored_path(Path::new("/work/boards/amp/parts.pcblib"), dir), "parts.pcblib");
        assert_eq!(stored_path(Path::new("/work/libs/mine.pcblib"), dir), "../../libs/mine.pcblib");
        assert_eq!(stored_path(Path::new("/work/libs/./x/../mine.pcblib"), dir), "../../libs/mine.pcblib");
        assert_eq!(normalize(&dir.join("../../libs/mine.pcblib")), Path::new("/work/libs/mine.pcblib"));
    }

    #[test]
    fn project_library_list_round_trips() {
        let tmp = std::env::temp_dir().join(format!("pcbio-{}", crate::Id::new()));
        let dir = tmp.join("boards/amp");
        let mut p = Project::new("amp");
        p.libraries = vec![tmp.join("libs/mine.pcblib"), dir.join("local.pcblib")];
        save_project(&p, &dir).unwrap();
        let text = std::fs::read_to_string(dir.join(PROJECT_FILE)).unwrap();
        assert!(text.contains(r#""libraries": ["../../libs/mine.pcblib", "local.pcblib"]"#), "{text}");
        // Moving the project together with its libraries keeps the references valid.
        let moved = std::env::temp_dir().join(format!("pcbio-{}", crate::Id::new()));
        std::fs::rename(&tmp, &moved).unwrap();
        let loaded = load_project(moved.join("boards/amp")).unwrap();
        assert_eq!(loaded.libraries, vec![moved.join("libs/mine.pcblib"), moved.join("boards/amp/local.pcblib")]);
        std::fs::remove_dir_all(&moved).unwrap();
    }

    #[test]
    fn images_are_saved_in_their_folder() {
        use crate::image::{BoardImage, ImageFile, Placement, SchImage};
        let dir = std::env::temp_dir().join(format!("pcbio-{}", crate::Id::new()));
        let mut p = Project::new("img");
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'/>";
        let (logo, unused) = (crate::Id::new(), crate::Id::new());
        p.images.insert(ImageFile { id: logo, name: "logo.svg".into(), svg: svg.into() });
        p.images.insert(ImageFile { id: unused, name: "unused.svg".into(), svg: svg.into() });
        let at = Placement {
            pos: crate::Point::ZERO,
            size: crate::Size { w: 1, h: 1 },
            rotation: crate::Angle::ZERO,
            mirror: false,
            invert: false,
        };
        let layer = crate::LayerId::TOP_SILK;
        p.board.images.insert(BoardImage { id: crate::Id::new(), image: logo, layer, at });
        let sheet = p.schematic.root_sheet().unwrap();
        p.schematic.images.insert(SchImage { id: crate::Id::new(), image: logo, sheet, at });
        assert!(p.validate().is_empty(), "{:?}", p.validate());
        save_project(&p, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("images/logo.svg")).unwrap(), svg);
        assert!(!dir.join("images/unused.svg").exists(), "only images in use are saved");
        let loaded = load_project(&dir).unwrap();
        assert_eq!(loaded.images.len(), 1);
        assert_eq!(loaded.images.get(logo).unwrap().svg, svg);
        assert_eq!(loaded.board, p.board);
        assert_eq!(loaded.schematic, p.schematic);
        // A missing file leaves the image empty; the project still opens.
        std::fs::remove_file(dir.join("images/logo.svg")).unwrap();
        assert_eq!(load_project(&dir).unwrap().images.get(logo).unwrap().svg, "");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn projects_are_folders_recognised_by_their_project_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("My Board");
        assert!(!is_project_dir(&dir));
        save_project(&Project::new("b"), &dir).unwrap();
        assert!(is_project_dir(&dir));
        assert_eq!(project_dir(&dir.join(PROJECT_FILE)), dir);
        assert_eq!(project_dir(&dir), dir);
        assert_eq!(load_project(dir.join(PROJECT_FILE)).unwrap().name, "b");
        // A folder without one isn't a project, and isn't overwritten by a save.
        let other = tmp.path().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("project.json"), r#"{"name": "an npm package"}"#).unwrap();
        assert!(!is_project_dir(&other));
        assert!(load_project(&other).is_err());
        std::fs::write(other.join(BOARD_FILE), "{}").unwrap();
        assert!(save_project(&Project::new("b"), &other).is_err());
        assert_eq!(std::fs::read_to_string(other.join(BOARD_FILE)).unwrap(), "{}");
    }

    #[test]
    fn an_older_project_file_is_read_and_replaced_on_save() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("old.pcbproj");
        save_project(&Project::new("old"), &dir).unwrap();
        std::fs::rename(dir.join(PROJECT_FILE), dir.join(OLD_PROJECT_FILE)).unwrap();
        assert!(is_project_dir(&dir));
        let p = load_project(&dir).unwrap();
        assert_eq!(p.name, "old");
        save_project(&p, &dir).unwrap();
        assert!(dir.join(PROJECT_FILE).is_file());
        assert!(!dir.join(OLD_PROJECT_FILE).exists());
    }

    #[test]
    fn pretty_printer_keeps_points_inline() {
        let v = serde_json::json!({"a": [1, 2], "b": [{"x": [3, 4]}], "c": {}});
        let mut s = String::new();
        write_value(&mut s, &v, 0);
        assert_eq!(s, "{\n  \"a\": [1, 2],\n  \"b\": [\n    {\n      \"x\": [3, 4]\n    }\n  ],\n  \"c\": {}\n}");
        // Output is valid JSON with the same content.
        assert_eq!(serde_json::from_str::<Value>(&s).unwrap(), v);
    }

    #[test]
    fn library_file_roundtrip_is_stable() {
        let lib = builtin::builtin_library();
        let text = to_file_string(FileKind::Library, &lib).unwrap();
        let back: Library = from_file_str(&text, FileKind::Library, MIGRATIONS, Path::new("lib")).unwrap();
        assert_eq!(back, lib);
        // Saving again produces identical bytes.
        assert_eq!(to_file_string(FileKind::Library, &back).unwrap(), text);
    }

    #[test]
    fn rejects_wrong_format_and_newer_version() {
        let p = Path::new("x");
        let wrong = r#"{"format": "pcb-designer/board", "version": 1}"#;
        assert!(matches!(
            from_file_str::<Library>(wrong, FileKind::Library, MIGRATIONS, p),
            Err(FileError::Format { .. })
        ));
        let newer = r#"{"format": "pcb-designer/library", "version": 99}"#;
        assert!(matches!(
            from_file_str::<Library>(newer, FileKind::Library, MIGRATIONS, p),
            Err(FileError::TooNew { .. })
        ));
    }

    #[test]
    fn migrations_run_in_order() {
        // A version-0 library used "title" instead of "name".
        fn rename_title(v: &mut Value) -> Result<(), String> {
            let obj = v.as_object_mut().ok_or("not an object")?;
            let title = obj.remove("title").ok_or("missing title")?;
            obj.insert("name".into(), title);
            Ok(())
        }
        let mut migrations = vec![Migration { kind: FileKind::Library, from: 0, apply: rename_title }];
        migrations.extend(MIGRATIONS.iter().map(|m| Migration { kind: m.kind, from: m.from, apply: m.apply }));
        let old = r#"{"format": "pcb-designer/library", "version": 0, "title": "Old lib"}"#;
        let lib: Library = from_file_str(old, FileKind::Library, &migrations, Path::new("old")).unwrap();
        assert_eq!(lib.name, "Old lib");
        // Without the migration the file cannot be loaded.
        assert!(matches!(
            from_file_str::<Library>(old, FileKind::Library, &[], Path::new("old")),
            Err(FileError::Migration { .. })
        ));
    }
}
