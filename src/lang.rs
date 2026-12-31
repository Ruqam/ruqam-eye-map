//! Language detection and tree-sitter symbol extraction.
//!
//! Extraction is purely syntactic (level 1 of the precision ladder): symbol
//! kinds, names and exact line ranges come from the grammar; imports are kept
//! verbatim for later resolution.

use crate::model::SymbolInfo;
use tree_sitter::{Language, Node, Parser};

pub struct LangDef {
    pub name: &'static str,
    /// (tree-sitter node kind, reported symbol kind)
    pub defs: &'static [(&'static str, &'static str)],
    pub import_kinds: &'static [&'static str],
}

const RUST: LangDef = LangDef {
    name: "rust",
    defs: &[
        ("function_item", "fn"),
        ("struct_item", "struct"),
        ("enum_item", "enum"),
        ("union_item", "union"),
        ("trait_item", "trait"),
        ("mod_item", "mod"),
        ("const_item", "const"),
        ("static_item", "static"),
        ("type_item", "type"),
        ("macro_definition", "macro"),
        ("impl_item", "impl"),
    ],
    import_kinds: &["use_declaration"],
};

const PYTHON: LangDef = LangDef {
    name: "python",
    defs: &[
        ("function_definition", "def"),
        ("class_definition", "class"),
    ],
    import_kinds: &["import_statement", "import_from_statement"],
};

const JS: LangDef = LangDef {
    name: "javascript",
    defs: &[
        ("function_declaration", "fn"),
        ("generator_function_declaration", "fn"),
        ("class_declaration", "class"),
        ("method_definition", "method"),
    ],
    import_kinds: &["import_statement"],
};

const TS: LangDef = LangDef {
    name: "typescript",
    defs: &[
        ("function_declaration", "fn"),
        ("generator_function_declaration", "fn"),
        ("class_declaration", "class"),
        ("abstract_class_declaration", "class"),
        ("method_definition", "method"),
        ("interface_declaration", "interface"),
        ("type_alias_declaration", "type"),
        ("enum_declaration", "enum"),
    ],
    import_kinds: &["import_statement"],
};

const GO: LangDef = LangDef {
    name: "go",
    defs: &[
        ("function_declaration", "fn"),
        ("method_declaration", "method"),
        ("type_spec", "type"),
    ],
    import_kinds: &["import_declaration"],
};

const JAVA: LangDef = LangDef {
    name: "java",
    defs: &[
        ("class_declaration", "class"),
        ("interface_declaration", "interface"),
        ("enum_declaration", "enum"),
        ("record_declaration", "record"),
        ("method_declaration", "method"),
        ("constructor_declaration", "ctor"),
    ],
    import_kinds: &["import_declaration"],
};

const CSHARP: LangDef = LangDef {
    name: "csharp",
    defs: &[
        ("class_declaration", "class"),
        ("interface_declaration", "interface"),
        ("struct_declaration", "struct"),
        ("enum_declaration", "enum"),
        ("record_declaration", "record"),
        ("namespace_declaration", "namespace"),
        ("method_declaration", "method"),
        ("constructor_declaration", "ctor"),
        ("property_declaration", "prop"),
        ("delegate_declaration", "delegate"),
    ],
    import_kinds: &["using_directive"],
};

const C: LangDef = LangDef {
    name: "c",
    defs: &[
        ("function_definition", "fn"),
        ("struct_specifier", "struct"),
        ("enum_specifier", "enum"),
        ("union_specifier", "union"),
        ("type_definition", "typedef"),
    ],
    import_kinds: &["preproc_include"],
};

const CPP: LangDef = LangDef {
    name: "cpp",
    defs: &[
        ("function_definition", "fn"),
        ("struct_specifier", "struct"),
        ("enum_specifier", "enum"),
        ("union_specifier", "union"),
        ("type_definition", "typedef"),
        ("class_specifier", "class"),
        ("namespace_definition", "namespace"),
        ("alias_declaration", "alias"),
    ],
    import_kinds: &["preproc_include"],
};

