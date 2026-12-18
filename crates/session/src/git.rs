//! The project and its libraries in git: which repositories they're in, and their changed
//! files as items (Schematic, PCB, a library …), what the Git panel lists and commits.
//! [`scan`] runs git, so it runs off the frame.

use std::path::{Path, PathBuf};

use vcs::{Change, Git, Repo, Status};

/// A part of the project, a file or folder of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    Schematic,
    Board,
    Library,
    Settings,
    Images,
    Gerber,
    Assembly,
    /// Other files of the output folder (the schematic PDF).
    Outputs,
}

impl Part {
    pub const ALL: [Part; 8] = [
        Part::Schematic,
        Part::Board,
        Part::Library,
        Part::Settings,
        Part::Images,
        Part::Gerber,
        Part::Assembly,
        Part::Outputs,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Part::Schematic => "Schematic",
            Part::Board => "PCB",
            Part::Library => "Project Library",
            Part::Settings => "Project settings",
            Part::Images => "Images",
            Part::Gerber => "Gerber",
            Part::Assembly => "Assembly",
            Part::Outputs => "Outputs",
        }
    }

    /// The part a project file belongs to, by its path relative to the project folder.
    pub fn of(rel: &str) -> Option<Part> {
        let in_dir = |dir: &str| rel.strip_prefix(dir).is_some_and(|r| r.starts_with('/'));
        Some(match rel {
            model::io::SCHEMATIC_FILE => Part::Schematic,
            model::io::BOARD_FILE => Part::Board,
            model::io::LIBRARY_FILE => Part::Library,
            model::io::PROJECT_FILE | model::io::OLD_PROJECT_FILE => Part::Settings,
            _ if in_dir(model::io::IMAGES_DIR) => Part::Images,
            _ if in_dir(view::gerber::GERBER_DIR) => Part::Gerber,
            _ if in_dir(view::gerber::ASSEMBLY_DIR) => Part::Assembly,
            _ if in_dir("output") => Part::Outputs,
            _ => return None,
        })
    }
}

/// What an item of the change list stands for.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum What {
    Project(Part),
    /// A library file, by its path.
    Library(PathBuf),
    /// Any other file, by its path in the repository.
    File(String),
}

/// A changed item: its files' changes, or unsaved edits (or both).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub what: What,
    pub label: String,
    pub changes: Vec<Change>,
    /// The open document has edits that saving writes here.
    pub unsaved: bool,
}

impl Item {
    /// The paths a commit of the item takes.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.changes.iter().flat_map(Change::paths)
    }
}

/// A repository the project or a library is in, with its changes.
#[derive(Clone, Debug)]
pub struct RepoState {
    pub repo: Repo,
    pub status: Status,
    /// Items in the order of [`What`] (the project's parts, libraries, other files).
    pub items: Vec<Item>,
    /// The project folder is in it.
    pub has_project: bool,
    /// The libraries in it (their paths).
    pub libraries: Vec<PathBuf>,
    /// Some remote branch has the last commit (amending means a forced push).
    pub head_pushed: bool,
    pub last_message: Option<String>,
    /// Local branches, then remote ones.
    pub branches: Vec<vcs::Branch>,
    /// The project folder in the repository (`""`: its root).
    project_path: Option<String>,
    /// The libraries' paths in the repository, with their names.
    library_paths: Vec<(String, String)>,
}

impl RepoState {
    /// What a repository path is called in the change list (a merge's files).
    pub fn label(&self, path: &str) -> String {
        if let Some((_, name)) = self.library_paths.iter().find(|(p, _)| p == path) {
            return name.clone();
        }
        let in_project = self.project_path.as_deref().and_then(|p| match p {
            "" => Some(path),
            p => path.strip_prefix(p).and_then(|r| r.strip_prefix('/')),
        });
        match in_project.and_then(Part::of) {
            Some(part) => part.label().to_string(),
            None => path.to_string(),
        }
    }

    /// The folder's name, to tell repositories apart.
    pub fn name(&self) -> String {
        self.repo
            .root()
            .file_name()
            .map_or_else(|| self.repo.root().display().to_string(), |n| n.to_string_lossy().into())
    }
}

/// What [`scan`] looks at: the project folder and the libraries, with what of them has
/// unsaved edits.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub project_dir: Option<PathBuf>,
    /// Project parts saving would change.
    pub unsaved_parts: Vec<Part>,
    pub libraries: Vec<LibraryInput>,
}

#[derive(Clone, Debug)]
pub struct LibraryInput {
    pub path: PathBuf,
    pub name: String,
    pub unsaved: bool,
}

/// The project and libraries in git.
#[derive(Clone, Debug, Default)]
pub struct Scan {
    /// The project's repository first, then the libraries' others.
    pub repos: Vec<RepoState>,
    /// Libraries in no repository.
    pub outside: Vec<PathBuf>,
    /// The project is saved but in no repository.
    pub project_outside: bool,
}

