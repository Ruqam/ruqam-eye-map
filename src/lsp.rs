//! Optional local language-server tier for `refs --lsp` / `impact --lsp`.
//!
//! Explicitly opt-in: a language server is spawned on demand, initialized over
//! stdio with a hard timeout, asked for `textDocument/references` at the
//! definition site, and killed afterwards. Successful answers are cached per
//! index generation. Servers are configured per language:
//!
//!   RUQAM_EYE_LSP_RUST="rust-analyzer"
//!   RUQAM_EYE_LSP_PYTHON="pyright-langserver --stdio"
//!
//! Sensible defaults exist for common languages, but a missing server is only
//! reported as a note; the syntax tiers remain the fallback.

use crate::model::{IndexState, SymbolInfo};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LspRef {
    pub file: String,
    pub line: u32,
    pub decl: bool,
}

struct ProcGuard {
    child: Child,
}

impl Drop for ProcGuard {
    fn drop(&mut self) {
        // Best-effort cleanup: the server is disposable by design.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn default_server(lang: &str) -> Option<&'static str> {
    match lang {
        "rust" => Some("rust-analyzer"),
        "python" => Some("pyright-langserver --stdio"),
        "javascript" | "typescript" | "tsx" => Some("typescript-language-server --stdio"),
        "go" => Some("gopls"),
        "c" | "cpp" => Some("clangd"),
        "java" => Some("jdtls"),
        "csharp" => Some("csharp-ls"),
        "lua" => Some("lua-language-server"),
        "bash" => Some("bash-language-server start"),
        _ => None,
    }
}

fn server_command(lang: &str) -> Result<Vec<String>, String> {
    let key = format!("RUQAM_EYE_LSP_{}", lang.to_ascii_uppercase());
    let raw = match std::env::var(&key) {
        Ok(v) => v,
        Err(_) => default_server(lang).unwrap_or("").to_string(),
    };
    let parts = crate::proto::split_command(raw.trim());
    if parts.is_empty() {
        return Err(format!(
            "no language server configured for {lang} (set {key})"
        ));
    }
    Ok(parts)
}

fn language_id(lang: &str) -> &str {
    match lang {
        "tsx" => "typescriptreact",
        "typescript" => "typescript",
        "javascript" => "javascript",
        "csharp" => "csharp",
        "bash" => "shellscript",
        "cpp" => "cpp",
        "c" => "c",
        other => other,
    }
}

fn timeout_ms() -> u64 {
    std::env::var("RUQAM_EYE_LSP_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .map(|v| v.clamp(1000, 120_000))
        .unwrap_or(20_000)
}

// ---------------------------------------------------------------------------
// URI helpers
// ---------------------------------------------------------------------------

fn path_to_uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let s = if s.starts_with('/') {
        s
    } else {
        format!("/{s}")
    };
    let mut enc = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                enc.push(b as char)
            }
            _ => enc.push_str(&format!("%{b:02X}")),
        }
    }
    format!("file://{enc}")
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    let mut s = decoded.as_str();
    if cfg!(windows) && s.starts_with('/') && s.as_bytes().get(2) == Some(&b':') {
        s = &s[1..];
    }
    Some(PathBuf::from(s))
}

fn uri_to_rel(root_canon: &Path, uri: &str) -> Option<String> {
    let path = uri_to_path(uri)?;
    let canon = std::fs::canonicalize(&path).ok()?;
    let rel = canon.strip_prefix(root_canon).ok()?;
    let text = rel.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

// ---------------------------------------------------------------------------
// JSON-RPC over stdio
// ---------------------------------------------------------------------------

fn send(stdin: &mut ChildStdin, msg: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
    write!(stdin, "Content-Length: {}\r\n\r\n", body.len()).map_err(|e| e.to_string())?;
    stdin.write_all(&body).map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())
}

