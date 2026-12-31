//! Query rendering: compact, budgeted answers computed from the in-memory index.

use crate::model::{FileInfo, IndexState, SymbolInfo};
use crate::proto::{Query, TOOL_VERSION};
use crate::resolve::{Resolver, Tier};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

fn resolve_rel(state: &IndexState, input: &str) -> Result<String, String> {
    let norm = input.replace('\\', "/");
    let norm = norm.trim_start_matches("./").to_string();
    if state.files.contains_key(&norm) {
        return Ok(norm);
    }
    let suffix = format!("/{norm}");
    let matches: Vec<String> = state
        .files
        .keys()
        .filter(|k| k.ends_with(&suffix))
        .cloned()
        .collect();
    if matches.len() == 1 {
        return Ok(matches[0].clone());
    }
    if matches.len() > 1 {
        let shown: Vec<String> = matches.iter().take(6).cloned().collect();
        return Err(format!("ambiguous file '{input}': {}", shown.join(", ")));
    }
    Err(format!(
        "file not in index: '{input}' (use `map` or `find` to locate it)"
    ))
}

fn read_file_lines(root: &Path, rel: &str) -> Result<Vec<String>, String> {
    let path = root.join(rel);
    let bytes = fs::read(&path).map_err(|e| format!("cannot read {rel}: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .lines()
        .map(|l| l.replace('\t', "    ").trim_end().to_string())
        .collect())
}

fn apply_budget(text: String, budget: usize) -> String {
    if text.len() <= budget {
        return text;
    }
    let mut cut = budget.saturating_sub(140);
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let slice = &text[..cut];
    let end = slice.rfind('\n').unwrap_or(cut);
    format!(
        "{}\n… truncated (budget {budget} bytes; narrow the query with outline/slice/find)",
        &slice[..end]
    )
}

// ---------------------------------------------------------------------------
// map
// ---------------------------------------------------------------------------

struct MapParts {
    root_name: String,
    languages: Vec<(String, usize)>,
    commands: Vec<String>,
    tree: String,
}

#[derive(Default)]
struct TreeNode {
    files: usize,
    syms: usize,
    direct: Vec<(String, Vec<String>)>,
    subs: BTreeMap<String, TreeNode>,
}

fn short_name(name: &str, max: usize) -> String {
    if name.chars().count() <= max {
        name.to_string()
    } else {
        let cut: String = name.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn build_tree(state: &IndexState) -> String {
    let mut root_node = TreeNode::default();
    for (path, fi) in &state.files {
        let segs: Vec<&str> = path.split('/').collect();
        let names: Vec<String> = fi
            .symbols
            .iter()
            .take(5)
            .map(|s| short_name(&s.name, 22))
            .collect();
        if segs.len() == 1 {
            root_node.files += 1;
            root_node.syms += fi.symbols.len();
            root_node.direct.push((segs[0].to_string(), names));
        } else {
            let top = root_node.subs.entry(segs[0].to_string()).or_default();
            top.files += 1;
            top.syms += fi.symbols.len();
            if segs.len() == 2 {
                top.direct.push((segs[1].to_string(), names));
            } else {
                let sub = top.subs.entry(segs[1].to_string()).or_default();
                sub.files += 1;
                sub.syms += fi.symbols.len();
                if segs.len() == 3 {
                    sub.direct.push((segs[2].to_string(), names));
                }
            }
        }
    }

    fn file_line(name: &str, names: &[String], pad: &str) -> String {
        if names.is_empty() {
            format!("{pad}{name} (0)\n")
        } else {
            format!("{pad}{name}: {}\n", names.join(", "))
        }
    }

    let mut out = String::new();
    for (name, names) in &root_node.direct {
        out.push_str(&file_line(name, names, "  "));
    }
    for (top, node) in &root_node.subs {
        out.push_str(&format!(
            "  {top}/ ({} files, {} syms)\n",
            node.files, node.syms
        ));
        for (name, names) in &node.direct {
            out.push_str(&file_line(name, names, "    "));
        }
        for (sub_name, sub) in &node.subs {
            out.push_str(&format!(
                "    {sub_name}/ ({} files, {} syms)\n",
                sub.files, sub.syms
            ));
            for (name, names) in &sub.direct {
                out.push_str(&file_line(name, names, "      "));
            }
        }
    }
    if out.is_empty() {
        out.push_str("  (no supported files found)\n");
    }
    out
}

fn detect_commands(root: &Path) -> Vec<String> {
    let mut cmds: Vec<String> = Vec::new();
    if root.join("Cargo.toml").exists() {
        cmds.push("cargo test".into());
        cmds.push("cargo build".into());
        if root.join("src/main.rs").exists() {
            cmds.push("cargo run".into());
        }
    }
    if root.join("package.json").exists() {
        if let Ok(text) = fs::read_to_string(root.join("package.json")) {
            if let Ok(value) = serde_json::from_str::<Value>(&text) {
                if let Some(scripts) = value.get("scripts").and_then(|s| s.as_object()) {
                    for key in scripts.keys().take(6) {
                        cmds.push(format!("npm run {key}"));
                    }
                }
            }
        }
    }
    let py_markers = [
        "pyproject.toml",
        "setup.py",
        "pytest.ini",
        "tox.ini",
        "requirements.txt",
    ];
    if py_markers.iter().any(|f| root.join(f).exists()) {
        cmds.push("pytest".into());
    }
    if root.join("go.mod").exists() {
        cmds.push("go test ./...".into());
        cmds.push("go build ./...".into());
    }
    if root.join("pom.xml").exists() {
        cmds.push("mvn test".into());
    }
    if root.join("build.gradle").exists() || root.join("build.gradle.kts").exists() {
        cmds.push("gradle test".into());
    }
    if let Ok(entries) = root.read_dir() {
        let mut dotnet = false;
        for entry in entries.filter_map(|e| e.ok()) {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.ends_with(".csproj") || name.ends_with(".sln") {
                dotnet = true;
                break;
            }
        }
        if dotnet {
            cmds.push("dotnet build".into());
            cmds.push("dotnet test".into());
        }
    }
    if root.join("project.godot").exists() {
        cmds.push("godot --headless".into());
    }
    if root.join("Makefile").exists() {
        cmds.push("make".into());
    }
    if root.join("justfile").exists() {
        cmds.push("just".into());
    }
    let mut seen = HashSet::new();
    cmds.retain(|c| seen.insert(c.clone()));
    cmds.truncate(10);
    cmds
}

fn compute_map(root: &Path, state: &IndexState) -> MapParts {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for fi in state.files.values() {
        *counts.entry(fi.lang.as_str()).or_insert(0) += 1;
    }
    let mut languages: Vec<(String, usize)> = counts
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    languages.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    languages.truncate(10);
    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".to_string());
    MapParts {
        root_name,
        languages,
        commands: detect_commands(root),
        tree: build_tree(state),
    }
}

fn render_map(root: &Path, state: &IndexState, budget: usize, as_json: bool) -> String {
    let parts = compute_map(root, state);
    if as_json {
        let langs: serde_json::Map<String, Value> = parts
            .languages
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        let value = json!({
            "root": root.to_string_lossy(),
            "generation": state.generation,
            "files": state.files.len(),
            "symbols": state.symbol_count(),
            "languages": langs,
            "commands": parts.commands,
            "tree": parts.tree,
        });
        return apply_budget(serde_json::to_string(&value).unwrap_or_default(), budget);
    }
    let langs: Vec<String> = parts
        .languages
        .iter()
        .map(|(k, v)| format!("{k}({v})"))
        .collect();
    let mut out = String::new();
    out.push_str(&format!(
        "Project: {} | files: {} | symbols: {} | gen: {}\n",
        parts.root_name,
        state.files.len(),
        state.symbol_count(),
        state.generation
    ));
    if !langs.is_empty() {
        out.push_str(&format!("Languages: {}\n", langs.join(" ")));
    }
    if !parts.commands.is_empty() {
        out.push_str(&format!("Commands: {}\n", parts.commands.join(" · ")));
    }
    out.push_str("Tree:\n");
    out.push_str(&parts.tree);
    apply_budget(out, budget)
}

// ---------------------------------------------------------------------------
// outline
// ---------------------------------------------------------------------------

fn render_outline(root: &Path, state: &IndexState, file: &str, as_json: bool) -> String {
    let rel = match resolve_rel(state, file) {
        Ok(r) => r,
        Err(e) => return format!("error: {e}"),
    };
    let fi = match state.files.get(&rel) {
        Some(f) => f,
        None => return format!("error: file not in index: {rel}"),
    };
    if as_json {
        let syms: Vec<Value> = fi
            .symbols
            .iter()
            .map(|s| {
                json!({
                    "name": s.name,
                    "kind": s.kind,
                    "start": s.start_line,
                    "end": s.end_line,
                    "parent": s.parent,
                })
            })
            .collect();
        return serde_json::to_string(&json!({
            "file": rel,
            "lang": fi.lang,
            "lines": fi.lines,
            "symbols": syms,
        }))
        .unwrap_or_default();
    }
    let mut out = format!(
        "{rel} ({}, {} lines, {} symbols)\n",
        fi.lang,
        fi.lines,
        fi.symbols.len()
    );
    if fi.symbols.is_empty() {
        out.push_str("  (no symbols extracted)\n");
    }
    for s in &fi.symbols {
        let indent = if s.parent.is_some() { "  " } else { "" };
        out.push_str(&format!(
            "  {:>4}-{:<4} {:<9} {indent}{}\n",
            s.start_line, s.end_line, s.kind, s.name
        ));
    }
    let _ = root;
    out
}

// ---------------------------------------------------------------------------
// find
// ---------------------------------------------------------------------------

struct FindHit {
    path: String,
    sym: SymbolInfo,
    score: u8,
}

fn find_hits(state: &IndexState, pattern: &str, limit: usize) -> Vec<FindHit> {
    let needle = pattern.to_lowercase();
    let mut hits: Vec<FindHit> = Vec::new();
    for (path, fi) in &state.files {
        for sym in &fi.symbols {
            let lname = sym.name.to_lowercase();
            let score = if lname == needle {
                0
            } else if lname.starts_with(&needle) {
                1
            } else if lname.contains(&needle) {
                2
            } else {
                continue;
            };
            hits.push(FindHit {
                path: path.clone(),
                sym: sym.clone(),
                score,
            });
        }
    }
    hits.sort_by(|a, b| {
        a.score
            .cmp(&b.score)
            .then(a.path.cmp(&b.path))
            .then(a.sym.start_line.cmp(&b.sym.start_line))
    });
    hits.truncate(limit);
    hits
}

fn render_find(state: &IndexState, pattern: &str, limit: Option<usize>, as_json: bool) -> String {
    if pattern.trim().is_empty() {
        return "error: pattern is empty".into();
    }
    let limit = limit.unwrap_or(40).clamp(1, 200);
    let hits = find_hits(state, pattern, limit);
    if as_json {
        let arr: Vec<Value> = hits
            .iter()
            .map(|h| {
                json!({
                    "path": h.path,
                    "line": h.sym.start_line,
                    "end": h.sym.end_line,
                    "kind": h.sym.kind,
                    "name": h.sym.name,
                    "parent": h.sym.parent,
                })
            })
            .collect();
        return serde_json::to_string(&json!({"pattern": pattern, "matches": arr}))
            .unwrap_or_default();
    }
    let mut out = format!("Matches for \"{pattern}\": {}\n", hits.len());
    for h in &hits {
        let parent = h
            .sym
            .parent
            .as_ref()
            .map(|p| format!(" [in {p}]"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {}:{}  {} {}{}\n",
            h.path, h.sym.start_line, h.sym.kind, h.sym.name, parent
        ));
    }
    if hits.len() == limit {
        out.push_str("  (limit reached; refine the pattern)\n");
    }
    out
}

// ---------------------------------------------------------------------------
// refs / impact
// ---------------------------------------------------------------------------

struct RefHit {
    file: String,
    line: u32,
    enclosing: Option<String>,
    /// true when this line is the declaration site of a symbol with that exact name
    decl: bool,
    tier: Tier,
}

fn scan_refs(root: &Path, state: &IndexState, name: &str) -> Result<Vec<RefHit>, String> {
    if name.trim().is_empty() {
        return Err("symbol name is empty".into());
    }
    let pattern = format!(r"\b{}\b", regex::escape(name));
    let re = Regex::new(&pattern).map_err(|e| format!("bad pattern: {e}"))?;
    let resolver = Resolver::new(state, name);
    let mut hits: Vec<RefHit> = Vec::new();
    for (path, fi) in &state.files {
        let Ok(bytes) = fs::read(root.join(path)) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains(name) {
            continue;
        }
        let mut line_starts: Vec<usize> = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        let mut seen_lines: HashSet<u32> = HashSet::new();
        for m in re.find_iter(&text) {
            let line = match line_starts.binary_search(&m.start()) {
                Ok(i) => i as u32 + 1,
                Err(i) => i.saturating_sub(1) as u32 + 1,
            };
            if !seen_lines.insert(line) {
                continue;
            }
            let enclosing = fi
                .symbols
                .iter()
                .filter(|s| s.start_line <= line && line <= s.end_line)
                .min_by_key(|s| s.end_line.saturating_sub(s.start_line))
                .map(|s| format!("{} {}", s.kind, s.name));
            let decl = fi
                .symbols
                .iter()
                .any(|s| s.name == name && s.start_line == line);
            hits.push(RefHit {
                file: path.clone(),
                line,
                enclosing,
                decl,
                tier: resolver.tier_for(path, decl),
            });
        }
    }
    hits.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
    Ok(hits)
}

fn render_refs(root: &Path, state: &IndexState, name: &str, lsp: bool, as_json: bool) -> String {
    if lsp {
        match crate::lsp::references(root, state, name) {
            Ok(hits) => return render_lsp_refs(name, &hits, as_json),
            Err(e) => {
                let note =
                    format!("LSP tier unavailable ({e}); showing syntax-level tiers instead");
                return render_refs_syntax(root, state, name, as_json, Some(&note));
            }
        }
    }
    render_refs_syntax(root, state, name, as_json, None)
}

fn render_refs_syntax(
    root: &Path,
    state: &IndexState,
    name: &str,
    as_json: bool,
    note: Option<&str>,
) -> String {
    let hits = match scan_refs(root, state, name) {
        Ok(h) => h,
        Err(e) => return format!("error: {e}"),
    };
    if as_json {
        let arr: Vec<Value> = hits
            .iter()
            .map(|h| {
                json!({
                    "path": h.file,
                    "line": h.line,
                    "in": h.enclosing,
                    "decl": h.decl,
                    "tier": h.tier.tag(),
                })
            })
            .collect();
        let mut value = json!({
            "name": name,
            "source": "syntax",
            "refs": arr,
        });
        if let Some(note) = note {
            value["lsp_note"] = json!(note);
        }
        return serde_json::to_string(&value).unwrap_or_default();
    }
    let mut out = format!(
        "References to \"{name}\": {} (syntax-level tiers: decl/same-file/import = linked; inferred/ambiguous = name-match only; use --lsp for exact references)\n",
        hits.len()
    );
    if let Some(note) = note {
        out.push_str(&format!("note: {note}\n"));
    }
    for h in hits.iter().take(80) {
        let within = h
            .enclosing
            .as_ref()
            .map(|e| format!("  in {e}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "  {}:{}  [{}]{within}\n",
            h.file,
            h.line,
            h.tier.tag()
        ));
    }
    if hits.len() > 80 {
        out.push_str(&format!(
            "  … and {} more (use `impact` for a grouped view)\n",
            hits.len() - 80
        ));
    }
    out
}

fn render_lsp_refs(name: &str, hits: &[crate::lsp::LspRef], as_json: bool) -> String {
    if as_json {
        let arr: Vec<Value> = hits
            .iter()
            .map(|h| json!({"path": h.file, "line": h.line, "decl": h.decl, "tier": "lsp"}))
            .collect();
        return serde_json::to_string(&json!({
            "name": name,
            "source": "lsp",
            "refs": arr,
        }))
        .unwrap_or_default();
    }
    let mut out = format!(
        "References to \"{name}\": {} (language server; exact)\n",
        hits.len()
    );
    for h in hits.iter().take(120) {
        let decl = if h.decl { "  [decl]" } else { "" };
        out.push_str(&format!("  {}:{}{decl}\n", h.file, h.line));
    }
    if hits.len() > 120 {
        out.push_str(&format!("  … and {} more\n", hits.len() - 120));
    }
    out
}

fn render_impact(root: &Path, state: &IndexState, name: &str, lsp: bool, as_json: bool) -> String {
    if lsp {
        match crate::lsp::references(root, state, name) {
            Ok(hits) => return render_lsp_impact(name, &hits, as_json),
            Err(e) => {
                let note =
                    format!("LSP tier unavailable ({e}); showing syntax-level tiers instead");
                return render_impact_syntax(root, state, name, as_json, Some(&note));
            }
        }
    }
    render_impact_syntax(root, state, name, as_json, None)
}

fn render_impact_syntax(
    root: &Path,
    state: &IndexState,
    name: &str,
    as_json: bool,
    note: Option<&str>,
) -> String {
    let hits = match scan_refs(root, state, name) {
        Ok(h) => h,
        Err(e) => return format!("error: {e}"),
    };
    let mut grouped: BTreeMap<String, (Vec<u32>, Tier)> = BTreeMap::new();
    for h in &hits {
        let entry = grouped
            .entry(h.file.clone())
            .or_insert_with(|| (Vec::new(), h.tier));
        entry.0.push(h.line);
        if h.tier > entry.1 {
            entry.1 = h.tier;
        }
    }
    if as_json {
        let files: Vec<Value> = grouped
            .iter()
            .map(|(f, (lines, tier))| {
                json!({
                    "path": f,
                    "count": lines.len(),
                    "lines": lines,
                    "tier": tier.tag(),
                })
            })
            .collect();
        let mut value = json!({
            "name": name,
            "source": "syntax",
            "total_refs": hits.len(),
            "files": files,
        });
        if let Some(note) = note {
            value["lsp_note"] = json!(note);
        }
        return serde_json::to_string(&value).unwrap_or_default();
    }
    let total: usize = grouped.values().map(|(v, _)| v.len()).sum();
    let mut out = format!(
        "Impact candidates for \"{name}\": {total} refs in {} files (tiers: decl/same-file/import = linked; inferred/ambiguous = name-match only; verify those with `slice` or rerun with --lsp)\n",
        grouped.len()
    );
    if let Some(note) = note {
        out.push_str(&format!("note: {note}\n"));
    }
    for (file, (lines, tier)) in grouped.iter().take(30) {
        let shown: Vec<String> = lines.iter().take(12).map(|l| format!("L{l}")).collect();
        let more = if lines.len() > 12 { " …" } else { "" };
        out.push_str(&format!(
            "  {file}: {} refs ({}{more}) [{}]\n",
            lines.len(),
            shown.join(", "),
            tier.tag()
        ));
    }
    if grouped.len() > 30 {
        out.push_str(&format!("  … and {} more files\n", grouped.len() - 30));
    }
    out
}

fn render_lsp_impact(name: &str, hits: &[crate::lsp::LspRef], as_json: bool) -> String {
    let mut grouped: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for h in hits {
        grouped.entry(h.file.clone()).or_default().push(h.line);
    }
    if as_json {
        let files: Vec<Value> = grouped
            .iter()
            .map(|(f, lines)| json!({"path": f, "count": lines.len(), "lines": lines, "tier": "lsp"}))
            .collect();
        return serde_json::to_string(&json!({
            "name": name,
            "source": "lsp",
            "total_refs": hits.len(),
            "files": files,
        }))
        .unwrap_or_default();
    }
    let mut out = format!(
        "Impact for \"{name}\": {} refs in {} files (language server; exact)\n",
        hits.len(),
        grouped.len()
    );
    for (file, lines) in grouped.iter().take(30) {
        let shown: Vec<String> = lines.iter().take(12).map(|l| format!("L{l}")).collect();
        let more = if lines.len() > 12 { " …" } else { "" };
        out.push_str(&format!(
            "  {file}: {} refs ({}{more})\n",
            lines.len(),
            shown.join(", ")
        ));
    }
    if grouped.len() > 30 {
        out.push_str(&format!("  … and {} more files\n", grouped.len() - 30));
    }
    out
}

// ---------------------------------------------------------------------------
// slice / file
// ---------------------------------------------------------------------------

fn line_range_text(lines: &[String], start: u32, end: u32, cap: usize) -> (String, bool) {
    let mut out = String::new();
    let first = start.max(1) as usize;
    let last = (end as usize).min(lines.len());
    for (idx, n) in (first..=last).enumerate() {
        if idx >= cap {
            out.push_str(&format!("… truncated at {cap} lines; narrow the range\n"));
            return (out, true);
        }
        out.push_str(&format!("{n:>5}| {}\n", lines[n - 1]));
    }
    (out, false)
}

fn symbol_matches(sym: &SymbolInfo, wanted: &str) -> bool {
    if sym.name == wanted {
        return true;
    }
    if let Some((_, tail)) = wanted.rsplit_once("::") {
        if sym.name == tail {
            return true;
        }
    }
    if let Some(parent) = &sym.parent {
        if format!("{parent}::{name}", name = sym.name) == wanted
            || format!("{parent}.{}", sym.name) == wanted
        {
            return true;
        }
    }
    false
}

fn render_slice(
    root: &Path,
    state: &IndexState,
    file: &str,
    symbol: Option<&str>,
    start: Option<u32>,
    end: Option<u32>,
    as_json: bool,
) -> String {
    let rel = match resolve_rel(state, file) {
        Ok(r) => r,
        Err(e) => return format!("error: {e}"),
    };
    let Some(fi) = state.files.get(&rel) else {
        return format!("error: file not in index: {rel}");
    };
    let lines = match read_file_lines(root, &rel) {
        Ok(l) => l,
        Err(e) => return format!("error: {e}"),
    };
    let mut label = String::new();
    let (start_line, end_line) = if let Some(sym_name) = symbol {
        let candidates: Vec<&SymbolInfo> = fi
            .symbols
            .iter()
            .filter(|s| symbol_matches(s, sym_name))
            .collect();
        let Some(chosen) = candidates.first() else {
            let hint = if fi.symbols.is_empty() {
                "file has no extracted symbols".to_string()
            } else {
                format!(
                    "known symbols: {}",
                    fi.symbols
                        .iter()
                        .take(12)
                        .map(|s| s.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            return format!("error: symbol '{sym_name}' not found in {rel} ({hint})");
        };
        label = format!("{} {}", chosen.kind, chosen.name);
        if candidates.len() > 1 {
            label.push_str(&format!(" (1 of {})", candidates.len()));
        }
        (chosen.start_line, chosen.end_line)
    } else if let (Some(a), Some(b)) = (start, end) {
        (a.max(1), b)
    } else if let Some(a) = start {
        (a.max(1), (a + 40).min(fi.lines))
    } else {
        return format!("error: usage: slice {rel} --symbol <name> | --start A --end B");
    };
    let clamped_end = end_line.min(fi.lines.max(1));
    let (body, truncated) = line_range_text(&lines, start_line, clamped_end, 400);
    if as_json {
        return serde_json::to_string(&json!({
            "file": rel,
            "symbol": label,
            "start": start_line,
            "end": clamped_end,
            "truncated": truncated,
            "text": body,
        }))
        .unwrap_or_default();
    }
    let header = if label.is_empty() {
        format!("{rel}:{start_line}-{clamped_end}\n")
    } else {
        format!("{rel}:{start_line}-{clamped_end}  ({label})\n")
    };
    format!("{header}{body}")
}

fn render_file_range(
    root: &Path,
    state: &IndexState,
    file: &str,
    start: u32,
    end: u32,
    as_json: bool,
) -> String {
    let rel = match resolve_rel(state, file) {
        Ok(r) => r,
        Err(e) => return format!("error: {e}"),
    };
    let Some(fi) = state.files.get(&rel) else {
        return format!("error: file not in index: {rel}");
    };
    let lines = match read_file_lines(root, &rel) {
        Ok(l) => l,
        Err(e) => return format!("error: {e}"),
    };
    let start = start.max(1);
    let end = end.min(fi.lines.max(1));
    if start > end {
        return format!(
            "error: empty range {start}-{end} (file has {} lines)",
            fi.lines
        );
    }
    let (body, truncated) = line_range_text(&lines, start, end, 600);
    if as_json {
        return serde_json::to_string(&json!({
            "file": rel,
            "start": start,
            "end": end,
            "truncated": truncated,
            "text": body,
        }))
        .unwrap_or_default();
    }
    format!("{rel}:{start}-{end} of {} lines\n{body}", fi.lines)
}

// ---------------------------------------------------------------------------
// status + dispatch
// ---------------------------------------------------------------------------

fn status_text(root: &Path, state: &IndexState) -> String {
    format!(
        "ready · files: {} · symbols: {} · gen: {} · root: {} · v{TOOL_VERSION}",
        state.files.len(),
        state.symbol_count(),
        state.generation,
        root.display()
    )
}

pub fn render(root: &Path, state: &IndexState, query: &Query, as_json: bool) -> String {
    match query {
        Query::Status => {
            if as_json {
                serde_json::to_string(&json!({
                    "ready": true,
                    "files": state.files.len(),
                    "symbols": state.symbol_count(),
                    "generation": state.generation,
                    "root": root.to_string_lossy(),
                    "version": TOOL_VERSION,
                    "cache": ".ruqam-eye-map",
                }))
                .unwrap_or_default()
            } else {
                status_text(root, state)
            }
        }
        Query::Map { budget } => render_map(root, state, (*budget).clamp(200, 60_000), as_json),
        Query::Outline { file } => render_outline(root, state, file, as_json),
        Query::Find { pattern, limit } => render_find(state, pattern, *limit, as_json),
        Query::Refs { name, lsp } => render_refs(root, state, name, *lsp, as_json),
        Query::Slice {
            file,
            symbol,
            start,
            end,
        } => render_slice(root, state, file, symbol.as_deref(), *start, *end, as_json),
        Query::File { file, start, end } => {
            render_file_range(root, state, file, *start, *end, as_json)
        }
        Query::Impact { name, lsp } => render_impact(root, state, name, *lsp, as_json),
        Query::Stop => {
            if as_json {
                json!({"stopped": true}).to_string()
            } else {
                "daemon stopped".into()
            }
        }
    }
}

/// Best-effort helper for tests: build a FileInfo-backed state in memory.
#[allow(dead_code)]
fn _unused(_: &FileInfo) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::reconcile;
    use crate::model::IndexState;
    use std::path::PathBuf;

    fn fixture(name: &str) -> (PathBuf, IndexState) {
        let root = std::env::temp_dir()
            .join("ruqam-eye-map-tests")
            .join(format!("{name}-{}", std::process::id()));
        if root.exists() {
            let _ = fs::remove_dir_all(&root);
        }
        fs::create_dir_all(root.join("src")).expect("mkdir");
        fs::write(
            root.join("src/main.py"),
            "import os\n\ndef alpha():\n    return 1\n\nclass Box:\n    def beta(self):\n        return alpha()\n",
        )
        .expect("write");
        fs::write(
            root.join("src/util.rs"),
            "pub fn helper() -> i32 {\n    let x = 1;\n    x + 1\n}\n",
        )
        .expect("write");
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"fixture\"\n").expect("write");
        let mut state = IndexState::new(root.to_string_lossy().to_string(), "test".into());
        reconcile(&root, &mut state);
        (root, state)
    }

    #[test]
    fn map_stays_within_budget_and_lists_commands() {
        let (root, state) = fixture("map");
        let text = render(&root, &state, &Query::Map { budget: 2000 }, false);
        assert!(text.len() <= 2000, "map exceeded budget: {}", text.len());
        assert!(text.contains("Project:"));
        assert!(text.contains("cargo test"), "{text}");
        assert!(text.contains("src/"), "{text}");
        assert!(text.contains("main.py"), "{text}");
    }

    #[test]
    fn outline_and_slice_resolve_symbols() {
        let (root, state) = fixture("outline");
        let outline = render(
            &root,
            &state,
            &Query::Outline {
                file: "src/main.py".into(),
            },
            false,
        );
        assert!(
            outline.contains("def") && outline.contains("alpha"),
            "{outline}"
        );
        assert!(
            outline.contains("class") && outline.contains("Box"),
            "{outline}"
        );
        assert!(outline.contains("beta"), "{outline}");
        assert!(outline.contains("3-4"), "{outline}");
        let slice = render(
            &root,
            &state,
            &Query::Slice {
                file: "main.py".into(),
                symbol: Some("beta".into()),
                start: None,
                end: None,
            },
            false,
        );
        assert!(slice.contains("def beta"), "{slice}");
        assert!(slice.contains("return alpha()"), "{slice}");
        assert!(!slice.contains("import os"), "{slice}");
    }

    #[test]
    fn find_refs_and_impact() {
        let (root, state) = fixture("refs");
        let found = render(
            &root,
            &state,
            &Query::Find {
                pattern: "alpha".into(),
                limit: None,
            },
            false,
        );
        assert!(found.contains("Matches for \"alpha\": 1"), "{found}");
        assert!(found.contains("src/main.py:3"), "{found}");
        let refs = render(
            &root,
            &state,
            &Query::Refs {
                name: "alpha".into(),
                lsp: false,
            },
            false,
        );
        assert!(refs.contains("src/main.py:3"), "{refs}");
        assert!(refs.contains("src/main.py:8"), "{refs}");
        assert!(refs.contains("name-match"), "{refs}");
        assert!(refs.contains("[decl]"), "{refs}");
        assert!(refs.contains("[same-file]"), "{refs}");
        let impact = render(
            &root,
            &state,
            &Query::Impact {
                name: "alpha".into(),
                lsp: false,
            },
            false,
        );
        assert!(impact.contains("src/main.py: 2 refs"), "{impact}");
        assert!(
            impact.contains("[same-file]") || impact.contains("[decl]"),
            "{impact}"
        );
    }

    #[test]
    fn lsp_falls_back_with_a_note_and_json_stays_valid() {
        let (root, state) = fixture("lspfallback");
        fs::write(root.join("notes.md"), "# Alpha\n\nAlpha is used here.\n").expect("write md");
        let mut state2 = IndexState::new(root.to_string_lossy().to_string(), "test".into());
        reconcile(&root, &mut state2);
        let _ = state;
        let text = render(
            &root,
            &state2,
            &Query::Refs {
                name: "Alpha".into(),
                lsp: true,
            },
            false,
        );
        assert!(text.contains("note: LSP tier unavailable"), "{text}");
        assert!(text.contains("[decl]"), "{text}");
        let json_text = render(
            &root,
            &state2,
            &Query::Refs {
                name: "Alpha".into(),
                lsp: true,
            },
            true,
        );
        let value: Value = serde_json::from_str(&json_text).expect("valid json");
        assert_eq!(value["source"], "syntax");
        assert!(
            value["lsp_note"]
                .as_str()
                .unwrap_or("")
                .contains("LSP tier unavailable"),
            "{json_text}"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn json_outputs_are_valid_json() {
        let (root, state) = fixture("json");
        for q in [
            Query::Status,
            Query::Map { budget: 4000 },
            Query::Outline {
                file: "src/main.py".into(),
            },
            Query::Find {
                pattern: "a".into(),
                limit: None,
            },
            Query::Refs {
                name: "alpha".into(),
                lsp: false,
            },
            Query::Impact {
                name: "alpha".into(),
                lsp: false,
            },
            Query::Slice {
                file: "src/main.py".into(),
                symbol: Some("alpha".into()),
                start: None,
                end: None,
            },
            Query::File {
                file: "src/main.py".into(),
                start: 1,
                end: 4,
            },
        ] {
            let out = render(&root, &state, &q, true);
            let parsed: std::result::Result<Value, _> = serde_json::from_str(&out);
            assert!(parsed.is_ok(), "invalid json for {q:?}: {out}");
        }
    }

    #[test]
    fn errors_are_helpful() {
        let (root, state) = fixture("errors");
        let out = render(
            &root,
            &state,
            &Query::Outline {
                file: "missing.py".into(),
            },
            false,
        );
        assert!(out.starts_with("error:"), "{out}");
        assert!(out.contains("map"), "{out}");
    }
}
