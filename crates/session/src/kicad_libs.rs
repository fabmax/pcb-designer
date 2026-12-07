//! KiCad's symbol and footprint libraries as a source of parts: the folders searched (the
//! user's, the downloaded release's or an installed KiCad's), their catalog (scanned once,
//! in the background when asked without waiting), and the download of KiCad's releases.
//!
//! Not a project's: one for the process, shared by its windows and by agents. GUI-free:
//! a shell that wants to hear of background work finishing gives it a [`Wake`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use kicad::download::{self, DownloadError, Installed, Source};
use kicad::{Catalog, Imported, Request};

use crate::background::{self, Job};

/// Called from background work when there is news (a shell repaints).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A download running in the background.
struct DownloadJob {
    bytes: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
    handle: Job<Result<(Installed, bool), DownloadError>>,
}

/// What is known about newer releases than the downloaded one.
pub enum Remote {
    Idle,
    Failed(String),
    Checking(Job<Result<String, DownloadError>>),
    UpToDate,
    Available(String),
}

pub struct KicadLibraries {
    /// Folders from the settings, searched besides the downloaded or installed libraries.
    folders: Vec<PathBuf>,
    /// Folders given on the command line (not saved).
    extra: Vec<PathBuf>,
    /// Download folder (`None`: downloads unavailable).
    root: Option<PathBuf>,
    /// Without downloaded libraries, use an installed KiCad's (off in tests, so they
    /// don't depend on the machine).
    pub use_installed: bool,
    /// Where releases are downloaded from.
    pub source: Source,
    download: Option<DownloadJob>,
    remote: Remote,
    catalog: Option<Catalog>,
    /// A catalog being scanned in the background, with the folders it scans.
    scanning: Option<(Vec<PathBuf>, Job<Catalog>)>,
    /// Goes up when the catalog is forgotten (folders changed, a download finished): what
    /// was made from it (search results, previews) is out of date.
    generation: u64,
    wake: Wake,
}

impl KicadLibraries {
    pub fn new(extra: Vec<PathBuf>, root: Option<PathBuf>) -> Self {
        KicadLibraries {
            folders: Vec::new(),
            extra,
            root,
            use_installed: true,
            source: Source::default(),
            download: None,
            remote: Remote::Idle,
            catalog: None,
            scanning: None,
            generation: 0,
            wake: Arc::new(|| {}),
        }
    }

    /// Call `wake` from background work when it has news.
    pub fn set_wake(&mut self, wake: Wake) {
        self.wake = wake;
    }