const LUA: LangDef = LangDef {
    name: "lua",
    defs: &[
        ("function_declaration", "fn"),
        ("function_definition", "fn"),
        ("variable_declaration", "var"),
    ],
    import_kinds: &[],
};

const BASH: LangDef = LangDef {
    name: "bash",
    defs: &[("function_definition", "fn")],
    import_kinds: &[],
};

const EMPTY: LangDef = LangDef {
    name: "empty",
    defs: &[],
    import_kinds: &[],
};

const JSON: LangDef = LangDef {
    name: "json",
    defs: &[],
    import_kinds: &[],
};
const TOML: LangDef = LangDef {
    name: "toml",
    defs: &[],
    import_kinds: &[],
};
const YAML: LangDef = LangDef {
    name: "yaml",
    defs: &[],
    import_kinds: &[],
};

/// Detect a supported language from a file path.
pub fn detect_lang(path: &str) -> Option<&'static str> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "js" | "mjs" | "cjs" | "jsx" => "javascript",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "go" => "go",
        "java" => "java",
        "cs" => "csharp",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => "cpp",
        "lua" => "lua",
        "sh" | "bash" | "zsh" => "bash",
        "json" => "json",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        "md" | "markdown" => "markdown",
        _ => return None,
    })
}

fn spec_for(lang: &str) -> &'static LangDef {
    match lang {
        "rust" => &RUST,
        "python" => &PYTHON,
        "javascript" => &JS,
        "typescript" | "tsx" => &TS,
        "go" => &GO,
        "java" => &JAVA,
        "csharp" => &CSHARP,
        "c" => &C,
        "cpp" => &CPP,
        "lua" => &LUA,
        "bash" => &BASH,
        "json" => &JSON,
        "toml" => &TOML,
        "yaml" => &YAML,
        _ => &EMPTY,
    }
}

fn language_for(lang: &str) -> Option<Language> {
    Some(match lang {
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "csharp" => tree_sitter_c_sharp::LANGUAGE.into(),
        "c" => tree_sitter_c::LANGUAGE.into(),
        "cpp" => tree_sitter_cpp::LANGUAGE.into(),
        "lua" => tree_sitter_lua::LANGUAGE.into(),
        "bash" => tree_sitter_bash::LANGUAGE.into(),
        "json" => tree_sitter_json::LANGUAGE.into(),
        "toml" => tree_sitter_toml_ng::LANGUAGE.into(),
        "yaml" => tree_sitter_yaml::LANGUAGE.into(),
        _ => return None,
    })
}

fn text_of(node: Node<'_>, src: &str) -> String {
    node.utf8_text(src.as_bytes()).unwrap_or("").to_string()
}

fn clean_name(raw: &str) -> String {
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() > 80 {
        let cut: String = collapsed.chars().take(77).collect();
        format!("{cut}...")
    } else {
        collapsed
    }
}