impl Scan {
    pub fn project_repo(&self) -> Option<&RepoState> {
        self.repos.iter().find(|r| r.has_project)
    }
}

/// Finds the repositories of the project and its libraries and sorts their changes into
/// items. Blocks on git.
pub fn scan(git: &Git, input: &Input) -> vcs::Result<Scan> {
    let mut out = Scan::default();
    let mut repos: Vec<Repo> = Vec::new();
    let add = |repo: Repo, repos: &mut Vec<Repo>| match repos.iter().position(|r| r.root() == repo.root()) {
        Some(i) => i,
        None => {
            repos.push(repo);
            repos.len() - 1
        }
    };
    let mut project_repo = None;
    if let Some(dir) = &input.project_dir {
        match git.open(dir)? {
            Some(r) => project_repo = Some(add(r, &mut repos)),
            None => out.project_outside = true,
        }
    }
    let mut lib_repos = Vec::new();
    for lib in &input.libraries {
        match git.open(&lib.path)? {
            Some(r) => lib_repos.push((add(r, &mut repos), lib)),
            None => out.outside.push(lib.path.clone()),
        }
    }
    for (i, repo) in repos.into_iter().enumerate() {
        let status = repo.status()?;
        let libs: Vec<&LibraryInput> = lib_repos.iter().filter(|(r, _)| *r == i).map(|(_, l)| *l).collect();
        let project_dir = if project_repo == Some(i) { input.project_dir.as_deref() } else { None };
        let mut items = sort(&repo, &status.changes, project_dir, &libs);
        if project_dir.is_some() {
            for part in &input.unsaved_parts {
                item_for(&mut items, What::Project(*part), part.label().into()).unsaved = true;
            }
        }
        for lib in libs.iter().filter(|l| l.unsaved) {
            item_for(&mut items, What::Library(lib.path.clone()), lib.name.clone()).unsaved = true;
        }
        items.sort_by(|a, b| a.what.cmp(&b.what));
        out.repos.push(RepoState {
            head_pushed: repo.head_pushed()?,
            last_message: repo.last_message()?,
            branches: repo.branches()?,
            project_path: project_dir.and_then(|d| repo.relative(d)),
            library_paths: libs.iter().filter_map(|l| Some((repo.relative(&l.path)?, l.name.clone()))).collect(),
            status,
            items,
            has_project: project_dir.is_some(),
            libraries: libs.iter().map(|l| l.path.clone()).collect(),
            repo,
        });
    }
    // The project's repository first.
    out.repos.sort_by_key(|r| !r.has_project);
    Ok(out)
}

fn item_for(items: &mut Vec<Item>, what: What, label: String) -> &mut Item {
    match items.iter().position(|i| i.what == what) {
        Some(i) => &mut items[i],
        None => {
            items.push(Item { what, label, changes: Vec::new(), unsaved: false });
            items.last_mut().unwrap()
        }
    }
}

/// A repository's changes as items: the project's parts, libraries, other files.
fn sort(repo: &Repo, changes: &[Change], project_dir: Option<&Path>, libs: &[&LibraryInput]) -> Vec<Item> {
    let project = project_dir.and_then(|d| repo.relative(d));
    let libs: Vec<(Option<String>, &LibraryInput)> = libs.iter().map(|l| (repo.relative(&l.path), *l)).collect();
    let mut items = Vec::new();
    for c in changes {
        let in_project = project.as_deref().and_then(|p| match p {
            "" => Some(c.path.as_str()),
            p => c.path.strip_prefix(p).and_then(|r| r.strip_prefix('/')),
        });
        let (what, label) = if let Some(lib) = libs.iter().find(|(rel, _)| rel.as_deref() == Some(c.path.as_str())) {
            (What::Library(lib.1.path.clone()), lib.1.name.clone())
        } else if let Some(part) = in_project.and_then(Part::of) {
            (What::Project(part), part.label().to_string())
        } else {
            (What::File(c.path.clone()), c.path.clone())
        };
        item_for(&mut items, what, label).changes.push(c.clone());
    }
    items
}

