//! Wire protocol shared by the CLI client and the background daemon.

use serde::{Deserialize, Serialize};

pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_MAP_BUDGET: usize = 6000;

fn default_budget() -> usize {
    DEFAULT_MAP_BUDGET
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Query {
    Status,
    Map {
        #[serde(default = "default_budget")]
        budget: usize,
    },
    Outline {
        file: String,
    },
    Find {
        pattern: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    Refs {
        name: String,
        #[serde(default)]
        lsp: bool,
    },
    Slice {
        file: String,
        #[serde(default)]
        symbol: Option<String>,
        #[serde(default)]
        start: Option<u32>,
        #[serde(default)]
        end: Option<u32>,
    },
    File {
        file: String,
        start: u32,
        end: u32,
    },
    Impact {
        name: String,
        #[serde(default)]
        lsp: bool,
    },
    Stop,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Request {
    pub token: String,
    pub query: Query,
    #[serde(default)]
    pub json: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Response {
    pub ok: bool,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DaemonInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
    pub version: String,
    pub started_ms: u64,
}

/// Split a command line into words, honouring single and double quotes.
pub fn split_command(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for ch in input.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    cur.push(ch);
                }
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    any = true;
                } else if ch.is_whitespace() {
                    if any || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        any = false;
                    }
                } else {
                    cur.push(ch);
                }
            }
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Parse a compact MCP command string into a `Query`.
pub fn parse_command(input: &str) -> Result<Query, String> {
    let words = split_command(input);
    let Some(head) = words.first() else {
        return Err("empty command; try: map | outline <file> | find <name> | refs <name> | slice <file> --symbol <name> | file <file> <a>-<b> | impact <name> | status".into());
    };
    let args = &words[1..];
    let pos = |i: usize| args.get(i).cloned();
    match head.as_str() {
        "map" => {
            let mut budget = DEFAULT_MAP_BUDGET;
            let mut i = 0;
            while i < args.len() {
                if args[i] == "--budget" {
                    if let Some(v) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                        budget = v.clamp(200, 60_000);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            Ok(Query::Map { budget })
        }
        "outline" | "o" => pos(0)
            .map(|file| Query::Outline { file })
            .ok_or_else(|| "usage: outline <file>".into()),
        "find" | "f" => {
            let pattern = pos(0).ok_or_else(|| "usage: find <pattern> [--limit N]".to_string())?;
            let mut limit = None;
            let mut i = 1;
            while i < args.len() {
                if args[i] == "--limit" {
                    limit = args.get(i + 1).and_then(|s| s.parse::<usize>().ok());
                    i += 2;
                } else {
                    i += 1;
                }
            }
            Ok(Query::Find { pattern, limit })
        }
        "refs" | "r" => pos(0)
            .map(|name| Query::Refs {
                name,
                lsp: args.iter().any(|a| a == "--lsp"),
            })
            .ok_or_else(|| "usage: refs <symbol> [--lsp]".into()),
        "impact" | "i" => pos(0)
            .map(|name| Query::Impact {
                name,
                lsp: args.iter().any(|a| a == "--lsp"),
            })
            .ok_or_else(|| "usage: impact <symbol> [--lsp]".into()),
        "slice" | "s" => {
            let file = pos(0).ok_or_else(|| "usage: slice <file> --symbol <name> | slice <file> <start>-<end>".to_string())?;
            let mut symbol = None;
            let mut start = None;
            let mut end = None;
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--symbol" => {
                        symbol = args.get(i + 1).cloned();
                        i += 2;
                    }
                    "--start" => {
                        start = args.get(i + 1).and_then(|s| s.parse::<u32>().ok());
                        i += 2;
                    }
                    "--end" => {
                        end = args.get(i + 1).and_then(|s| s.parse::<u32>().ok());
                        i += 2;
                    }
                    other => {
                        if let Some((a, b)) = other.split_once('-') {
                            if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                                start = Some(a);
                                end = Some(b);
                            }
                        }
                        i += 1;
                    }
                }
            }
            Ok(Query::Slice { file, symbol, start, end })
        }
        "file" => {
            let file = pos(0).ok_or_else(|| "usage: file <file> <start>-<end>".to_string())?;
            let range = pos(1).unwrap_or_else(|| "1-40".to_string());
            let (a, b) = range
                .split_once('-')
                .ok_or_else(|| "range must look like 10-40".to_string())?;
            let start = a.parse::<u32>().map_err(|_| "bad start line".to_string())?;
            let end = b.parse::<u32>().map_err(|_| "bad end line".to_string())?;
            Ok(Query::File { file, start, end })
        }
        "status" | "st" => Ok(Query::Status),
        other => Err(format!(
            "unknown command '{other}'; try: map | outline <file> | find <name> | refs <name> | slice <file> --symbol <name> | file <file> <a>-<b> | impact <name> | status"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_map_with_budget() {
        assert_eq!(
            parse_command("map --budget 900"),
            Ok(Query::Map { budget: 900 })
        );
        assert_eq!(
            parse_command("map"),
            Ok(Query::Map {
                budget: DEFAULT_MAP_BUDGET
            })
        );
    }

    #[test]
    fn parses_lsp_flag_on_refs_and_impact() {
        assert_eq!(
            parse_command("refs start --lsp"),
            Ok(Query::Refs {
                name: "start".into(),
                lsp: true
            })
        );
        assert_eq!(
            parse_command("impact start"),
            Ok(Query::Impact {
                name: "start".into(),
                lsp: false
            })
        );
        let legacy: Query =
            serde_json::from_str(r#"{"kind":"refs","name":"x"}"#).expect("legacy json");
        assert_eq!(
            legacy,
            Query::Refs {
                name: "x".into(),
                lsp: false
            }
        );
    }

    #[test]
    fn parses_quoted_arguments() {
        let q = parse_command("outline \"my dir/a b.py\"").expect("parse");
        assert_eq!(
            q,
            Query::Outline {
                file: "my dir/a b.py".into()
            }
        );
    }

    #[test]
    fn parses_slice_and_file_ranges() {
        let q = parse_command("slice src/a.rs --symbol run").expect("parse");
        assert_eq!(
            q,
            Query::Slice {
                file: "src/a.rs".into(),
                symbol: Some("run".into()),
                start: None,
                end: None
            }
        );
        let q = parse_command("file src/a.rs 10-20").expect("parse");
        assert_eq!(
            q,
            Query::File {
                file: "src/a.rs".into(),
                start: 10,
                end: 20
            }
        );
        assert!(parse_command("nope").is_err());
    }
}