    /// Where libraries are downloaded to.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Where libraries are downloaded to (the settings changed it).
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        if root != self.root {
            self.root = root;
            self.rescan();
        }
    }

    /// The library folders from the settings.
    pub fn set_folders(&mut self, folders: &[PathBuf]) {
        if folders != self.folders {
            self.folders = folders.to_vec();
            self.rescan();
        }
    }

    /// The folders given on the command line.
    pub fn command_line_folders(&self) -> &[PathBuf] {
        &self.extra
    }

    /// Every folder searched: the added ones, then the downloaded libraries, or else an
    /// installed KiCad's.
    pub fn paths(&self) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = self.folders.iter().chain(&self.extra).cloned().collect();
        match self.installed() {
            Some(i) => paths.extend(i.paths()),
            None if self.use_installed => paths.extend(download::library_paths(None)),
            None => {}
        }
        paths
    }

    /// Goes up when the catalog is forgotten: compare to drop what was made from it.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Scan the folders again (their files changed).
    pub fn rescan(&mut self) {
        self.catalog = None;
        self.generation += 1;
    }

    /// The catalog, scanned now if it wasn't (a background scan of the same folders is
    /// waited for rather than repeated).
    pub fn catalog(&mut self) -> &mut Catalog {
        let paths = self.paths();
        if self.catalog.is_none()
            && let Some((scanned, job)) = self.scanning.take()
            && let Ok(c) = job.join()
            && scanned == paths
        {
            self.catalog = Some(c);
        }
        self.catalog.get_or_insert_with(|| Catalog::scan(&paths))
    }

    /// The catalog without waiting: `None` while it is scanned in the background (the
    /// first call starts the scan; ask again later).
    pub fn try_catalog(&mut self) -> Option<&Catalog> {
        while self.catalog.is_none() {
            let paths = self.paths();
            match self.scanning.take() {
                Some((scanned, job)) if job.is_finished() => {
                    // Other folders (the settings changed meanwhile): scanned again.
                    if let Ok(c) = job.join()
                        && scanned == paths
                    {
                        self.catalog = Some(c);
                    }
                }
                Some(running) => {
                    self.scanning = Some(running);
                    return None;
                }
                None => {
                    let (scan, wake) = (paths.clone(), self.wake.clone());
                    let job = background::spawn(move || {
                        let c = Catalog::scan(&scan);
                        wake();
                        c
                    });
                    self.scanning = Some((paths, job));
                    return None;
                }
            }
        }
        self.catalog.as_ref()
    }

    /// The catalog if it is scanned already.
    pub fn scanned(&self) -> Option<&Catalog> {
        self.catalog.as_ref()
    }

    /// Search the catalog; also returns the symbol and footprint counts.
    pub fn search(&mut self, query: &str, footprints: bool, limit: usize) -> (Vec<String>, usize, usize) {
        let c = self.catalog();
        let r = if footprints { c.search_footprints(query, limit) } else { c.search_symbols(query, limit) };
        (r, c.symbol_count(), c.footprint_count())
    }

    /// Suggested footprints of a symbol.
    pub fn suggested(&mut self, symbol: &str) -> Result<Vec<String>, String> {
        let c = self.catalog();
        let sym = c.load_symbol(symbol).map_err(|e| e.to_string())?;
        Ok(kicad::import::suggested_footprints(c, &sym))
    }

    /// Run an import request against the catalog.
    pub fn import(&mut self, req: &Request) -> Imported {
        kicad::import(self.catalog(), req)
    }

    /// The downloaded release, if there is one.
    pub fn installed(&self) -> Option<Installed> {
        self.root.as_deref().and_then(download::installed)
    }

    /// Start downloading in the background (`version`: that release; else the newest
    /// unless one is downloaded already and not `update`). A download going on is joined.
    /// [`poll`](Self::poll) hands the result out. `Err`: there is no folder to download to.
    pub fn start_download(&mut self, update: bool, version: Option<String>) -> Result<(), String> {
        let root = self.root.clone().ok_or("no configuration folder to download KiCad libraries to")?;
        if self.download.is_some() {
            return Ok(());
        }
        let bytes = Arc::new(AtomicU64::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (b, c, wake, source) = (bytes.clone(), cancel.clone(), self.wake.clone(), self.source.clone());
        let handle = background::spawn(move || {
            let mut progress = |n| {
                b.store(n, Ordering::Relaxed);
                wake();
                !c.load(Ordering::Relaxed)
            };
            let r = download::ensure(&root, update, version.as_deref(), &source, &mut progress);
            wake();
            r
        });
        self.remote = Remote::Idle;
        self.download = Some(DownloadJob { bytes, cancel, handle });
        Ok(())
    }

    /// Download now and wait for it (a host without a frame to come back on).
    pub fn download_now(&mut self, update: bool) -> Result<(Installed, bool), String> {
        let root = self.root.clone().ok_or("no folder to download KiCad libraries to")?;
        let result = download::ensure(&root, update, None, &self.source, &mut |_| true).map_err(|e| e.to_string());
        if result.is_ok() {
            self.rescan();
        }
        result
    }

    /// The bytes downloaded so far, while a download is going on.
    pub fn downloading(&self) -> Option<u64> {
        self.download.as_ref().map(|j| j.bytes.load(Ordering::Relaxed))
    }

    /// Stop the download going on (it ends as [`DownloadError::Cancelled`]).
    pub fn cancel_download(&self) {
        if let Some(job) = &self.download {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }

    /// Ask in the background whether there is a newer release ([`remote`](Self::remote)).
    pub fn check_updates(&mut self) {
        let (wake, source) = (self.wake.clone(), self.source.clone());
        self.remote = Remote::Checking(background::spawn(move || {
            let r = download::latest_version(&source);
            wake();
            r
        }));
    }

    pub fn remote(&self) -> &Remote {
        &self.remote
    }

    /// Collect finished background work (call every frame). Returns a download's result
    /// when it ended: the release and whether it is new, or why not.
    pub fn poll(&mut self) -> Option<Result<(Installed, bool), DownloadError>> {
        let mut finished = None;
        if self.download.as_ref().is_some_and(|j| j.handle.is_finished()) {
            let job = self.download.take().expect("checked above");
            let result = job.handle.join().unwrap_or_else(|_| Err(DownloadError::Http("download crashed".into())));
            match &result {
                Ok(_) => self.rescan(),
                Err(DownloadError::Cancelled) => {}
                Err(e) => self.remote = Remote::Failed(e.to_string()),
            }
            finished = Some(result);
        }
        if let Remote::Checking(h) = &self.remote
            && h.is_finished()
        {
            let Remote::Checking(h) = std::mem::replace(&mut self.remote, Remote::Idle) else { unreachable!() };
            let current = self.installed().map(|i| i.version);
            self.remote = match h.join().unwrap_or_else(|_| Err(DownloadError::Http("check crashed".into()))) {
                Ok(v) if Some(&v) == current.as_ref() => Remote::UpToDate,
                Ok(v) => Remote::Available(v),
                Err(e) => Remote::Failed(e.to_string()),
            };
        }
        finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalog_is_scanned_in_the_background_and_forgotten_on_changes() {
        let woken = Arc::new(AtomicU64::new(0));
        let mut libs = KicadLibraries::new(Vec::new(), None);
        libs.use_installed = false;
        let w = woken.clone();
        libs.set_wake(Arc::new(move || {
            w.fetch_add(1, Ordering::Relaxed);
        }));
        assert!(libs.scanned().is_none());
        // Asked without waiting: scanned in the background, there on a later call.
        let mut tries = 0;
        while libs.try_catalog().is_none() {
            tries += 1;
            assert!(tries < 2000, "the scan never finished");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(woken.load(Ordering::Relaxed) >= 1 || cfg!(target_arch = "wasm32"));
        assert_eq!(libs.search("R", false, 10), (Vec::new(), 0, 0), "no folders, nothing found");
        let generation = libs.generation();
        libs.set_folders(&[PathBuf::from("/nowhere")]);
        assert!(libs.scanned().is_none() && libs.generation() > generation);
        libs.set_folders(&[PathBuf::from("/nowhere")]);
        assert_eq!(libs.generation(), generation + 1, "the same folders again change nothing");
        assert!(libs.start_download(false, None).is_err(), "nowhere to download to");
        assert!(libs.poll().is_none());
    }
}