/// The project parts whose files saving `project` into `dir` would change.
pub fn unsaved_parts(project: &model::Project, dir: &Path) -> Vec<Part> {
    let Ok(files) = model::io::project_texts(project, dir) else {
        return Part::ALL.to_vec();
    };
    let mut parts: Vec<Part> = files
        .iter()
        .filter(|(name, text)| model::fs::read_to_string(dir.join(name)).ok().as_ref() != Some(text))
        .filter_map(|(name, _)| Part::of(name))
        .collect();
    parts.dedup();
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use vcs::ChangeKind;

    fn git() -> Git {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        Git::new()
            .with_env("GIT_CONFIG_GLOBAL", null)
            .with_env("GIT_CONFIG_NOSYSTEM", "1")
            .with_env("GIT_AUTHOR_NAME", "Test")
            .with_env("GIT_AUTHOR_EMAIL", "test@example.com")
            .with_env("GIT_COMMITTER_NAME", "Test")
            .with_env("GIT_COMMITTER_EMAIL", "test@example.com")
    }

    fn lib(path: PathBuf, unsaved: bool) -> LibraryInput {
        let name = path.file_stem().unwrap().to_string_lossy().into();
        LibraryInput { path, name, unsaved }
    }

    #[test]
    fn parts_of_the_project_by_file() {
        assert_eq!(Part::of("board.json"), Some(Part::Board));
        assert_eq!(Part::of("project.pcbproj"), Some(Part::Settings));
        assert_eq!(Part::of("images/logo.svg"), Some(Part::Images));
        assert_eq!(Part::of("output/gerber/x.gbr"), Some(Part::Gerber));
        assert_eq!(Part::of("output/assembly/bom.csv"), Some(Part::Assembly));
        assert_eq!(Part::of("output/x-schematic.pdf"), Some(Part::Outputs));
        assert_eq!(Part::of("imagesx/a"), None);
        assert_eq!(Part::of("README.md"), None);
    }

    #[test]
    fn changes_sort_into_items_by_repository() {
        let tmp = tempfile::tempdir().unwrap();
        // The project in a sub-folder of a repository, with a library next to it; another
        // library in a repository of its own, a third in none.
        let top = tmp.path().join("work");
        let dir = top.join("board");
        let mut project = view::demo::demo_project();
        let near = top.join("parts.pcblib");
        let own = tmp.path().join("shared").join("shared.pcblib");
        let loose = tmp.path().join("loose.pcblib");
        model::io::save_project(&project, &dir).unwrap();
        for l in [&near, &own, &loose] {
            std::fs::create_dir_all(l.parent().unwrap()).unwrap();
            std::fs::write(l, "{}").unwrap();
        }
        std::fs::write(top.join("README.md"), "x").unwrap();
        let repo = git().init(&top).unwrap();
        git().init(own.parent().unwrap()).unwrap();

        let input = Input {
            project_dir: Some(dir.clone()),
            unsaved_parts: vec![],
            libraries: vec![lib(near.clone(), false), lib(own.clone(), true), lib(loose.clone(), false)],
        };
        let scan = scan(&git(), &input).unwrap();
        assert!(!scan.project_outside);
        assert_eq!(scan.outside, [loose]);
        assert_eq!(scan.repos.len(), 2);
        let main = scan.project_repo().unwrap();
        assert_eq!(main.libraries, std::slice::from_ref(&near));
        let items: Vec<(&str, bool)> = main.items.iter().map(|i| (i.label.as_str(), i.unsaved)).collect();
        assert_eq!(
            items,
            [
                ("Schematic", false),
                ("PCB", false),
                ("Project Library", false),
                ("Project settings", false),
                ("parts", false),
                ("README.md", false)
            ]
        );
        assert!(main.items[0].changes.iter().all(|c| c.kind == ChangeKind::New));
        assert_eq!(main.items[0].paths().collect::<Vec<_>>(), ["board/schematic.json"]);
        let shared = &scan.repos[1];
        assert_eq!(shared.items.len(), 1);
        assert!(shared.items[0].unsaved && shared.items[0].changes.len() == 1, "new and unsaved");
        assert_eq!(main.label("board/board.json"), "PCB");
        assert_eq!(main.label("parts.pcblib"), "parts");
        assert_eq!(main.label("README.md"), "README.md");

        // Committed, then edited without saving: the PCB is unsaved, not changed.
        let all: Vec<String> = main.items.iter().flat_map(|i| i.paths().map(str::to_string)).collect();
        repo.commit(&all, "First", false).unwrap();
        project.board.tracks = Default::default();
        let input = Input { unsaved_parts: unsaved_parts(&project, &dir), ..input };
        assert_eq!(input.unsaved_parts, [Part::Board]);
        let scan = super::scan(&git(), &input).unwrap();
        let main = scan.project_repo().unwrap();
        assert_eq!(main.items.len(), 1);
        assert!(main.items[0].unsaved && main.items[0].changes.is_empty());
        assert_eq!(main.items[0].what, What::Project(Part::Board));
        assert!(main.status.branch.is_some());
    }

    #[test]
    fn a_saved_project_outside_git_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let input = Input { project_dir: Some(tmp.path().to_path_buf()), ..Default::default() };
        let scan = scan(&git(), &input).unwrap();
        assert!(scan.project_outside && scan.repos.is_empty());
    }
}
