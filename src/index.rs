//! Filesystem scanning, incremental reconciliation and cache persistence.

use crate::lang::{detect_lang, parse_source};
use crate::model::{
    FileInfo, IndexState, CACHE_DIR, DAEMON_FILE, LOCK_FILE, LOG_FILE, SCHEMA_VERSION,
    SNAPSHOT_FILE,
};
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

pub const MAX_FILES: usize = 20_000;
pub const MAX_FILE_BYTES: u64 = 1_000_000;

const IGNORED_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "venv",
    "__pycache__",
    ".mypy_cache",
    ".pytest_cache",
    "coverage",
    ".godot",
    "vendor",
    "Pods",
    "DerivedData",
    "obj",
];

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn cache_dir(root: &Path) -> PathBuf {
    root.join(CACHE_DIR)
}

pub fn snapshot_path(root: &Path) -> PathBuf {
    cache_dir(root).join(SNAPSHOT_FILE)
}

pub fn daemon_json_path(root: &Path) -> PathBuf {
    cache_dir(root).join(DAEMON_FILE)
}

pub fn lock_path(root: &Path) -> PathBuf {
    cache_dir(root).join(LOCK_FILE)
}

pub fn log_path(root: &Path) -> PathBuf {
    cache_dir(root).join(LOG_FILE)
}

/// Create `.ruqam-eye-map/` and make git ignore it without touching `.gitignore`.
pub fn ensure_cache_dir(root: &Path) -> io::Result<PathBuf> {
    let dir = cache_dir(root);
    fs::create_dir_all(&dir)?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n")?;
    }
    Ok(dir)
}

fn is_ignored_dir(name: &str) -> bool {
    name.starts_with('.') || IGNORED_DIRS.contains(&name)
}

/// Walk the project and return `(relative_path, absolute_path)` for supported text files.
pub fn scan_supported_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            if entry.file_type().is_dir() {
                let name = entry.file_name().to_string_lossy();
                return !is_ignored_dir(&name);
            }
            true
        });
    for entry in walker.filter_map(|e| e.ok()) {
        if out.len() >= MAX_FILES {
            break;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() || detect_lang(&rel).is_none() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() == 0 || meta.len() > MAX_FILE_BYTES {
            continue;
        }
        out.push((rel, path.to_path_buf()));
    }
    out
}