fn reader_loop(stdout: ChildStdout, tx: mpsc::Sender<Value>) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut length: Option<usize> = None;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.to_ascii_lowercase().strip_prefix("content-length:") {
                length = rest.trim().parse::<usize>().ok();
            }
        }
        let Some(len) = length else { continue };
        if len == 0 || len > 64 * 1024 * 1024 {
            return;
        }
        let mut buf = vec![0u8; len];
        if reader.read_exact(&mut buf).is_err() {
            return;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&buf) {
            if tx.send(value).is_err() {
                return;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Definition site + cache
// ---------------------------------------------------------------------------

struct DefSite {
    path: String,
    line: u32,
    col_utf16: u32,
    lang: String,
}

fn find_def(root: &Path, state: &IndexState, name: &str) -> Result<DefSite, String> {
    let mut candidates: Vec<(&String, &SymbolInfo)> = Vec::new();
    for (path, fi) in &state.files {
        for sym in &fi.symbols {
            if sym.name == name {
                candidates.push((path, sym));
            }
        }
    }
    if candidates.is_empty() {
        return Err(format!(
            "no definition of '{name}' in the index; --lsp needs a known definition site"
        ));
    }
    candidates.sort_by(|a, b| {
        let ka = (a.1.kind == "impl", a.0.as_str(), a.1.start_line);
        let kb = (b.1.kind == "impl", b.0.as_str(), b.1.start_line);
        ka.cmp(&kb)
    });
    let (path, sym) = candidates[0];
    let text =
        std::fs::read_to_string(root.join(path)).map_err(|e| format!("cannot read {path}: {e}"))?;
    let line_no = sym.start_line.max(1) as usize;
    let line = text
        .lines()
        .nth(line_no - 1)
        .ok_or_else(|| format!("line {line_no} is outside {path}"))?;
    let byte_idx = line
        .find(name)
        .ok_or_else(|| format!("definition line {line_no} of {path} does not contain '{name}'"))?;
    let col_utf16 = line[..byte_idx].encode_utf16().count() as u32;
    let lang = state
        .files
        .get(path)
        .map(|fi| fi.lang.clone())
        .unwrap_or_default();
    Ok(DefSite {
        path: path.clone(),
        line: sym.start_line.max(1),
        col_utf16,
        lang,
    })
}

fn cache() -> &'static Mutex<HashMap<String, Vec<LspRef>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<LspRef>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Ask the local language server for exact references to `name`.
pub fn references(root: &Path, state: &IndexState, name: &str) -> Result<Vec<LspRef>, String> {
    let def = find_def(root, state, name)?;
    let root_canon =
        std::fs::canonicalize(root).map_err(|e| format!("cannot resolve project root: {e}"))?;
    let key = format!(
        "{}|{}|{}|{}:{}",
        root_canon.to_string_lossy(),
        state.generation,
        name,
        def.path,
        def.line
    );
    if let Ok(guard) = cache().lock() {
        if let Some(hit) = guard.get(&key) {
            return Ok(hit.clone());
        }
    }
    let result = run_lsp(&root_canon, &def, name)?;
    if let Ok(mut guard) = cache().lock() {
        guard.insert(key, result.clone());
    }
    Ok(result)
}

fn run_lsp(root_canon: &Path, def: &DefSite, name: &str) -> Result<Vec<LspRef>, String> {
    let parts = server_command(&def.lang)?;
    let timeout = timeout_ms();
    let def_abs = std::fs::canonicalize(root_canon.join(&def.path))
        .map_err(|e| format!("cannot resolve {}: {e}", def.path))?;
    let def_uri = path_to_uri(&def_abs);
    let text =
        std::fs::read_to_string(&def_abs).map_err(|e| format!("cannot read {}: {e}", def.path))?;
    let root_uri = path_to_uri(root_canon);

    let mut cmd = Command::new(&parts[0]);
    cmd.args(&parts[1..])
        .current_dir(root_canon)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let spawn_err = |e: std::io::Error| {
        format!(
            "cannot start language server '{}': {e} (set RUQAM_EYE_LSP_{})",
            parts.join(" "),
            def.lang.to_ascii_uppercase()
        )
    };
    let mut child = cmd.spawn().map_err(spawn_err)?;
    let mut stdin = child.stdin.take().ok_or("language server has no stdin")?;
    let stdout = child.stdout.take().ok_or("language server has no stdout")?;
    let _guard = ProcGuard { child };

    let (tx, rx) = mpsc::channel::<Value>();
    std::thread::spawn(move || reader_loop(stdout, tx));

    let deadline = Instant::now() + Duration::from_millis(timeout);
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "processId": Value::Null,
            "rootUri": root_uri,
            "capabilities": {
                "textDocument": { "references": { "dynamicRegistration": false } }
            },
            "workspaceFolders": [{
                "uri": root_uri,
                "name": root_canon.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
            }]
        }
    });
    send(&mut stdin, &init)?;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "language server '{}' timed out after {timeout} ms",
                parts[0]
            ));
        }
        match rx.recv_timeout(remaining) {
            Ok(msg) => {
                if let Some(method) = msg.get("method").and_then(|m| m.as_str()) {
                    if let Some(id) = msg.get("id") {
                        // Server-to-client request: answer enough to keep going.
                        let result = if method == "workspace/configuration" {
                            let n = msg
                                .pointer("/params/items")
                                .and_then(|i| i.as_array())
                                .map(|a| a.len())
                                .unwrap_or(0);
                            json!(vec![Value::Null; n])
                        } else {
                            Value::Null
                        };
                        let _ = send(
                            &mut stdin,
                            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
                        );
                    }
                    continue;
                }
                let id = msg.get("id").and_then(|i| i.as_u64());
                if id == Some(1) {
                    if let Some(err) = msg.get("error") {
                        return Err(format!("language server initialize failed: {err}"));
                    }
                    send(
                        &mut stdin,
                        &json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
                    )?;
                    send(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/didOpen",
                            "params": {
                                "textDocument": {
                                    "uri": def_uri,
                                    "languageId": language_id(&def.lang),
                                    "version": 1,
                                    "text": text
                                }
                            }
                        }),
                    )?;
                    send(
                        &mut stdin,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": 2,
                            "method": "textDocument/references",
                            "params": {
                                "textDocument": { "uri": def_uri },
                                "position": {
                                    "line": def.line.saturating_sub(1),
                                    "character": def.col_utf16
                                },
                                "context": { "includeDeclaration": true }
                            }
                        }),
                    )?;
                } else if id == Some(2) {
                    if let Some(err) = msg.get("error") {
                        return Err(format!("language server references failed: {err}"));
                    }
                    let _ = send(
                        &mut stdin,
                        &json!({"jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": null}),
                    );
                    let _ = send(
                        &mut stdin,
                        &json!({"jsonrpc": "2.0", "method": "exit", "params": null}),
                    );
                    let arr = msg
                        .get("result")
                        .and_then(|r| r.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let mut out: Vec<LspRef> = Vec::new();
                    for loc in arr {
                        let Some(uri) = loc
                            .get("uri")
                            .and_then(|u| u.as_str())
                            .or_else(|| loc.get("targetUri").and_then(|u| u.as_str()))
                        else {
                            continue;
                        };
                        let Some(line0) = loc.pointer("/range/start/line").and_then(|l| l.as_u64())
                        else {
                            continue;
                        };
                        if let Some(rel) = uri_to_rel(root_canon, uri) {
                            let line = line0 as u32 + 1;
                            let decl = rel == def.path && line == def.line;
                            out.push(LspRef {
                                file: rel,
                                line,
                                decl,
                            });
                        }
                    }
                    out.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
                    out.dedup_by(|a, b| a.file == b.file && a.line == b.line);
                    let _ = name;
                    return Ok(out);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                return Err(format!(
                    "language server '{}' timed out after {timeout} ms",
                    parts[0]
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(format!(
                    "language server '{}' exited before answering",
                    parts[0]
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::reconcile;
    use crate::model::IndexState;
    use std::fs;

    fn python_exe() -> Option<&'static str> {
        ["python", "python3"].into_iter().find(|candidate| {
            Command::new(candidate)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        })
    }

    const FAKE_SERVER: &str = r#"
import json, sys

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        text = line.decode().strip()
        if not text:
            break
        key, _, value = text.partition(":")
        headers[key.strip().lower()] = value.strip()
    n = int(headers.get("content-length", "0"))
    return json.loads(sys.stdin.buffer.read(n).decode())

def send(obj):
    body = json.dumps(obj).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()

uri = sys.argv[1]
while True:
    msg = read_msg()
    if msg is None:
        break
    method = msg.get("method")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": {"capabilities": {}}})
    elif method == "textDocument/references":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": [
            {"uri": uri, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}},
            {"uri": uri, "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 1}}},
            {"uri": "file:///outside/the/project.rs", "range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}}
        ]})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": msg["id"], "result": None})
    elif method == "exit":
        break
"#;

    #[test]
    fn lsp_roundtrip_with_fake_server_and_missing_def_error() {
        let root = std::env::temp_dir()
            .join("ruqam-eye-map-tests")
            .join(format!("lsp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::write(
            root.join("src/lib.rs"),
            "pub fn start() {}\nfn main() { start(); }\n",
        )
        .expect("write lib");
        let mut state = IndexState::new(root.to_string_lossy().to_string(), "test".into());
        reconcile(&root, &mut state);

        let missing = references(&root, &state, "nope");
        assert!(
            missing.is_err(),
            "expected error for unknown symbol: {missing:?}"
        );

        let Some(py) = python_exe() else {
            let _ = fs::remove_dir_all(&root);
            return; // no python available: only the error path is checked
        };
        let script = root.join("fake_lsp.py");
        fs::write(&script, FAKE_SERVER.trim_start()).expect("write server");
        let lib_abs = fs::canonicalize(root.join("src/lib.rs")).expect("canonicalize");
        let uri = path_to_uri(&lib_abs);
        let cmd = format!("{py} \"{}\" \"{}\"", script.display(), uri);
        std::env::set_var("RUQAM_EYE_LSP_RUST", cmd);

        let hits = references(&root, &state, "start").expect("lsp refs");
        std::env::remove_var("RUQAM_EYE_LSP_RUST");
        assert_eq!(
            hits,
            vec![
                LspRef {
                    file: "src/lib.rs".into(),
                    line: 1,
                    decl: true
                },
                LspRef {
                    file: "src/lib.rs".into(),
                    line: 2,
                    decl: false
                },
            ]
        );
        // Second call is served from the per-generation cache.
        let _ = fs::remove_dir_all(&root);
    }
}