fn desc_name(node: Node<'_>, src: &str) -> Option<String> {
    if matches!(
        node.kind(),
        "identifier" | "field_identifier" | "type_identifier"
    ) {
        let t = clean_name(&text_of(node, src));
        if !t.is_empty() {
            return Some(t);
        }
    }
    if let Some(d) = node.child_by_field_name("declarator") {
        if let Some(n) = desc_name(d, src) {
            return Some(n);
        }
    }
    if let Some(n) = node.child_by_field_name("name") {
        let t = clean_name(&text_of(n, src));
        if !t.is_empty() {
            return Some(t);
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(n) = desc_name(child, src) {
            return Some(n);
        }
    }
    None
}

fn symbol_name(node: Node<'_>, src: &str, sym_kind: &str, lang: &str) -> Option<String> {
    // C/C++ function definitions carry the name inside the declarator field.
    if (lang == "c" || lang == "cpp") && node.kind() == "function_definition" {
        if let Some(d) = node.child_by_field_name("declarator") {
            if let Some(n) = desc_name(d, src) {
                return Some(n);
            }
        }
    }
    if sym_kind == "impl" {
        if let Some(t) = node.child_by_field_name("type") {
            let n = clean_name(&text_of(t, src));
            if !n.is_empty() {
                return Some(n);
            }
        }
    }
    if let Some(n) = node.child_by_field_name("name") {
        let t = clean_name(&text_of(n, src));
        if !t.is_empty() {
            return Some(t);
        }
    }
    desc_name(node, src).map(|s| clean_name(&s))
}

fn walk(
    node: Node<'_>,
    src: &str,
    def: &LangDef,
    stack: &mut Vec<String>,
    symbols: &mut Vec<SymbolInfo>,
    imports: &mut Vec<String>,
) {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        let kind = child.kind();
        if def.import_kinds.contains(&kind) {
            // Keep the whole import statement on one line (collapsed
            // whitespace) so multi-line imports stay resolvable.
            let text = text_of(child, src);
            let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !collapsed.is_empty() && imports.len() < 80 {
                let capped: String = collapsed.chars().take(400).collect();
                imports.push(capped);
            }
            continue;
        }
        let sym_kind = def
            .defs
            .iter()
            .find_map(|(node_kind, sym_kind)| (*node_kind == kind).then_some(*sym_kind));
        if let Some(sym_kind) = sym_kind {
            if let Some(name) = symbol_name(child, src, sym_kind, def.name) {
                let start_line = child.start_position().row as u32 + 1;
                let end_line = (child.end_position().row as u32 + 1).max(start_line);
                let parent = stack.last().cloned();
                symbols.push(SymbolInfo {
                    name: name.clone(),
                    kind: sym_kind.to_string(),
                    start_line,
                    end_line,
                    parent,
                });
                stack.push(name);
                walk(child, src, def, stack, symbols, imports);
                stack.pop();
                continue;
            }
        }
        walk(child, src, def, stack, symbols, imports);
    }
}

fn markdown_symbols(src: &str) -> Vec<SymbolInfo> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let lines: Vec<&str> = src.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('#') {
            let hashes = trimmed.chars().take_while(|c| *c == '#').count();
            let after = trimmed[hashes..].to_string();
            if after.starts_with(' ') || rest.starts_with('#') {
                let name = after.trim().trim_end_matches('#').trim().to_string();
                if !name.is_empty() && hashes <= 6 {
                    out.push(SymbolInfo {
                        name: clean_name(&name),
                        kind: format!("h{hashes}"),
                        start_line: idx as u32 + 1,
                        end_line: idx as u32 + 1,
                        parent: None,
                    });
                }
            }
        }
    }
    out
}

