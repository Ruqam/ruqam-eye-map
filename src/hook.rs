//! Pre-tool guard: a fail-open nudge that makes an agent call the `eye` tool
//! before it starts reading files.
//!
//! Wired into Claude Code as a `PreToolUse` hook (`ruqam-eye-map hook guard`).
//! Exit code 2 blocks the tool call and shows stderr to the model. After two
//! blocked attempts in one session the guard steps aside, and it stays silent
//! for projects that never started the eye.

use crate::index::cache_dir;
use crate::mcp::marker_path;
use std::fs;
use std::path::PathBuf;

const GUARDED_TOOLS: &[&str] = &["Read", "Grep", "Glob", "LS", "NotebookRead"];

pub fn guard(agent: &str) -> i32 {
    if std::env::var("RUQAM_EYE_GUARD")
        .map(|v| v == "0")
        .unwrap_or(false)
    {
        return 0;
    }
    let mut input = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut input);
    let v: serde_json::Value = serde_json::from_str(&input).unwrap_or(serde_json::Value::Null);
    let tool = v.get("tool_name").and_then(|t| t.as_str()).unwrap_or("");
    if !GUARDED_TOOLS.contains(&tool) {
        return 0;
    }
    let cwd = v
        .get("cwd")
        .and_then(|c| c.as_str())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    if !cache_dir(&cwd).is_dir() {
        return 0;
    }
    if marker_path(&cwd).exists() {
        return 0;
    }
    let sid = v
        .get("session_id")
        .and_then(|s| s.as_str())
        .unwrap_or("nosession");
    let sid: String = sid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(64)
        .collect();
    let dir = std::env::temp_dir().join("ruqam-eye-map");
    let count_file = dir.join(format!("guard-{agent}-{sid}.count"));
    let n = fs::read_to_string(&count_file)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .unwrap_or(0);
    if n >= 2 {
        return 0;
    }
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(&count_file, (n + 1).to_string());
    eprintln!(
        "ruqam-eye-map guard: before reading files, call the `eye` MCP tool with command \"map\" (one cheap call maps the whole project: outline, find, slice, refs, impact). Then retry this tool."
    );
    2
}
