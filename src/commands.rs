//! Compact command dispatcher shared by the CLI `run` command and the MCP `eye` tool.

use crate::daemon::{canonical_root, ensure_daemon, query_or_start, stop_daemon};
use crate::index::cache_dir;
use crate::proto::parse_command;
use std::path::Path;
use std::time::Duration;

pub const HELP: &str = "ruqam-eye-map commands:
  ensure                     start the watcher and index this project
  map [--budget N]           whole-project map (default 6000 bytes)
  outline <file>             symbols with line ranges
  find <name> [--limit N]    symbol search
  refs <name> [--lsp]        every occurrence of a name, with provenance tiers
  impact <name> [--lsp]      refs grouped by file, with provenance tiers
  slice <file> --symbol <n>  exact source of one symbol
  slice <file> <a>-<b>       exact source range
  file <file> <a>-<b>        source lines
  status                     daemon and index status
  stop                       stop the watcher
  clean                      stop and delete .ruqam-eye-map/
  precision                  what the answers can and cannot prove";

pub const PRECISION: &str = "Precision ladder (ruqam-eye-map v0.2):
  syntax      EXACT       symbol names, kinds and line ranges from tree-sitter grammars (14 languages + markdown)
  refs tiers  LINKED      [decl] definition site; [same-file] definition exists in the same file;
                          [import] file imports the defining module (resolved per language: Python,
                          JS/TS, Rust, Go, C/C++, Java, C#)
  refs tiers  CANDIDATE   [inferred] single definition site but no import link; [ambiguous] several
                          definition files and no import link -- these are name-match only, verify
                          with `slice` before editing
  --lsp       EXACT       opt-in local language server (RUQAM_EYE_LSP_<LANG>, timeout-bounded, cached
                          per generation); unavailable servers fall back to the syntax tiers with a note
  not covered dynamic dispatch, reflection, macros, comments and strings are not resolved
  roadmap     type-directed binding (import resolution is syntax-level), incremental re-parsing,
              binary index, hook adapters beyond Claude Code";

pub fn clean(root: &Path) -> String {
    let _ = stop_daemon(root);
    let cache = cache_dir(root);
    if !cache.exists() {
        return "nothing to clean (no .ruqam-eye-map)".into();
    }
    // The daemon writes its final snapshot just before exiting, and on Unix an
    // unlink succeeds even while a process still has the files open. Wait until
    // its cleanup guard has removed daemon.json, otherwise that last write can
    // recreate the directory right after we delete it.
    let info = crate::index::daemon_json_path(root);
    for _ in 0..100 {
        if !info.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for _ in 0..60 {
        if !cache.exists() {
            return "cache removed".into();
        }
        let _ = std::fs::remove_dir_all(&cache);
        std::thread::sleep(Duration::from_millis(50));
    }
    if cache.exists() {
        format!(
            "could not remove {} (is the daemon still exiting?)",
            cache.display()
        )
    } else {
        "cache removed".into()
    }
}

/// Run one compact command string against `root_in`. Never panics; failures come back as `error: ...`.
pub fn execute_compact(root_in: &Path, exe: &Path, command: &str, json: bool) -> String {
    let cmd = command.trim();
    if cmd.is_empty() {
        return HELP.to_string();
    }
    let head = cmd.split_whitespace().next().unwrap_or("");
    match head {
        "help" | "?" => return HELP.to_string(),
        "precision" => return PRECISION.to_string(),
        "ensure" => {
            let root = match canonical_root(root_in) {
                Ok(r) => r,
                Err(e) => return format!("error: {e}"),
            };
            return match ensure_daemon(&root, exe, true) {
                Ok(t) => t,
                Err(e) => format!("error: {e}"),
            };
        }
        "clean" => {
            let root = match canonical_root(root_in) {
                Ok(r) => r,
                Err(e) => return format!("error: {e}"),
            };
            return clean(&root);
        }
        "stop" => {
            let root = match canonical_root(root_in) {
                Ok(r) => r,
                Err(e) => return format!("error: {e}"),
            };
            return match stop_daemon(&root) {
                Ok(t) => t,
                Err(e) => format!("error: {e}"),
            };
        }
        _ => {}
    }
    let query = match parse_command(cmd) {
        Ok(q) => q,
        Err(e) => return format!("error: {e}"),
    };
    let root = match canonical_root(root_in) {
        Ok(r) => r,
        Err(e) => return format!("error: {e}"),
    };
    match query_or_start(&root, exe, &query, json) {
        Ok(t) => t,
        Err(e) => format!("error: {e}"),
    }
}
