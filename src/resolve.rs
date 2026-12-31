//! Syntax-level reference resolution with explicit provenance tiers.
//!
//! `refs`/`impact` still find whole-word occurrences, but each hit now carries
//! a tier:
//!
//! - `decl`: the hit is the definition site of the symbol
//! - `same-file`: the hit is in a file that defines a symbol with that name
//! - `import`: the file imports the defining module (imports are parsed per
//!   language and resolved to indexed files)
//! - `inferred`: name-match only, single definition site in the project
//! - `ambiguous`: name-match only, and the name is defined in several files
//!
//! The first three tiers are *linked*: the link comes from syntax (position or
//! an import edge). The last two are explicitly labelled as candidates.

use crate::model::IndexState;
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Ambiguous,
    Inferred,
    Import,
    SameFile,
    Decl,
}

impl Tier {
    pub const ALL: [Tier; 5] = [
        Tier::Decl,
        Tier::SameFile,
        Tier::Import,
        Tier::Inferred,
        Tier::Ambiguous,
    ];

    pub fn tag(self) -> &'static str {
        match self {
            Tier::Ambiguous => "ambiguous",
            Tier::Inferred => "inferred",
            Tier::Import => "import",
            Tier::SameFile => "same-file",
            Tier::Decl => "decl",
        }
    }

    /// True when the tier comes from a syntactic link (definition site, same
    /// file, or a resolved import edge) rather than a bare name match.
    pub fn linked(self) -> bool {
        matches!(self, Tier::Decl | Tier::SameFile | Tier::Import)
    }
}

pub struct Resolver<'a> {
    state: &'a IndexState,
    name: String,
    def_files: BTreeSet<String>,
}

impl<'a> Resolver<'a> {
    pub fn new(state: &'a IndexState, name: &str) -> Self {
        let mut def_files = BTreeSet::new();
        for (path, fi) in &state.files {
            if fi.symbols.iter().any(|s| s.name == name) {
                def_files.insert(path.clone());
            }
        }
        Self {
            state,
            name: name.to_string(),
            def_files,
        }
    }

    pub fn def_files(&self) -> &BTreeSet<String> {
        &self.def_files
    }

    pub fn tier_for(&self, file: &str, decl: bool) -> Tier {
        if decl {
            return Tier::Decl;
        }
        if self.def_files.contains(file) {
            return Tier::SameFile;
        }
        if let Some(fi) = self.state.files.get(file) {
            if fi.imports.iter().any(|raw| {
                imports_tie(self.state, file, &fi.lang, raw, &self.name, &self.def_files)
            }) {
                return Tier::Import;
            }
        }
        if self.def_files.len() > 1 {
            Tier::Ambiguous
        } else {
            Tier::Inferred
        }
    }
}

fn parent_dir(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    }
}

fn file_stem(path: &str) -> &str {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rsplit_once('.') {
        Some((stem, _)) => stem,
        None => base,
    }
}

