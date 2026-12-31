//! Install / remove ruqam-eye-map across agent harnesses.
//!
//! Two things are written per harness:
//! 1. an MCP server entry (`ruqam-eye-map mcp`) so the agent gets the `eye` tool;
//! 2. a marked rule block in the file the harness reads as instructions.
//!
//! Nothing is written until the caller passes `--yes` after printing the plan;
//! every existing file is copied to `<file>.ruqam-eye-map.bak` once. `unsetup`
//! removes only what carries our markers / server name.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

pub const SERVER_NAME: &str = "ruqam-eye-map";
const BLOCK_START: &str = "<!-- ruqam-eye-map:start -->";
const BLOCK_END: &str = "<!-- ruqam-eye-map:end -->";
const TOML_START: &str = "# >>> ruqam-eye-map";
const TOML_END: &str = "# <<< ruqam-eye-map";

pub const RULES_BODY: &str = "## Project eye (ruqam-eye-map)\n\nThe `eye` MCP tool (server `ruqam-eye-map`) maps this project. Call `eye` with `\"map\"` before exploring\nfiles, then `outline <file>`, `find <name>`, `slice <file> --symbol <name>`, `refs <name>` or\n`impact <name>` for a targeted answer. Query the map instead of guessing.\n";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Scope {
    Global,
    Project,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum McpKind {
    None,
    JsonServers,
    OpenCode,
    VsCode,
    CodexToml,
}

pub struct AgentDef {
    pub name: &'static str,
    /// home-relative paths whose presence means the agent is installed
    pub detect: &'static [&'static str],
    pub mcp: McpKind,
    pub mcp_global: &'static str,
    pub mcp_project: &'static str,
    pub rules_global: &'static str,
    pub rules_project: &'static str,
    pub mdc: bool,
}

const AGENTS: &[AgentDef] = &[
    AgentDef {
        name: "claude",
        detect: &[".claude", ".claude.json"],
        mcp: McpKind::JsonServers,
        mcp_global: ".claude.json",
        mcp_project: ".mcp.json",
        rules_global: ".claude/CLAUDE.md",
        rules_project: "CLAUDE.md",
        mdc: false,
    },
    AgentDef {
        name: "codex",
        detect: &[".codex"],
        mcp: McpKind::CodexToml,
        mcp_global: ".codex/config.toml",
        mcp_project: "",
        rules_global: ".codex/AGENTS.md",
        rules_project: "AGENTS.md",
        mdc: false,
    },
    AgentDef {
        name: "opencode",
        detect: &[".config/opencode"],
        mcp: McpKind::OpenCode,
        mcp_global: ".config/opencode/opencode.json",
        mcp_project: "opencode.json",
        rules_global: ".config/opencode/AGENTS.md",
        rules_project: "AGENTS.md",
        mdc: false,
    },
    AgentDef {
        name: "cursor",
        detect: &[".cursor"],
        mcp: McpKind::JsonServers,
        mcp_global: ".cursor/mcp.json",
        mcp_project: ".cursor/mcp.json",
        rules_global: ".cursor/rules/ruqam-eye-map.mdc",
        rules_project: ".cursor/rules/ruqam-eye-map.mdc",
        mdc: true,
    },
    AgentDef {
        name: "gemini",
        detect: &[".gemini"],
        mcp: McpKind::JsonServers,
        mcp_global: ".gemini/settings.json",
        mcp_project: ".gemini/settings.json",
        rules_global: ".gemini/GEMINI.md",
        rules_project: "GEMINI.md",
        mdc: false,
    },
    AgentDef {
        name: "windsurf",
        detect: &[".codeium/windsurf"],
        mcp: McpKind::JsonServers,
        mcp_global: ".codeium/windsurf/mcp_config.json",
        mcp_project: "",
        rules_global: ".codeium/windsurf/memories/global_rules.md",
        rules_project: ".windsurfrules",
        mdc: false,
    },
    AgentDef {
        name: "cline",
        detect: &["$APPDATA/Code/User/globalStorage/saoudrizwan.claude-dev"],
        mcp: McpKind::JsonServers,
        mcp_global: "$APPDATA/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json",
        mcp_project: "",
        rules_global: "Documents/Cline/Rules/ruqam-eye-map.md",
        rules_project: ".clinerules/ruqam-eye-map.md",
        mdc: false,
    },
    AgentDef {
        name: "vscode",
        detect: &["$APPDATA/Code/User"],
        mcp: McpKind::VsCode,
        mcp_global: "$APPDATA/Code/User/mcp.json",
        mcp_project: ".vscode/mcp.json",
        rules_global: "",
        rules_project: ".github/copilot-instructions.md",
        mdc: false,
    },
    AgentDef {
        name: "generic",
        detect: &[],
        mcp: McpKind::None,
        mcp_global: "",
        mcp_project: "",
        rules_global: "",
        rules_project: "AGENTS.md",
        mdc: false,
    },
];

