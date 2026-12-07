//! LCSC's parts (through EasyEDA's API) as a source: searches, fetches and conversions,
//! each as a job in the background. Not a project's: one for the process. Desktop only.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use easyeda::api::{Client, PAGE_SIZE, Page};
use easyeda::cache::Cache;
use easyeda::{Fetched, Imported};

use crate::background::{self, Job};

pub struct Lcsc {
    client: Arc<Client>,
    cache: Arc<Cache>,
}

impl Lcsc {
    /// `cache`: the folder fetched parts are kept in.
    pub fn new(client: Client, cache: PathBuf) -> Self {
        Lcsc { client: Arc::new(client), cache: Arc::new(Cache::new(cache)) }
    }

    pub fn cache_dir(&self) -> &Path {
        self.cache.dir()
    }

    /// Keep fetched parts in `dir` (the settings changed).
    pub fn set_cache(&mut self, dir: PathBuf) {
        if self.cache.dir() != dir {
            self.cache = Arc::new(Cache::new(dir));
        }
    }

    /// A page (from 1) of the parts matching `query`.
    pub fn search(&self, query: &str, page: u32) -> Job<Result<Page, String>> {
        let (client, query) = (self.client.clone(), query.to_string());
        background::spawn(move || client.search(&query, page, PAGE_SIZE).map_err(|e| e.to_string()))
    }

    /// [`Lcsc::search`], waiting for the answer (call it off the frame).
    pub fn search_now(&self, query: &str, page: u32) -> Result<Page, String> {
        self.client.search(query, page, PAGE_SIZE).map_err(|e| e.to_string())
    }

    /// How many parts match `query`.
    pub fn count(&self, query: &str) -> Job<Result<usize, String>> {
        let (client, query) = (self.client.clone(), query.to_string());
        background::spawn(move || client.search(&query, 1, 1).map(|p| p.total).map_err(|e| e.to_string()))
    }

    /// One part's data (through the cache), e.g. for a preview.
    pub fn fetch(&self, code: &str) -> Job<Result<Fetched, String>> {
        let (client, cache, code) = (self.client.clone(), self.cache.clone(), code.to_string());
        background::spawn(move || cache.fetch(&client, &code).map_err(|e| e.to_string()))
    }

    /// Parts fetched (through the cache) and converted; those that can't be are errors.
    pub fn import(&self, codes: Vec<String>) -> Job<Imported> {
        let (client, cache) = (self.client.clone(), self.cache.clone());
        background::spawn(move || crate::imports::lcsc_fetch(&client, &cache, &codes))
    }
}
