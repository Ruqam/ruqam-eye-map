//! ruqam-eye-map command line: the single binary that carries the eye, its MCP
//! server, the guard hook and the installer.

use anyhow::Result;
use clap::{Parser, Subcommand};
use ruqam_eye_map::commands::{clean, execute_compact, PRECISION};
use ruqam_eye_map::daemon::{canonical_root, ensure_daemon, query_or_start, stop_daemon};
use ruqam_eye_map::hook;
use ruqam_eye_map::mcp;
use ruqam_eye_map::proto::Query;
use ruqam_eye_map::setup::{self, Scope};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "ruqam-eye-map",
    version,
    about = "The project eye for AI coding agents: a persistent, always-fresh code map served from a zero-token background watcher.",
    after_help = "Typical use: run `ruqam-eye-map ensure` once at project start, then query with map/outline/find/slice/refs/impact.\nAgents use the same commands through the MCP server: `ruqam-eye-map mcp`."
)]
struct Cli {
    /// Project root (default: current directory, or $RUQAM_EYE_ROOT)
    #[arg(long, global = true)]
    root: Option<PathBuf>,
    /// Machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start the background watcher and index the whole project (idempotent, prints one line)
    Ensure,
    /// Whole-project map within a byte budget (default 6000 bytes, about 1500 tokens)
    Map {
        #[arg(long, default_value_t = 6000)]
        budget: usize,
    },
    /// Symbols of one file with exact line ranges
    Outline { file: String },
    /// Search symbol names (exact, prefix, then substring)
    Find {
        pattern: String,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Every occurrence of a name with provenance tiers (decl/same-file/import/inferred/ambiguous)
    Refs {
        name: String,
        /// Ask the local language server for exact references (optional, timeout-bounded)
        #[arg(long)]
        lsp: bool,
    },
    /// Exact source of one symbol or line range
    Slice {
        file: String,
        #[arg(long)]
        symbol: Option<String>,
        #[arg(long)]
        start: Option<u32>,
        #[arg(long)]
        end: Option<u32>,
    },
    /// Source lines of a file range, e.g. 10-40
    File { file: String, range: String },
    /// References to a name grouped by file, with provenance tiers
    Impact {
        name: String,
        /// Ask the local language server for exact references (optional, timeout-bounded)
        #[arg(long)]
        lsp: bool,
    },
    /// Daemon and index status
    Status,
    /// Stop the watcher for this project
    Stop,
    /// Stop the watcher and delete .ruqam-eye-map/
    Clean,
    /// Run a compact command string (same syntax as the MCP `eye` tool)
    Run {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Serve the `eye` MCP tool on stdio for MCP-capable agents
    Mcp,
    /// Register the MCP server and rule block with detected agents (prints the plan; needs --yes to write)
    Setup {
        /// Write project-local config files instead of user-level ones
        #[arg(long)]
        project: bool,
        /// Comma-separated agents to target instead of auto-detected (claude,codex,opencode,cursor,gemini,windsurf,cline,vscode,generic)
        #[arg(long)]
        agents: Option<String>,
        /// Register the Claude Code PreToolUse guard hook (fail-open)
        #[arg(long)]
        hooks: bool,
        /// Target every known agent
        #[arg(long)]
        all: bool,
        /// Show the plan and write nothing
        #[arg(long)]
        dry_run: bool,
        /// Apply the plan
        #[arg(long)]
        yes: bool,
    },
    /// Remove the MCP server, rule block and hook that setup added
    Unsetup {
        #[arg(long)]
        project: bool,
        #[arg(long)]
        agents: Option<String>,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Explain what answers can and cannot prove (precision ladder)
    Precision,
    /// Hooks invoked by agent harnesses
    Hook {
        #[command(subcommand)]
        cmd: HookCmd,
    },
    #[command(name = "__daemon", hide = true)]
    Daemon {
        #[arg(long)]
        root: PathBuf,
    },
}

#[derive(Subcommand)]
enum HookCmd {
    /// Claude Code PreToolUse guard: blocks the first Read/Grep/Glob until the `eye` tool was called
    Guard {
        #[arg(long, default_value = "claude")]
        agent: String,
    },
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = run(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn resolve_root(arg: &Option<PathBuf>) -> Result<PathBuf> {
    let p = arg
        .clone()
        .or_else(|| std::env::var_os("RUQAM_EYE_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    canonical_root(&p)
}

fn print_plan(title: &str, ops: &[setup::Op]) {
    println!("{title}");
    for op in ops {
        println!(
            "  [{}] {:<8} {}  — {}",
            op.agent,
            op.label,
            op.path.display(),
            op.detail
        );
    }
}

fn run(cli: Cli) -> Result<()> {
    let exe = std::env::current_exe()?;
    match cli.cmd {
        Cmd::Daemon { root } => ruqam_eye_map::daemon::run_daemon(root),
        Cmd::Mcp => {
            let root = resolve_root(&cli.root)?;
            mcp::run_mcp(root)
        }
        Cmd::Hook { cmd } => match cmd {
            HookCmd::Guard { agent } => std::process::exit(hook::guard(&agent)),
        },
        Cmd::Precision => {
            println!("{PRECISION}");
            Ok(())
        }
        Cmd::Setup {
            project,
            agents,
            hooks,
            all,
            dry_run,
            yes,
        } => {
            let scope = if project {
                Scope::Project
            } else {
                Scope::Global
            };
            let project_root = if project {
                resolve_root(&cli.root)?
            } else {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            };
            let home = setup::home_dir();
            let ops = setup::plan(&project_root, &home, scope, agents.as_deref(), all, hooks);
            if ops.is_empty() {
                println!(
                    "No agent matched. Use --all or --agents claude,codex,opencode,cursor,gemini,windsurf,cline,vscode,generic."
                );
                return Ok(());
            }
            print_plan(
                &format!(
                    "ruqam-eye-map setup plan ({} scope, binary: {})",
                    if project { "project" } else { "user" },
                    exe.display()
                ),
                &ops,
            );
            if dry_run {
                println!("\ndry run: nothing written.");
                return Ok(());
            }
            if !yes {
                println!(
                    "\n{} change(s) planned. Re-run with --yes to apply; existing files are backed up to <file>.ruqam-eye-map.bak first.",
                    ops.len()
                );
                return Ok(());
            }
            let results = setup::apply(&ops, &exe);
            let mut failed = 0;
            for (path, res) in &results {
                match res {
                    Ok(msg) => println!("  ok    {} — {msg}", path.display()),
                    Err(e) => {
                        failed += 1;
                        println!("  FAIL  {} — {e}", path.display());
                    }
                }
            }
            if failed > 0 {
                anyhow::bail!("{failed} step(s) failed; see messages above");
            }
            println!("\nDone. Open (or restart) an agent in a project and ask it to call the `eye` tool (map).");
            Ok(())
        }
        Cmd::Unsetup {
            project,
            agents,
            all,
            dry_run,
            yes,
        } => {
            let scope = if project {
                Scope::Project
            } else {
                Scope::Global
            };
            let project_root = if project {
                resolve_root(&cli.root)?
            } else {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            };
            let home = setup::home_dir();
            let ops = setup::plan(&project_root, &home, scope, agents.as_deref(), all, true);
            print_plan("ruqam-eye-map unsetup plan", &ops);
            if dry_run {
                println!("\ndry run: nothing removed.");
                return Ok(());
            }
            if !yes {
                println!("\nRe-run with --yes to remove the entries above.");
                return Ok(());
            }
            for (path, res) in setup::remove(&ops) {
                match res {
                    Ok(msg) => println!("  ok    {} — {msg}", path.display()),
                    Err(e) => println!("  FAIL  {} — {e}", path.display()),
                }
            }
            Ok(())
        }
        Cmd::Run { command } => {
            let root = resolve_root(&cli.root)?;
            let text = execute_compact(&root, &exe, &command.join(" "), cli.json);
            println!("{text}");
            Ok(())
        }
        Cmd::Ensure => {
            let root = resolve_root(&cli.root)?;
            let line = ensure_daemon(&root, &exe, true)?;
            println!("{line}");
            Ok(())
        }
        Cmd::Stop => {
            let root = resolve_root(&cli.root)?;
            match stop_daemon(&root) {
                Ok(t) => println!("{t}"),
                Err(_) => println!("not running"),
            }
            Ok(())
        }
        Cmd::Clean => {
            let root = resolve_root(&cli.root)?;
            println!("{}", clean(&root));
            Ok(())
        }
        other => {
            let root = resolve_root(&cli.root)?;
            let query = match other {
                Cmd::Map { budget } => Query::Map { budget },
                Cmd::Outline { file } => Query::Outline { file },
                Cmd::Find { pattern, limit } => Query::Find { pattern, limit },
                Cmd::Refs { name, lsp } => Query::Refs { name, lsp },
                Cmd::Slice {
                    file,
                    symbol,
                    start,
                    end,
                } => Query::Slice {
                    file,
                    symbol,
                    start,
                    end,
                },
                Cmd::File { file, range } => {
                    let (a, b) = range.split_once('-').unwrap_or(("", ""));
                    let parse = |s: &str, what: &str| -> Result<u32> {
                        s.trim().parse::<u32>().map_err(|_| {
                            anyhow::anyhow!("bad {what} in range '{range}' (expected e.g. 10-40)")
                        })
                    };
                    Query::File {
                        file,
                        start: parse(a, "start line")?,
                        end: parse(b, "end line")?,
                    }
                }
                Cmd::Impact { name, lsp } => Query::Impact { name, lsp },
                Cmd::Status => Query::Status,
                _ => unreachable!("handled above"),
            };
            let text = query_or_start(&root, &exe, &query, cli.json)?;
            println!("{text}");
            Ok(())
        }
    }
}