#[derive(Clone, Debug)]
pub enum OpKind {
    Mcp { kind: McpKind },
    Rules { mdc: bool },
    Hook,
}

#[derive(Clone, Debug)]
pub struct Op {
    pub agent: &'static str,
    pub label: &'static str,
    pub path: PathBuf,
    pub detail: String,
    pub kind: OpKind,
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn expand(spec: &str, base: &Path, home: &Path) -> PathBuf {
    if let Some(rest) = spec.strip_prefix("$APPDATA/") {
        let appdata = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"));
        return appdata.join(rest);
    }
    base.join(spec)
}

fn detected(def: &AgentDef, home: &Path) -> bool {
    def.detect.iter().any(|p| expand(p, home, home).exists())
}

/// Build the list of writes `setup` would perform. Pure: nothing is touched.
pub fn plan(
    project: &Path,
    home: &Path,
    scope: Scope,
    agents: Option<&str>,
    all: bool,
    hooks: bool,
) -> Vec<Op> {
    let wanted: Option<Vec<String>> = agents.map(|s| {
        s.split(',')
            .map(|x| x.trim().to_ascii_lowercase())
            .filter(|x| !x.is_empty())
            .collect()
    });
    let mut ops: Vec<Op> = Vec::new();
    let mut claude_selected = false;
    for def in AGENTS {
        let selected = match &wanted {
            Some(list) => list.iter().any(|w| w == def.name),
            None => {
                if all {
                    true
                } else if def.name == "generic" {
                    scope == Scope::Project
                } else {
                    detected(def, home)
                }
            }
        };
        if !selected {
            continue;
        }
        if def.name == "claude" {
            claude_selected = true;
        }
        let (mcp_spec, rules_spec) = match scope {
            Scope::Global => (def.mcp_global, def.rules_global),
            Scope::Project => (def.mcp_project, def.rules_project),
        };
        if def.mcp != McpKind::None && !mcp_spec.is_empty() {
            ops.push(Op {
                agent: def.name,
                label: "mcp  ",
                path: expand(mcp_spec, home, home),
                detail: format!("register MCP server `{SERVER_NAME}` (runs `ruqam-eye-map mcp`)"),
                kind: OpKind::Mcp { kind: def.mcp },
            });
        }
        if !rules_spec.is_empty() {
            let target = match scope {
                Scope::Global => expand(rules_spec, home, home),
                Scope::Project => project.join(rules_spec),
            };
            ops.push(Op {
                agent: def.name,
                label: "rules",
                path: target,
                detail: "write the marked eye rule block (idempotent; replaces our own block)"
                    .into(),
                kind: OpKind::Rules { mdc: def.mdc },
            });
        }
    }
    if hooks && claude_selected {
        ops.push(Op {
            agent: "claude",
            label: "hook ",
            path: expand(".claude/settings.json", home, home),
            detail: "register PreToolUse guard for Read/Grep/Glob (fail-open, RUQAM_EYE_GUARD=0 disables)".into(),
            kind: OpKind::Hook,
        });
    }
    // Deduplicate identical targets (e.g. codex + generic both naming AGENTS.md).
    let mut seen: Vec<(PathBuf, &'static str)> = Vec::new();
    ops.retain(|op| {
        let key = (op.path.clone(), op.label);
        if seen.contains(&key) {
            false
        } else {
            seen.push(key);
            true
        }
    });
    ops
}

// ---------------------------------------------------------------------------
// generic file helpers
// ---------------------------------------------------------------------------

fn backup(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_file() {
            let bak = PathBuf::from(format!("{}.ruqam-eye-map.bak", path.display()));
            if !bak.exists() {
                let _ = fs::copy(path, &bak);
            }
        }
    }
}

fn write_text(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    backup(path);
    fs::write(path, text).with_context(|| format!("write {}", path.display()))
}

fn marked_span(text: &str, start: &str, end: &str) -> Option<(usize, usize)> {
    let s = text.find(start)?;
    let e_rel = text[s..].find(end)?;
    Some((s, s + e_rel + end.len()))
}

fn replace_or_append_block(text: &str, block: &str, start: &str, end: &str) -> String {
    if let Some((s, e)) = marked_span(text, start, end) {
        return format!("{}{}{}", &text[..s], block, &text[e..]);
    }
    if text.trim().is_empty() {
        format!("{block}\n")
    } else {
        format!("{}\n\n{block}\n", text.trim_end())
    }
}

fn strip_block(text: &str, start: &str, end: &str) -> Option<String> {
    let (s, e) = marked_span(text, start, end)?;
    let before = text[..s].trim_end();
    let after = text[e..].trim_start_matches(['\r', '\n']);
    let mut out = String::new();
    if !before.is_empty() {
        out.push_str(before);
        if !after.is_empty() {
            out.push_str("\n\n");
        }
    }
    out.push_str(after);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}

fn read_json_object(path: &Path) -> Result<Value> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        anyhow::anyhow!(
            "{} is not plain JSON ({e}); add the ruqam-eye-map entry by hand (see docs/agents.md)",
            path.display()
        )
    })?;
    if !value.is_object() {
        bail!("{} does not contain a JSON object", path.display());
    }
    Ok(value)
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    write_text(path, &text)
}