fn join_rel(base: &str, tail: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in base.split('/').chain(tail.split('/')) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn pop_dir(base: &str, count: usize) -> String {
    let mut parts: Vec<&str> = base.split('/').filter(|s| !s.is_empty()).collect();
    for _ in 0..count {
        parts.pop();
    }
    parts.join("/")
}

fn any_def(def_files: &BTreeSet<String>, candidates: &[String]) -> bool {
    candidates.iter().any(|c| def_files.contains(c))
}

fn imports_tie(
    state: &IndexState,
    file: &str,
    lang: &str,
    raw: &str,
    name: &str,
    def_files: &BTreeSet<String>,
) -> bool {
    match lang {
        "python" => python_ties(file, raw, name, def_files),
        "javascript" | "typescript" | "tsx" => es_ties(file, raw, name, def_files),
        "rust" => rust_ties(state, file, raw, name, def_files),
        "go" => go_ties(raw, def_files),
        "c" | "cpp" => c_ties(file, raw, def_files),
        "java" => java_ties(raw, name, def_files),
        "csharp" => csharp_ties(state, raw, def_files),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

fn python_module_candidates(base: &str, module: &str) -> Vec<String> {
    let target = join_rel(base, module);
    if target.is_empty() {
        return Vec::new();
    }
    vec![
        format!("{target}.py"),
        format!("{target}/__init__.py"),
        format!("{target}.pyi"),
    ]
}

fn python_ties(file: &str, raw: &str, name: &str, def_files: &BTreeSet<String>) -> bool {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix("from ") {
        let Some((module_part, names_part)) = rest.split_once(" import ") else {
            return false;
        };
        let module_part = module_part.trim();
        let dots = module_part.chars().take_while(|c| *c == '.').count();
        let module = module_part[dots..].trim().replace('.', "/");
        let base = pop_dir(parent_dir(file), dots.saturating_sub(1));

        let names_raw = names_part
            .trim()
            .trim_start_matches('(')
            .trim_end_matches(')')
            .trim_end_matches(';')
            .trim();
        let mut wildcard = false;
        let mut imported: Vec<(String, String)> = Vec::new();
        for item in names_raw.split(',') {
            let item = item.trim().trim_start_matches("type ").trim();
            if item.is_empty() {
                continue;
            }
            if item == "*" {
                wildcard = true;
                continue;
            }
            let mut words = item.split_whitespace();
            let Some(orig) = words.next() else { continue };
            let local = match words.next() {
                Some("as") => words.next().unwrap_or(orig),
                _ => orig,
            };
            imported.push((orig.to_string(), local.to_string()));
        }

        if wildcard {
            if any_def(def_files, &python_module_candidates(&base, &module)) {
                return true;
            }
        } else {
            let allowed = imported
                .iter()
                .any(|(orig, local)| orig == name || local == name);
            if allowed && any_def(def_files, &python_module_candidates(&base, &module)) {
                return true;
            }
        }

        // `from pkg import sub` binds the submodule `pkg/sub.py` too; symbols
        // defined in that submodule are reachable through `sub.<name>`.
        for (orig, _) in &imported {
            let sub = if module.is_empty() {
                orig.clone()
            } else {
                format!("{module}/{orig}")
            };
            if any_def(def_files, &python_module_candidates(&base, &sub)) {
                return true;
            }
        }
        return false;
    }

    if let Some(rest) = raw.strip_prefix("import ") {
        for item in rest.trim().trim_end_matches(';').split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let module = item
                .split_whitespace()
                .next()
                .unwrap_or("")
                .replace('.', "/");
            if any_def(def_files, &python_module_candidates("", &module)) {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// JavaScript / TypeScript
// ---------------------------------------------------------------------------

fn es_module_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"from\s*['"]([^'"]+)['"]"#).expect("es import regex"))
}

fn es_ties(file: &str, raw: &str, name: &str, def_files: &BTreeSet<String>) -> bool {
    let Some(caps) = es_module_re().captures(raw) else {
        return false;
    };
    let spec = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let head = &raw[..caps.get(0).map(|m| m.start()).unwrap_or(0)];
    let clause = head
        .trim_start_matches("import")
        .trim()
        .trim_start_matches("type ")
        .trim();

    let mut wildcard = false;
    let mut only: Vec<String> = Vec::new();
    let mut has_binding = false;

    if let Some(start) = clause.find('{') {
        if let Some(end_rel) = clause[start + 1..].find('}') {
            has_binding = true;
            let inner = &clause[start + 1..start + 1 + end_rel];
            for item in inner.split(',') {
                let item = item.trim().trim_start_matches("type ").trim();
                if item.is_empty() {
                    continue;
                }
                let mut words = item.split_whitespace();
                if let Some(orig) = words.next() {
                    only.push(orig.to_string());
                    if words.next() == Some("as") {
                        if let Some(local) = words.next() {
                            only.push(local.to_string());
                        }
                    }
                }
            }
        }
    }
    if let Some(star) = clause.find('*') {
        if clause[star..].trim_start().starts_with("* as ") {
            wildcard = true;
            has_binding = true;
        }
    }
    let before = clause.split('{').next().unwrap_or("").trim();
    let default = before.split(',').next().unwrap_or("").trim();
    if !default.is_empty() && !default.starts_with('*') {
        has_binding = true;
        only.push(default.to_string());
    }
    if !has_binding {
        return false; // side-effect-only import
    }
    if !wildcard && !only.iter().any(|n| n == name) {
        return false;
    }

    let base = parent_dir(file);
    let target = if spec.starts_with('.') {
        join_rel(base, spec)
    } else {
        join_rel("", spec.trim_start_matches('/'))
    };
    const EXTS: [&str; 7] = ["", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"];
    let mut candidates = Vec::new();
    for stem in [target.clone(), format!("{target}/index")] {
        for ext in EXTS {
            candidates.push(format!("{stem}{ext}"));
        }
    }
    any_def(def_files, &candidates)
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

fn rust_module_segments(file: &str, crate_src: &str) -> Vec<String> {
    let rel = if crate_src.is_empty() {
        file
    } else {
        file.strip_prefix(crate_src)
            .map(|r| r.trim_start_matches('/'))
            .unwrap_or(file)
    };
    let mut segs: Vec<String> = rel
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    if let Some(last) = segs.last_mut() {
        let stem = last
            .rsplit_once('.')
            .map(|(a, _)| a)
            .unwrap_or(last)
            .to_string();
        if matches!(stem.as_str(), "lib" | "main" | "mod") {
            segs.pop();
        } else {
            *last = stem;
        }
    }
    segs
}

fn rust_candidate_files(state: &IndexState, path: &str) -> Vec<String> {
    let mut out = vec![format!("{path}.rs"), format!("{path}/mod.rs")];
    let _ = state;
    out.retain(|p| !p.starts_with('/'));
    out
}

/// Resolve a Rust module path (segments such as `["crate", "engine"]`) to
/// indexed file candidates.
fn rust_resolve_module(state: &IndexState, file: &str, segs: &[&str]) -> Vec<String> {
    if segs.is_empty() {
        return Vec::new();
    }
    let crate_src = if let Some(idx) = file.find("/src/") {
        file[..idx + 5].to_string()
    } else if file.starts_with("src/") {
        "src".to_string()
    } else {
        String::new()
    };
    let cur = rust_module_segments(file, &crate_src);
    let mut out = Vec::new();
    match segs[0] {
        "crate" => {
            let mut rest: Vec<&str> = cur.iter().map(|s| s.as_str()).collect();
            rest.clear();
            rest.extend_from_slice(&segs[1..]);
            let target = join_rel(&crate_src, &rest.join("/"));
            out.extend(rust_candidate_files(state, &target));
        }
        "self" | "super" => {
            let mut base = cur;
            let mut idx = 0;
            while idx < segs.len() && matches!(segs[idx], "self" | "super") {
                if segs[idx] == "super" {
                    base.pop();
                }
                idx += 1;
            }
            let mut rest: Vec<String> = base;
            rest.extend(segs[idx..].iter().map(|s| s.to_string()));
            let target = join_rel(&crate_src, &rest.join("/"));
            out.extend(rust_candidate_files(state, &target));
            // A `self::item` can also be an item of the current module file;
            // resolution above handles the submodule; the item case is handled
            // by the caller stripping the last segment.
        }
        _ => {
            // Try crate-relative and project-root-relative.
            let crate_target = join_rel(&crate_src, &segs.join("/"));
            out.extend(rust_candidate_files(state, &crate_target));
            let root_target = join_rel("", &segs.join("/"));
            out.extend(rust_candidate_files(state, &root_target));
            // `src/...` written explicitly.
            let src_target = join_rel("src", &segs.join("/"));
            if !crate_src.starts_with("src") {
                out.extend(rust_candidate_files(state, &src_target));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn rust_ties(
    state: &IndexState,
    file: &str,
    raw: &str,
    name: &str,
    def_files: &BTreeSet<String>,
) -> bool {
    let Some(pos) = raw.find("use ") else {
        return false;
    };
    let rest = raw[pos + 4..].trim().trim_end_matches(';').trim();
    if rest.is_empty() {
        return false;
    }

    // Strip a trailing `as alias`.
    let (path_part, alias) = match rest.rsplit_once(" as ") {
        Some((p, a)) => (p.trim(), Some(a.trim())),
        None => (rest, None),
    };

    let mut uses: Vec<(Vec<String>, bool, Vec<String>)> = Vec::new(); // (module segs, wildcard, names)

    if let Some(open) = path_part.find('{') {
        let base = path_part[..open].trim().trim_end_matches(':').trim();
        let inner = path_part[open + 1..]
            .trim_end()
            .trim_end_matches('}')
            .trim();
        let base_segs: Vec<String> = base
            .split("::")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        for item in inner.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            if item == "self" {
                uses.push((base_segs.clone(), true, Vec::new()));
                continue;
            }
            if item == "*" || item.ends_with("::*") {
                let mut segs = base_segs.clone();
                let prefix = item.trim_end_matches('*').trim_end_matches("::");
                if !prefix.is_empty() {
                    segs.extend(prefix.split("::").map(|s| s.to_string()));
                }
                uses.push((segs, true, Vec::new()));
                continue;
            }
            let (item_path, local) = match item.rsplit_once(" as ") {
                Some((p, a)) => (p.trim(), Some(a.trim().to_string())),
                None => (item, None),
            };
            let item_segs: Vec<&str> = item_path.split("::").filter(|s| !s.is_empty()).collect();
            if item_segs.is_empty() || item_path.contains('{') {
                continue;
            }
            let mut segs = base_segs.clone();
            if item_segs.len() > 1 {
                segs.extend(
                    item_segs[..item_segs.len() - 1]
                        .iter()
                        .map(|s| s.to_string()),
                );
            }
            let mut names = vec![item_segs[item_segs.len() - 1].to_string()];
            if let Some(local) = local {
                names.push(local);
            }
            uses.push((segs, false, names));
        }
    } else {
        let mut segs: Vec<&str> = path_part.split("::").filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return false;
        }
        if segs.last() == Some(&"*") {
            segs.pop();
            uses.push((
                segs.iter().map(|s| s.to_string()).collect(),
                true,
                Vec::new(),
            ));
        } else {
            let mut names = vec![segs[segs.len() - 1].to_string()];
            if let Some(alias) = alias {
                names.push(alias.to_string());
            }
            let module_segs: Vec<String> = segs[..segs.len() - 1]
                .iter()
                .map(|s| s.to_string())
                .collect();
            uses.push((module_segs.clone(), false, names));
            // The whole path may itself resolve to a module file (for example
            // `use crate::engine;` followed by `engine::start()`).
            let full: Vec<&str> = segs.clone();
            let full_candidates = rust_resolve_module(state, file, &full);
            if any_def(def_files, &full_candidates) {
                return true;
            }
        }
    }

    for (module_segs, wildcard, names) in uses {
        let segs: Vec<&str> = module_segs.iter().map(|s| s.as_str()).collect();
        let candidates = rust_resolve_module(state, file, &segs);
        if !any_def(def_files, &candidates) {
            continue;
        }
        if wildcard || names.iter().any(|n| n == name) {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Go
// ---------------------------------------------------------------------------

fn go_ties(raw: &str, def_files: &BTreeSet<String>) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r#""([^"]+)""#).expect("go import regex"));
    for cap in re.captures_iter(raw) {
        let import = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        if import.is_empty() {
            continue;
        }
        for df in def_files {
            let dir = parent_dir(df);
            if dir.is_empty() {
                continue;
            }
            if import == dir || import.ends_with(&format!("/{dir}")) {
                return true;
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// C / C++
// ---------------------------------------------------------------------------

fn c_ties(file: &str, raw: &str, def_files: &BTreeSet<String>) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re =
        RE.get_or_init(|| Regex::new(r#"#include\s*[<"]([^>"]+)[>"]"#).expect("include regex"));
    for cap in re.captures_iter(raw) {
        let name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        if name.is_empty() {
            continue;
        }
        let rel = join_rel(parent_dir(file), name);
        if def_files.contains(&rel) || def_files.contains(name) {
            return true;
        }
        if def_files
            .iter()
            .any(|d| d == name || d.ends_with(&format!("/{name}")))
        {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Java
// ---------------------------------------------------------------------------

fn java_ties(raw: &str, name: &str, def_files: &BTreeSet<String>) -> bool {
    let rest = raw
        .trim()
        .trim_start_matches("import")
        .trim()
        .trim_end_matches(';')
        .trim();
    let is_static = rest.starts_with("static ");
    let rest = rest.strip_prefix("static ").unwrap_or(rest).trim();
    if let Some(pkg) = rest.strip_suffix(".*") {
        let dir_suffix = pkg.replace('.', "/");
        return def_files.iter().any(|d| {
            let dir = parent_dir(d);
            dir == dir_suffix || dir.ends_with(&format!("/{dir_suffix}"))
        });
    }
    let segs: Vec<&str> = rest.split('.').filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return false;
    }
    let last = segs[segs.len() - 1];
    let prev = segs[segs.len() - 2];
    if is_static {
        def_files
            .iter()
            .any(|d| file_stem(d) == prev && last == name)
    } else {
        def_files.iter().any(|d| file_stem(d) == last)
    }
}

// ---------------------------------------------------------------------------
// C#
// ---------------------------------------------------------------------------

fn csharp_ties(state: &IndexState, raw: &str, def_files: &BTreeSet<String>) -> bool {
    let rest = raw
        .trim()
        .trim_start_matches("using")
        .trim()
        .trim_end_matches(';')
        .trim();
    let rest = rest.strip_prefix("static ").unwrap_or(rest).trim();
    let rest = match rest.split_once('=') {
        Some((_, rhs)) => rhs.trim(),
        None => rest,
    };
    let last = rest.split('.').next_back().unwrap_or("").trim();
    if last.is_empty() || last == "*" {
        return false;
    }
    def_files.iter().any(|d| {
        if file_stem(d) == last {
            return true;
        }
        state
            .files
            .get(d)
            .map(|fi| {
                fi.symbols.iter().any(|s| {
                    s.name == last
                        || s.parent.as_deref() == Some(last)
                        || s.parent
                            .as_deref()
                            .map(|p| p.ends_with(&format!(".{last}")))
                            .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::reconcile;
    use crate::model::IndexState;
    use std::fs;
    use std::path::PathBuf;

    fn project(name: &str, files: &[(&str, &str)]) -> (PathBuf, IndexState) {
        let root = std::env::temp_dir()
            .join("ruqam-eye-map-tests")
            .join(format!("resolve-{name}-{}", std::process::id()));
        if root.exists() {
            let _ = fs::remove_dir_all(&root);
        }
        for (rel, body) in files {
            let path = root.join(rel);
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir).expect("mkdir");
            }
            fs::write(path, body).expect("write");
        }
        let mut state = IndexState::new(root.to_string_lossy().to_string(), "test".into());
        reconcile(&root, &mut state);
        (root, state)
    }

    fn tier(state: &IndexState, name: &str, file: &str, decl: bool) -> Tier {
        Resolver::new(state, name).tier_for(file, decl)
    }

    #[test]
    fn python_imports_links_and_ambiguity() {
        let (root, state) = project(
            "py",
            &[
                ("pkg/__init__.py", ""),
                (
                    "pkg/store.py",
                    "class Store:\n    pass\n\ndef load():\n    pass\n",
                ),
                ("pkg/legacy.py", "class Store:\n    pass\n"),
                (
                    "app.py",
                    "from pkg.store import Store\n\ndef run():\n    return Store()\n",
                ),
                ("loose.py", "def other():\n    return Store()\n"),
                (
                    "modattr.py",
                    "import pkg.store\n\ndef go():\n    return pkg.store.Store()\n",
                ),
            ],
        );
        assert_eq!(tier(&state, "Store", "pkg/store.py", true), Tier::Decl);
        // same file (non-declaration use) -> same-file
        assert_eq!(tier(&state, "Store", "pkg/store.py", false), Tier::SameFile);
        assert_eq!(tier(&state, "Store", "app.py", false), Tier::Import);
        assert_eq!(tier(&state, "Store", "modattr.py", false), Tier::Import);
        // two definition files and no import link -> ambiguous
        assert_eq!(tier(&state, "Store", "loose.py", false), Tier::Ambiguous);
        // one definition file and no import link -> inferred
        assert_eq!(tier(&state, "load", "app.py", false), Tier::Inferred);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn python_relative_and_non_matching_imports() {
        let (root, state) = project(
            "pyrel",
            &[
                ("pkg/util.py", "def helper():\n    pass\n"),
                (
                    "pkg/a.py",
                    "from .util import helper as h\n\ndef run():\n    return h()\n",
                ),
                (
                    "pkg/b.py",
                    "from .util import other\n\ndef run():\n    return helper()\n",
                ),
                (
                    "pkg/c.py",
                    "from .util import *\n\ndef run():\n    return helper()\n",
                ),
            ],
        );
        assert_eq!(tier(&state, "helper", "pkg/a.py", false), Tier::Import);
        assert_eq!(tier(&state, "helper", "pkg/c.py", false), Tier::Import);
        // b imports a different name from the same module: not linked to helper
        assert_eq!(tier(&state, "helper", "pkg/b.py", false), Tier::Inferred);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn es_imports_links() {
        let (root, state) = project(
            "es",
            &[
                ("web/helper.ts", "export function helper(x: number): number {\n  return x + 1;\n}\n"),
                ("web/other.ts", "export function other() { return 1; }\n"),
                ("web/app.ts", "import { helper } from './helper';\nexport function boot() { return helper(1); }\n"),
                ("web/wild.ts", "import * as h from './helper';\nexport function boot2() { return h.helper(1); }\n"),
                ("web/wrong.ts", "import { other } from './helper';\nexport function boot3() { return helper(1); }\n"),
            ],
        );
        assert_eq!(tier(&state, "helper", "web/helper.ts", true), Tier::Decl);
        assert_eq!(tier(&state, "helper", "web/app.ts", false), Tier::Import);
        assert_eq!(tier(&state, "helper", "web/wild.ts", false), Tier::Import);
        assert_eq!(
            tier(&state, "helper", "web/wrong.ts", false),
            Tier::Inferred
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rust_use_and_super_links() {
        let (root, state) = project(
            "rust",
            &[
                (
                    "src/main.rs",
                    "mod engine;\nmod a;\nuse crate::engine::start;\nfn main() { start(); }\n",
                ),
                ("src/engine.rs", "pub fn start() {}\npub fn stop() {}\n"),
                (
                    "src/modimp.rs",
                    "use crate::engine;\nfn run() { engine::start(); }\n",
                ),
                ("src/a.rs", "pub mod b;\n"),
                (
                    "src/a/b.rs",
                    "use super::util::helper;\nfn run() { helper(); }\n",
                ),
                ("src/a/util.rs", "pub fn helper() {}\n"),
            ],
        );
        assert_eq!(tier(&state, "start", "src/engine.rs", true), Tier::Decl);
        assert_eq!(tier(&state, "start", "src/main.rs", false), Tier::Import);
        assert_eq!(tier(&state, "start", "src/modimp.rs", false), Tier::Import);
        assert_eq!(tier(&state, "start", "src/a/b.rs", false), Tier::Inferred);
        assert_eq!(tier(&state, "helper", "src/a/b.rs", false), Tier::Import);
        // stop is never imported anywhere
        assert_eq!(tier(&state, "stop", "src/main.rs", false), Tier::Inferred);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn go_c_java_csharp_links() {
        let (root, state) = project(
            "multi",
            &[
                ("cmd/main.go", "package main\nimport (\"fmt\"\n\"example.com/demo/pkg\")\nfunc main() { fmt.Println(pkg.Add(1, 2)) }\n"),
                ("pkg/math.go", "package pkg\nfunc Add(a int, b int) int { return a + b }\n"),
                ("native/vec.h", "static inline float dot(float a, float b) { return a * b; }\n"),
                ("native/use.c", "#include \"vec.h\"\nfloat run(void) { return dot(1, 2); }\n"),
                ("native/other.c", "float other(void) { return dot(1, 2); }\n"),
                ("java/com/ex/Util.java", "package com.ex;\npublic class Util { public static int twice(int x) { return x * 2; } }\n"),
                ("java/com/ex/App.java", "package com.ex;\nimport com.ex.Util;\npublic class App { int go() { return Util.twice(2); } }\n"),
                ("cs/Services.cs", "namespace Demo.Services { public class Mailer { public void Send() {} } }\n"),
                ("cs/Program.cs", "using Demo.Services;\nclass Program { void Run() { Mailer m = new Mailer(); } }\n"),
            ],
        );
        assert_eq!(tier(&state, "Add", "cmd/main.go", false), Tier::Import);
        assert_eq!(tier(&state, "dot", "native/use.c", false), Tier::Import);
        assert_eq!(tier(&state, "dot", "native/other.c", false), Tier::Inferred);
        assert_eq!(
            tier(&state, "Util", "java/com/ex/App.java", false),
            Tier::Import
        );
        assert_eq!(tier(&state, "Mailer", "cs/Program.cs", false), Tier::Import);
        let _ = fs::remove_dir_all(root);
    }
}