fn mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_entry(rel: &str, path: &Path, mtime: u64, size: u64) -> Option<FileInfo> {
    let lang = detect_lang(rel)?;
    let bytes = fs::read(path).ok()?;
    if bytes.iter().take(8192).any(|b| *b == 0) {
        return None;
    }
    let src = String::from_utf8_lossy(&bytes);
    let lines = src.lines().count().max(1) as u32;
    let (symbols, imports) = parse_source(lang, &src);
    Some(FileInfo {
        lang: lang.to_string(),
        mtime_ms: mtime,
        size,
        lines,
        symbols,
        imports,
    })
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ReconcileReport {
    pub added: usize,
    pub changed: usize,
    pub removed: usize,
}

impl ReconcileReport {
    pub fn total(&self) -> usize {
        self.added + self.changed + self.removed
    }
}

/// Bring the in-memory state in sync with the disk. Only changed files are re-parsed.
pub fn reconcile(root: &Path, state: &mut IndexState) -> ReconcileReport {
    let mut report = ReconcileReport::default();
    let mut seen: HashSet<String> = HashSet::new();
    for (rel, path) in scan_supported_files(root) {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        let size = meta.len();
        let mtime = mtime_ms(&meta);
        seen.insert(rel.clone());
        let unchanged = state
            .files
            .get(&rel)
            .map(|f| f.mtime_ms == mtime && f.size == size)
            .unwrap_or(false);
        if unchanged {
            continue;
        }
        match parse_entry(&rel, &path, mtime, size) {
            Some(info) => {
                if state.files.contains_key(&rel) {
                    report.changed += 1;
                } else {
                    report.added += 1;
                }
                state.files.insert(rel, info);
            }
            None => {
                // Binary or unreadable file that previously parsed: drop it.
                if state.files.remove(&rel).is_some() {
                    report.removed += 1;
                }
            }
        }
    }
    let stale: Vec<String> = state
        .files
        .keys()
        .filter(|k| !seen.contains(*k))
        .cloned()
        .collect();
    for key in stale {
        state.files.remove(&key);
        report.removed += 1;
    }
    if report.total() > 0 {
        state.generation += 1;
    }
    report
}

/// Load the persistent snapshot, discarding it if the schema no longer matches.
pub fn load_snapshot(root: &Path) -> Option<IndexState> {
    let text = fs::read_to_string(snapshot_path(root)).ok()?;
    let state: IndexState = serde_json::from_str(&text).ok()?;
    if state.schema != SCHEMA_VERSION {
        return None;
    }
    Some(state)
}

/// Atomically write the snapshot: temp file in the same directory, then rename.
pub fn save_snapshot(root: &Path, state: &IndexState) -> Result<()> {
    let dir = ensure_cache_dir(root).context("create cache dir")?;
    let tmp = dir.join(format!("index.json.tmp-{}", std::process::id()));
    let final_path = dir.join(SNAPSHOT_FILE);
    let json = serde_json::to_string(state)?;
    fs::write(&tmp, json)?;
    fs::rename(&tmp, &final_path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("ruqam-eye-map-tests")
            .join(format!("{name}-{}", std::process::id()));
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        fs::create_dir_all(&dir).expect("create temp project");
        dir
    }

    #[test]
    fn ignores_cache_and_heavy_dirs() {
        let root = temp_project("ignore");
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::create_dir_all(root.join("node_modules/pkg")).expect("mkdir");
        fs::create_dir_all(root.join(".ruqam-eye-map")).expect("mkdir");
        fs::write(root.join("src/main.py"), "def main():\n    pass\n").expect("write");
        fs::write(root.join("node_modules/pkg/index.js"), "function x() {}\n").expect("write");
        fs::write(
            root.join(".ruqam-eye-map/hidden.py"),
            "def hidden(): pass\n",
        )
        .expect("write");
        let files = scan_supported_files(&root);
        let rels: Vec<&str> = files.iter().map(|(r, _)| r.as_str()).collect();
        assert_eq!(rels, vec!["src/main.py"]);
    }

    #[test]
    fn reconcile_detects_add_change_delete() {
        let root = temp_project("reconcile");
        fs::write(root.join("a.py"), "def one():\n    pass\n").expect("write");
        let mut state = IndexState::new(root.to_string_lossy().to_string(), "test".into());
        let r1 = reconcile(&root, &mut state);
        assert_eq!(r1.added, 1);
        assert_eq!(state.files.len(), 1);
        assert_eq!(state.generation, 1);

        let r2 = reconcile(&root, &mut state);
        assert_eq!(r2.total(), 0);
        assert_eq!(state.generation, 1);

        // Same size and (on fast filesystems possibly) same mtime: force a change.
        fs::write(
            root.join("a.py"),
            "def two():\n    pass\ndef three():\n    pass\n",
        )
        .expect("write");
        fs::write(root.join("b.rs"), "fn main() {}\n").expect("write");
        let r3 = reconcile(&root, &mut state);
        assert!(r3.added == 1 && r3.changed == 1, "{r3:?}");
        assert_eq!(state.files.len(), 2);
        assert!(state.files["a.py"]
            .symbols
            .iter()
            .any(|s| s.name == "three"));

        fs::remove_file(root.join("a.py")).expect("remove");
        let r4 = reconcile(&root, &mut state);
        assert_eq!(r4.removed, 1);
        assert!(!state.files.contains_key("a.py"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_roundtrip_and_atomic_write() {
        let root = temp_project("snapshot");
        fs::write(root.join("x.ts"), "export function go() {}\n").expect("write");
        let mut state = IndexState::new(root.to_string_lossy().to_string(), "test".into());
        reconcile(&root, &mut state);
        save_snapshot(&root, &state).expect("save");
        let loaded = load_snapshot(&root).expect("load");
        assert_eq!(loaded.generation, state.generation);
        assert_eq!(loaded.files.len(), 1);
        assert!(root.join(CACHE_DIR).join(".gitignore").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