// ---------------------------------------------------------------------------
// MCP config
// ---------------------------------------------------------------------------

fn install_mcp(path: &Path, kind: McpKind, exe: &str) -> Result<String> {
    if kind == McpKind::CodexToml {
        let text = fs::read_to_string(path).unwrap_or_default();
        let block = format!(
            "{TOML_START}\n[mcp_servers.{SERVER_NAME}]\ncommand = {exe:?}\nargs = [\"mcp\"]\n{TOML_END}"
        );
        let next = replace_or_append_block(&text, &block, TOML_START, TOML_END);
        write_text(path, &next)?;
        return Ok("MCP server registered (TOML)".into());
    }
    let mut root = read_json_object(path)?;
    let entry = match kind {
        McpKind::JsonServers => json!({"command": exe, "args": ["mcp"]}),
        McpKind::OpenCode => json!({"type": "local", "command": [exe, "mcp"], "enabled": true}),
        McpKind::VsCode => json!({"type": "stdio", "command": exe, "args": ["mcp"]}),
        _ => bail!("unsupported MCP config kind"),
    };
    let key = match kind {
        McpKind::OpenCode => "mcp",
        McpKind::VsCode => "servers",
        _ => "mcpServers",
    };
    let obj = root.as_object_mut().expect("object checked");
    let group = obj
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Default::default()));
    let Some(group_obj) = group.as_object_mut() else {
        bail!(
            "`{key}` in {} is not an object; add the server entry by hand",
            path.display()
        );
    };
    group_obj.insert(SERVER_NAME.to_string(), entry);
    write_json(path, &root)?;
    Ok(format!("MCP server registered under `{key}`"))
}

