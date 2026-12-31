//! Model Context Protocol server (stdio transport, newline-delimited JSON-RPC 2.0).
//!
//! Exposes a single tool, `eye`, which takes a compact command string. On startup
//! the server starts indexing the project in the background, so the eye is live
//! before the agent's first message.

use crate::commands::{execute_compact, HELP, PRECISION};
use crate::daemon::{canonical_root, ensure_daemon};
use crate::index::cache_dir;
use crate::proto::TOOL_VERSION;
use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

const TOOL_DESCRIPTION: &str = "Project eye: a live map of this project, kept fresh by a background watcher. One call replaces blind exploration.\n\nCommands:\n  map [--budget N]            whole-project map (layout, languages, symbols, build commands)\n  outline <file>              symbols with line ranges\n  find <name> [--limit N]     symbol search\n  refs <name> [--lsp]         every occurrence of a name with provenance tiers\n  impact <name> [--lsp]       refs grouped by file with provenance tiers\n  slice <file> --symbol <n>   exact source of one symbol\n  slice <file> <a>-<b>        exact source range\n  file <file> <a>-<b>         source lines\n  status                      daemon and index status\n  ensure                      start the watcher (idempotent)\n  precision                   what answers can and cannot prove\n\nStart with \"map\".";

const INSTRUCTIONS: &str = "This project has the ruqam-eye-map `eye` tool. Call eye(\"map\") once before reading files; it returns the project map cheaply. Use eye(\"outline <file>\"), eye(\"find <name>\"), eye(\"slice <file> --symbol <name>\"), eye(\"refs <name>\") or eye(\"impact <name>\") for targeted answers instead of reading whole files. The map is refreshed by a background watcher, so answers are current.";

pub fn marker_path(root: &Path) -> PathBuf {
    cache_dir(root).join("eye.used")
}

pub fn touch_marker(root: &Path) {
    let _ = std::fs::write(marker_path(root), "1");
}

pub fn clear_marker(root: &Path) {
    let _ = std::fs::remove_file(marker_path(root));
}

fn send(out: &mut impl Write, value: &Value) {
    let line = value.to_string();
    let _ = out.write_all(line.as_bytes());
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn respond(out: &mut impl Write, id: Value, result: Value) {
    send(out, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
}

fn respond_error(out: &mut impl Write, id: Value, code: i64, message: &str) {
    send(
        out,
        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    );
}

fn tool_def() -> Value {
    json!({
        "name": "eye",
        "description": TOOL_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "Compact eye command, e.g. \"map\", \"outline src/main.rs\", \"find main\", \"slice src/main.rs --symbol main\", \"refs main\", \"impact main\"."
                }
            },
            "required": ["command"],
            "additionalProperties": false
        }
    })
}

/// Turn a `file://` root URI from an MCP client into a local path.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let mut decoded = rest.replace("%20", " ");
    decoded = decoded.replace("%23", "#");
    #[cfg(windows)]
    {
        // file:///C:/dir -> C:/dir ; file://server/share -> //server/share
        if decoded.starts_with('/') {
            let bytes = decoded.as_bytes();
            if bytes.len() >= 3 && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
                decoded.remove(0);
            }
        }
        decoded = decoded.replace('/', "\\");
    }
    let p = PathBuf::from(decoded);
    if p.is_dir() {
        Some(p)
    } else {
        None
    }
}

/// Serve MCP on stdin/stdout until the client closes the pipe.
pub fn run_mcp(root_in: PathBuf) -> Result<()> {
    let exe = std::env::current_exe()?;
    let mut active_root = canonical_root(&root_in)?;
    clear_marker(&active_root);
    {
        let r = active_root.clone();
        let e = exe.clone();
        std::thread::spawn(move || {
            let _ = ensure_daemon(&r, &e, true);
        });
    }

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut client_supports_roots = false;

    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();

        // Response to our own roots/list request.
        if method.is_empty() {
            if msg.get("id").and_then(|v| v.as_str()) == Some("eye:roots-1") {
                if let Some(roots) = msg
                    .pointer("/result/roots")
                    .and_then(|r| r.as_array())
                    .cloned()
                {
                    let dirs: Vec<PathBuf> = roots
                        .iter()
                        .filter_map(|r| r.get("uri").and_then(|u| u.as_str()))
                        .filter_map(uri_to_path)
                        .collect();
                    if dirs.len() == 1 {
                        if let Ok(new_root) = canonical_root(&dirs[0]) {
                            if new_root != active_root && !new_root.starts_with(&active_root) {
                                active_root = new_root;
                                clear_marker(&active_root);
                                let r = active_root.clone();
                                let e = exe.clone();
                                std::thread::spawn(move || {
                                    let _ = ensure_daemon(&r, &e, true);
                                });
                            }
                        }
                    }
                }
            }
            continue;
        }

        match method {
            "initialize" => {
                client_supports_roots = msg.pointer("/params/capabilities/roots").is_some();
                if let Some(id) = id {
                    let protocol = msg
                        .pointer("/params/protocolVersion")
                        .and_then(|v| v.as_str())
                        .unwrap_or("2025-06-18")
                        .to_string();
                    respond(
                        &mut out,
                        id,
                        json!({
                            "protocolVersion": protocol,
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "ruqam-eye-map", "version": TOOL_VERSION},
                            "instructions": INSTRUCTIONS
                        }),
                    );
                }
            }
            "notifications/initialized" => {
                if client_supports_roots {
                    send(
                        &mut out,
                        &json!({"jsonrpc": "2.0", "id": "eye:roots-1", "method": "roots/list"}),
                    );
                }
            }
            "notifications/cancelled" | "notifications/roots/list_changed" => {}
            "ping" => {
                if let Some(id) = id {
                    respond(&mut out, id, json!({}));
                }
            }
            "tools/list" => {
                if let Some(id) = id {
                    respond(&mut out, id, json!({"tools": [tool_def()]}));
                }
            }
            "tools/call" => {
                let Some(id) = id else { continue };
                let name = msg
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if name != "eye" {
                    respond_error(&mut out, id, -32602, &format!("unknown tool '{name}'"));
                    continue;
                }
                let command = msg
                    .pointer("/params/arguments/command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("map");
                let text = execute_compact(&active_root, &exe, command, false);
                let is_error = text.starts_with("error:");
                touch_marker(&active_root);
                respond(
                    &mut out,
                    id,
                    json!({
                        "content": [{"type": "text", "text": text}],
                        "isError": is_error
                    }),
                );
            }
            "resources/list" => {
                if let Some(id) = id {
                    respond(&mut out, id, json!({"resources": []}));
                }
            }
            "prompts/list" => {
                if let Some(id) = id {
                    respond(&mut out, id, json!({"prompts": []}));
                }
            }
            _ => {
                if let Some(id) = id {
                    respond_error(&mut out, id, -32601, &format!("method not found: {method}"));
                }
            }
        }
    }
    Ok(())
}

/// Text shown by `ruqam-eye-map run help`.
pub fn help_text() -> String {
    format!("{HELP}\n\n{PRECISION}")
}
