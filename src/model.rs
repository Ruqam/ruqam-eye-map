//! Data model persisted in `.ruqam-eye-map/index.json` and served by the daemon.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const SCHEMA_VERSION: u32 = 1;
pub const CACHE_DIR: &str = ".ruqam-eye-map";
pub const DAEMON_FILE: &str = "daemon.json";
pub const SNAPSHOT_FILE: &str = "index.json";
pub const LOCK_FILE: &str = "spawn.lock";
pub const LOG_FILE: &str = "daemon.log";

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct SymbolInfo {
    pub name: String,
    pub kind: String,
    pub start_line: u32,
    pub end_line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct FileInfo {
    pub lang: String,
    pub mtime_ms: u64,
    pub size: u64,
    pub lines: u32,
    #[serde(default)]
    pub symbols: Vec<SymbolInfo>,
    #[serde(default)]
    pub imports: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IndexState {
    pub schema: u32,
    pub tool_version: String,
    pub generation: u64,
    pub root: String,
    pub files: BTreeMap<String, FileInfo>,
}

impl IndexState {
    pub fn new(root: String, tool_version: String) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            tool_version,
            generation: 0,
            root,
            files: BTreeMap::new(),
        }
    }

    pub fn symbol_count(&self) -> usize {
        self.files.values().map(|f| f.symbols.len()).sum()
    }
}