fn remove_mcp(path: &Path, kind: McpKind) -> Result<String> {
    if !path.exists() {
        return Ok("not present".into());
    }
    if kind == McpKind::CodexToml {
        let text = fs::read_to_string(path)?;
        return match strip_block(&text, TOML_START, TOML_END) {
            Some(next) => {
                write_text(path, &next)?;
                Ok("MCP server removed (TOML)".into())
            }
            None => Ok("not present".into()),
        };
    }
    let mut root = read_json_object(path)?;
    let key = match kind {
        McpKind::OpenCode => "mcp",
        McpKind::VsCode => "servers",
        _ => "mcpServers",
    };
    let removed = root
        .get_mut(key)
        .and_then(|g| g.as_object_mut())
        .and_then(|g| g.remove(SERVER_NAME))
        .is_some();
    if removed {
        write_json(path, &root)?;
        Ok("MCP server removed".into())
    } else {
        Ok("not present".into())
    }
}

// ---------------------------------------------------------------------------
// rules files
// ---------------------------------------------------------------------------

fn install_rules(path: &Path, body: &str, mdc: bool) -> Result<String> {
    let mut text = fs::read_to_string(path).unwrap_or_default();
    if mdc && !text.starts_with("---") {
        let front =
            "---\ndescription: ruqam-eye-map project eye\nglobs: \nalwaysApply: true\n---\n\n";
        text = format!("{front}{text}");
    }
    let block = format!("{BLOCK_START}\n{}\n{BLOCK_END}", body.trim_end());
    let next = replace_or_append_block(&text, &block, BLOCK_START, BLOCK_END);
    write_text(path, &next)?;
    Ok("rules block written".into())
}

fn remove_rules(path: &Path) -> Result<String> {
    if !path.exists() {
        return Ok("not present".into());
    }
    let text = fs::read_to_string(path)?;
    let Some(next) = strip_block(&text, BLOCK_START, BLOCK_END) else {
        return Ok("not present".into());
    };
    // If nothing but frontmatter is left, remove the file we effectively own.
    let rest = match next.strip_prefix("---") {
        Some(after) => match after.find("\n---") {
            Some(i) => after[i + 4..].trim().to_string(),
            None => next.trim().to_string(),
        },
        None => next.trim().to_string(),
    };
    if rest.is_empty() {
        backup(path);
        fs::remove_file(path).with_context(|| format!("remove {}", path.display()))?;
        Ok("rules block removed (file deleted: it held nothing else)".into())
    } else {
        write_text(path, &next)?;
        Ok("rules block removed".into())
    }
}

// ---------------------------------------------------------------------------
// Claude Code guard hook
// ---------------------------------------------------------------------------

fn is_our_hook(entry: &Value) -> bool {
    let s = entry.to_string();
    s.contains("hook guard") && s.contains("ruqam-eye-map")
}

fn install_hook(path: &Path, exe: &str) -> Result<String> {
    let mut root = read_json_object(path)?;
    let obj = root.as_object_mut().expect("object checked");
    let hooks = obj.entry("hooks".to_string()).or_insert_with(|| json!({}));
    let Some(hooks_obj) = hooks.as_object_mut() else {
        bail!("`hooks` in {} is not an object", path.display());
    };
    let pre = hooks_obj
        .entry("PreToolUse".to_string())
        .or_insert_with(|| json!([]));
    let Some(arr) = pre.as_array_mut() else {
        bail!("`hooks.PreToolUse` in {} is not an array", path.display());
    };
    if arr.iter().any(is_our_hook) {
        return Ok("guard hook already registered".into());
    }
    arr.push(json!({
        "matcher": "Read|Grep|Glob|LS|NotebookRead",
        "hooks": [{
            "type": "command",
            "command": format!("\"{exe}\" hook guard"),
            "timeout": 5
        }]
    }));
    write_json(path, &root)?;
    Ok("guard hook registered".into())
}

fn remove_hook(path: &Path) -> Result<String> {
    if !path.exists() {
        return Ok("not present".into());
    }
    let mut root = read_json_object(path)?;
    let mut changed = false;
    if let Some(arr) = root
        .pointer_mut("/hooks/PreToolUse")
        .and_then(|v| v.as_array_mut())
    {
        let before = arr.len();
        arr.retain(|e| !is_our_hook(e));
        changed = arr.len() != before;
    }
    if changed {
        write_json(path, &root)?;
        Ok("guard hook removed".into())
    } else {
        Ok("not present".into())
    }
}