/// Parse a source file and return `(symbols, imports)`.
pub fn parse_source(lang: &str, src: &str) -> (Vec<SymbolInfo>, Vec<String>) {
    if lang == "markdown" {
        return (markdown_symbols(src), Vec::new());
    }
    let Some(language) = language_for(lang) else {
        return (Vec::new(), Vec::new());
    };
    let def = spec_for(lang);
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return (Vec::new(), Vec::new());
    }
    let Some(tree) = parser.parse(src, None) else {
        return (Vec::new(), Vec::new());
    };
    let mut symbols = Vec::new();
    let mut imports = Vec::new();
    let mut stack = Vec::new();
    walk(
        tree.root_node(),
        src,
        def,
        &mut stack,
        &mut symbols,
        &mut imports,
    );

    symbols.sort_by_key(|s| (s.start_line, s.end_line));
    symbols.dedup_by(|a, b| a.name == b.name && a.start_line == b.start_line && a.kind == b.kind);
    imports.dedup();
    (symbols, imports)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_common_languages() {
        assert_eq!(detect_lang("src/main.rs"), Some("rust"));
        assert_eq!(detect_lang("app.py"), Some("python"));
        assert_eq!(detect_lang("web/index.tsx"), Some("tsx"));
        assert_eq!(detect_lang("Game.gd"), None);
        assert_eq!(detect_lang("README.md"), Some("markdown"));
        assert_eq!(detect_lang("Makefile"), None);
    }

    #[test]
    fn rust_symbols_and_ranges() {
        let src = "use std::fmt;\nstruct App {\n    x: i32,\n}\nimpl App {\n    fn run(&self) -> i32 {\n        self.x\n    }\n}\nfn main() {\n    println!(\"hi\");\n}\n";
        let (syms, imports) = parse_source("rust", src);
        let names: Vec<(&str, &str)> = syms
            .iter()
            .map(|s| (s.kind.as_str(), s.name.as_str()))
            .collect();
        assert!(names.contains(&("struct", "App")));
        assert!(names.contains(&("impl", "App")));
        assert!(names.contains(&("fn", "run")));
        assert!(names.contains(&("fn", "main")));
        let run = syms.iter().find(|s| s.name == "run").expect("run symbol");
        assert_eq!(run.start_line, 6);
        assert_eq!(run.end_line, 8);
        assert_eq!(run.parent.as_deref(), Some("App"));
        let main = syms.iter().find(|s| s.name == "main").expect("main symbol");
        assert_eq!(main.start_line, 10);
        assert_eq!(main.end_line, 12);
        assert!(imports.iter().any(|i| i.contains("use std::fmt")));
    }

    #[test]
    fn python_symbols_nested() {
        let src =
            "import os\nclass Svc:\n    def run(self):\n        return 1\n\ndef top():\n    pass\n";
        let (syms, imports) = parse_source("python", src);
        assert!(syms.iter().any(|s| s.kind == "class" && s.name == "Svc"));
        let run = syms.iter().find(|s| s.name == "run").expect("run");
        assert_eq!(run.parent.as_deref(), Some("Svc"));
        assert_eq!(run.start_line, 3);
        assert_eq!(run.end_line, 4);
        assert!(syms.iter().any(|s| s.name == "top" && s.kind == "def"));
        assert!(imports.iter().any(|i| i.contains("import os")));
    }

    #[test]
    fn typescript_symbols() {
        let src = "import { x } from './x';\nexport interface User { id: number }\nexport class Store {\n  list(): User[] { return []; }\n}\nexport function make(): Store { return new Store(); }\n";
        let (syms, imports) = parse_source("typescript", src);
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"User"), "interface missing: {names:?}");
        assert!(names.contains(&"Store"), "class missing: {names:?}");
        assert!(names.contains(&"list"), "method missing: {names:?}");
        assert!(names.contains(&"make"), "function missing: {names:?}");
        let list = syms.iter().find(|s| s.name == "list").expect("list");
        assert_eq!(list.parent.as_deref(), Some("Store"));
        assert!(imports.iter().any(|i| i.contains("./x")));
    }

    #[test]
    fn markdown_headings() {
        let src = "# Title\ntext\n## Sub\n```\n# not a heading\n```\n# Second\n";
        let (syms, _) = parse_source("markdown", src);
        let names: Vec<&str> = syms.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Title", "Sub", "Second"]);
        assert_eq!(syms[1].start_line, 3);
    }

    #[test]
    fn go_and_c_symbols_smoke() {
        let (go_syms, _) = parse_source(
            "go",
            "package main\nimport \"fmt\"\nfunc Add(a int, b int) int { return a + b }\ntype Point struct { X int }\n",
        );
        let go_names: Vec<&str> = go_syms.iter().map(|s| s.name.as_str()).collect();
        assert!(go_names.contains(&"Add"), "{go_names:?}");
        assert!(go_names.contains(&"Point"), "{go_names:?}");

        let (c_syms, _) = parse_source("c", "#include <stdio.h>\nint add(int a, int b) { return a + b; }\nstruct Point { int x; };\n");
        let c_names: Vec<&str> = c_syms.iter().map(|s| s.name.as_str()).collect();
        assert!(c_names.contains(&"add"), "{c_names:?}");
        assert!(c_names.contains(&"Point"), "{c_names:?}");
    }
}