// ---------------------------------------------------------------------------
// apply / remove
// ---------------------------------------------------------------------------

pub type OpResult = (PathBuf, std::result::Result<String, String>);

pub fn apply(ops: &[Op], exe: &Path) -> Vec<OpResult> {
    let exe_s = exe.to_string_lossy().to_string();
    ops.iter()
        .map(|op| {
            let res = match &op.kind {
                OpKind::Mcp { kind } => install_mcp(&op.path, *kind, &exe_s),
                OpKind::Rules { mdc } => install_rules(&op.path, RULES_BODY, *mdc),
                OpKind::Hook => install_hook(&op.path, &exe_s),
            };
            let res = res.map_err(|e| format!("{e:#}"));
            (op.path.clone(), res)
        })
        .collect()
}

pub fn remove(ops: &[Op]) -> Vec<OpResult> {
    ops.iter()
        .map(|op| {
            let res = match &op.kind {
                OpKind::Mcp { kind } => remove_mcp(&op.path, *kind),
                OpKind::Rules { .. } => remove_rules(&op.path),
                OpKind::Hook => remove_hook(&op.path),
            };
            let res = res.map_err(|e| format!("{e:#}"));
            (op.path.clone(), res)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir()
            .join("ruqam-eye-map-tests")
            .join(format!("setup-{name}-{}", std::process::id()));
        if base.exists() {
            let _ = fs::remove_dir_all(&base);
        }
        let home = base.join("home");
        let project = base.join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        (home, project)
    }

    #[test]
    fn setup_is_idempotent_and_unsetup_restores() {
        let (home, project) = temp_home("roundtrip");
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::write(home.join(".claude.json"), "{\"theme\":\"dark\"}\n").unwrap();
        fs::write(
            home.join(".claude/CLAUDE.md"),
            "# Personal notes\n\nKeep me.\n",
        )
        .unwrap();
        let exe = Path::new("C:/tools/ruqam-eye-map.exe");

        let ops = plan(&project, &home, Scope::Global, Some("claude"), false, true);
        assert!(
            ops.len() >= 3,
            "expected mcp + rules + hook, got {}",
            ops.len()
        );
        // Dry planning writes nothing.
        assert!(!fs::read_to_string(home.join(".claude.json"))
            .unwrap()
            .contains("mcpServers"));

        let results = apply(&ops, exe);
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        let cfg: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(cfg["theme"], "dark");
        assert_eq!(
            cfg["mcpServers"][SERVER_NAME]["command"],
            "C:/tools/ruqam-eye-map.exe"
        );
        assert_eq!(cfg["mcpServers"][SERVER_NAME]["args"][0], "mcp");
        let rules = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
        assert!(rules.contains("Keep me."));
        assert_eq!(rules.matches(BLOCK_START).count(), 1);
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);
        assert!(home.join(".claude.json.ruqam-eye-map.bak").exists());

        // Second apply does not duplicate anything.
        let results = apply(&ops, exe);
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        let rules = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
        assert_eq!(rules.matches(BLOCK_START).count(), 1);
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert_eq!(settings["hooks"]["PreToolUse"].as_array().unwrap().len(), 1);

        // Remove everything we added; user data stays.
        let results = remove(&ops);
        assert!(results.iter().all(|(_, r)| r.is_ok()), "{results:?}");
        let cfg: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(cfg["theme"], "dark");
        assert!(cfg["mcpServers"].get(SERVER_NAME).is_none());
        let rules = fs::read_to_string(home.join(".claude/CLAUDE.md")).unwrap();
        assert!(rules.contains("Keep me."));
        assert!(!rules.contains(BLOCK_START));
        let settings: Value =
            serde_json::from_str(&fs::read_to_string(home.join(".claude/settings.json")).unwrap())
                .unwrap();
        assert!(settings["hooks"]["PreToolUse"]
            .as_array()
            .unwrap()
            .is_empty());
        let _ = fs::remove_dir_all(home.parent().unwrap());
    }

    #[test]
    fn codex_toml_opencode_cursor_and_vscode_shapes() {
        let (home, project) = temp_home("shapes");
        fs::write(home.join("x"), "").unwrap();
        let exe = "C:\\tools\\ruqam-eye-map.exe";

        // Codex TOML
        let toml_path = home.join(".codex/config.toml");
        install_mcp(&toml_path, McpKind::CodexToml, exe).unwrap();
        install_mcp(&toml_path, McpKind::CodexToml, exe).unwrap();
        let toml = fs::read_to_string(&toml_path).unwrap();
        assert_eq!(toml.matches("[mcp_servers.ruqam-eye-map]").count(), 1);
        assert!(
            toml.contains("command = \"C:\\\\tools\\\\ruqam-eye-map.exe\""),
            "{toml}"
        );
        remove_mcp(&toml_path, McpKind::CodexToml).unwrap();
        assert!(fs::read_to_string(&toml_path).unwrap().trim().is_empty());

        // OpenCode JSON
        let oc = project.join("opencode.json");
        fs::write(&oc, "{\n  \"theme\": \"x\"\n}\n").unwrap();
        install_mcp(&oc, McpKind::OpenCode, exe).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&oc).unwrap()).unwrap();
        assert_eq!(v["theme"], "x");
        assert_eq!(v["mcp"][SERVER_NAME]["type"], "local");
        assert_eq!(v["mcp"][SERVER_NAME]["command"][1], "mcp");
        remove_mcp(&oc, McpKind::OpenCode).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&oc).unwrap()).unwrap();
        assert!(v["mcp"].get(SERVER_NAME).is_none());

        // VS Code JSON
        let vs = project.join(".vscode/mcp.json");
        install_mcp(&vs, McpKind::VsCode, exe).unwrap();
        let v: Value = serde_json::from_str(&fs::read_to_string(&vs).unwrap()).unwrap();
        assert_eq!(v["servers"][SERVER_NAME]["type"], "stdio");
        assert_eq!(v["servers"][SERVER_NAME]["args"][0], "mcp");

        // Cursor .mdc gets frontmatter once and the file is removed when emptied.
        let mdc = project.join(".cursor/rules/ruqam-eye-map.mdc");
        install_rules(&mdc, RULES_BODY, true).unwrap();
        install_rules(&mdc, RULES_BODY, true).unwrap();
        let text = fs::read_to_string(&mdc).unwrap();
        assert!(text.starts_with("---\n"));
        assert_eq!(text.matches("alwaysApply: true").count(), 1);
        assert_eq!(text.matches(BLOCK_START).count(), 1);
        remove_rules(&mdc).unwrap();
        assert!(!mdc.exists());

        // A rules file with other content survives removal.
        let agents = project.join("AGENTS.md");
        fs::write(&agents, "# Team rules\n\n- be kind\n").unwrap();
        install_rules(&agents, RULES_BODY, false).unwrap();
        remove_rules(&agents).unwrap();
        let text = fs::read_to_string(&agents).unwrap();
        assert!(text.contains("be kind"));
        assert!(!text.contains("ruqam-eye-map"));
        let _ = fs::remove_dir_all(home.parent().unwrap());
    }

    #[test]
    fn plan_detects_installed_agents_and_project_scope_dedupes() {
        let (home, project) = temp_home("plan");
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::create_dir_all(home.join(".cursor")).unwrap();
        let ops = plan(&project, &home, Scope::Global, None, false, false);
        let agents: Vec<&str> = ops.iter().map(|o| o.agent).collect();
        assert!(agents.contains(&"codex"));
        assert!(agents.contains(&"cursor"));
        assert!(!agents.contains(&"claude"));
        assert!(!agents.contains(&"generic"));

        let ops = plan(&project, &home, Scope::Project, None, false, false);
        let agents_md = ops
            .iter()
            .filter(|o| o.path == project.join("AGENTS.md"))
            .count();
        assert_eq!(agents_md, 1, "AGENTS.md must be planned once: {ops:?}");
        let _ = fs::remove_dir_all(home.parent().unwrap());
    }
}
