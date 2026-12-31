# ruqam-eye-map

**The project eye for AI coding agents.** A single Rust binary gives any coding agent (Claude Code,
Codex, OpenCode, Cursor, Gemini CLI, Windsurf, Cline, Copilot, or any MCP client) a live map of the
whole project, kept fresh by a background watcher — without spending agent tokens on indexing and
without binding the tool to any one agent or editor.

- One command at project start: `ruqam-eye-map ensure` → the whole project is indexed in the background.
- A zero-token watcher keeps the map fresh after every add, edit and delete.
- The cache lives **inside the project** (`.ruqam-eye-map/`), ignored by git, and survives restarts
  and weeks away, so reopening a project is a warm start with a delta scan.
- Agents query the map with one MCP tool, `eye`: `map`, `outline`, `find`, `slice`, `refs`, `impact`.
  Every answer is compact and comes with its precision labelled honestly.

## How it works

```
agent ──MCP stdio──▶ ruqam-eye-map mcp ──TCP 127.0.0.1──▶ ruqam-eye-map __daemon (one per project)
                                                             │  watcher: notify (ReadDirectoryChangesW / inotify / FSEvents)
                                                             │  index:   tree-sitter (14 languages + markdown)
                                                             └  cache:   .ruqam-eye-map/index.json (atomic), daemon.json, daemon.log
```

- **Background first index.** `ensure` (or the MCP server's startup thread) starts the daemon once.
  The daemon loads the cached index, reconciles it against the disk (mtime + size) and re-parses
  only what changed.
- **Fresh answers, not stale ones.** Every query passes a read-your-writes barrier: the daemon
  reconciles with the disk before answering, so an edit made a millisecond ago is already visible.
  The watcher additionally keeps the index warm in the background without any query.
- **No token cost for indexing.** Parsing happens in the daemon; the agent only receives the answer
  to the query it asked.
- **One small line, not a dump.** `ensure` prints a single status line (about 20 tokens). Nothing is
  injected into the agent's context automatically; the rule block installed by `setup` is three
  sentences.

## Install

Prebuilt binaries (Windows, macOS, Linux; x64 and arm64) are attached to GitHub Releases.

**From source** (needs a current stable Rust toolchain; tested with 1.99):

```bash
cargo install --path .          # or: cargo install --git https://github.com/hamode2020/ruqam-eye-map
# or build a single binary:
cargo build --release           # target/release/ruqam-eye-map(.exe)
```

`install/install.ps1` (Windows) and `install/install.sh` (macOS/Linux) download the release binary
into `~/.local/bin`. They take the repository slug as a parameter (`-Repo owner/name`).

## Quick start

```bash
cd my-project
ruqam-eye-map ensure           # once: starts the watcher, prints "ready in N ms · files: … · symbols: …"
ruqam-eye-map map              # whole-project map (6 KB budget by default, ≈1500 tokens)
ruqam-eye-map outline src/main.rs
ruqam-eye-map find parse_cfg
ruqam-eye-map slice src/main.rs --symbol parse_cfg
ruqam-eye-map refs parse_cfg            # tiers: [decl] [same-file] [import] [inferred] [ambiguous]
ruqam-eye-map impact parse_cfg
ruqam-eye-map refs parse_cfg --lsp      # optional: exact references from a local language server
```

`ruqam-eye-map run "map --budget 900"` runs the same compact command strings the MCP tool accepts.
`--json` gives machine-readable output for every query.

### Connect your agent (once per machine)

```bash
ruqam-eye-map setup              # prints the exact plan; writes nothing until you add --yes
ruqam-eye-map setup --yes        # registers MCP server + rule block in detected agents
ruqam-eye-map setup --yes --hooks            # plus the Claude Code PreToolUse guard (fail-open)
ruqam-eye-map setup --project --yes          # project-local config files instead of user-level ones
ruqam-eye-map unsetup --yes                  # removes exactly what setup added
```

`setup` auto-detects installed agents by their config directories, backs up every file it touches
to `<file>.ruqam-eye-map.bak` once, and is idempotent (our entries are marker-delimited or keyed by
server name `ruqam-eye-map`). Pick agents explicitly with `--agents claude,codex,cursor`, or target
all of them with `--all`. Per-agent paths and manual snippets are in [docs/agents.md](docs/agents.md).

| Agent | MCP config (user scope) | Rules file (user scope) |
|---|---|---|
| Claude Code | `~/.claude.json` → `mcpServers` | `~/.claude/CLAUDE.md` (+ optional hook in `~/.claude/settings.json`) |
| Codex | `~/.codex/config.toml` → `[mcp_servers.ruqam-eye-map]` | `~/.codex/AGENTS.md` |
| OpenCode | `~/.config/opencode/opencode.json` → `mcp` | `~/.config/opencode/AGENTS.md` |
| Cursor | `~/.cursor/mcp.json` → `mcpServers` | `~/.cursor/rules/ruqam-eye-map.mdc` |
| Gemini CLI | `~/.gemini/settings.json` → `mcpServers` | `~/.gemini/GEMINI.md` |
| Windsurf | `~/.codeium/windsurf/mcp_config.json` | `~/.codeium/windsurf/memories/global_rules.md` |
| Cline | `%APPDATA%/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` | `~/Documents/Cline/Rules/ruqam-eye-map.md` |
| VS Code / Copilot | `%APPDATA%/Code/User/mcp.json` → `servers` | project only: `.github/copilot-instructions.md` |

The MCP server is launched with `ruqam-eye-map mcp` and uses the directory the agent was started in
as the project root (pass `--root <dir>` to pin it; if the client advertises a single MCP root, the
server follows it). Once the agent is restarted it sees the `eye` tool:

```
eye("map")                                 → project map: languages, commands, tree, symbols
eye("outline src/app.py")                  → symbols with exact line ranges
eye("find Store")                          → symbol search
eye("slice src/app.py --symbol Store")     → exact source of one symbol
eye("refs Store")                          → every occurrence with a provenance tier
eye("impact Store")                        → references grouped by file with tiers
eye("refs Store --lsp")                    → optional exact references from a local language server
eye("status")                              → daemon and index status
```

### Optional guard hook (Claude Code)

`setup --hooks` adds a `PreToolUse` hook for `Read|Grep|Glob|LS|NotebookRead`. Until the agent has
called `eye` in that session, the first two attempts of those tools are blocked with a one-line
instruction to call `eye("map")`; after that the guard steps aside (fail-open), stays silent for
projects that never started the eye, and `RUQAM_EYE_GUARD=0` disables it entirely. `unsetup` removes it.

## Precision: what the answers can and cannot prove

The tool is honest about the ceiling of syntax-level analysis:

| Level | Tag | Status in v0.2 |
|---|---|---|
| Symbols, kinds, exact line ranges from tree-sitter grammars | syntax | **exact** — 14 languages + markdown headings |
| Definition site, same-file uses, import-linked files | linked | implemented — `refs`/`impact` tag each hit `[decl]`, `[same-file]` or `[import]` |
| Name match with one definition / several definitions and no import link | candidate | implemented — tagged `[inferred]` / `[ambiguous]` (name-match only) |
| Optional local language server tier (`--lsp`) | lsp | implemented — opt-in, timeout-bounded, cached per generation, falls back with a note |

**Reference tiers.** `refs` and `impact` parse import statements per language and resolve them to
indexed files:

- Python: `from pkg.mod import name [as alias]`, `import pkg.mod`, relative imports, wildcards.
- JavaScript / TypeScript: `import { a, b as c } from './x'`, default, namespace and side-effect
  forms, extension and `/index` resolution.
- Rust: `use crate::…`, `use super::…`, `use self::…`, brace groups, globs, `as` aliases.
- Go: quoted import paths matched to package directories.
- C / C++: `#include "header"` resolved relative to the file, the project root, or by suffix.
- Java: type imports, static imports, wildcard package imports.
- C#: `using` namespace directives matched to file names or symbol parents.

A hit is `[decl]` at the definition site, `[same-file]` when the file defines that name,
`[import]` when an import statement of the file resolves to a defining file, and otherwise
`[inferred]` (one definition file) or `[ambiguous]` (several). The first three are linked by
syntax; the last two are explicitly name-match candidates and should be verified with `slice`.

**Exact tier (`--lsp`).** `refs <name> --lsp` / `impact <name> --lsp` start a local language server
for the definition's language, open the definition file, ask for `textDocument/references`, and
report exact locations. Defaults: `rust-analyzer`, `pyright-langserver --stdio`,
`typescript-language-server --stdio`, `gopls`, `clangd`, `jdtls`, `csharp-ls`,
`lua-language-server`, `bash-language-server start`. Override per language with
`RUQAM_EYE_LSP_<LANG>` (for example `RUQAM_EYE_LSP_RUST="rust-analyzer"`); quote paths with
spaces. `RUQAM_EYE_LSP_TIMEOUT_MS` bounds a request (default 20000). Results are cached per index
generation. If the server is missing or times out, the answer falls back to the syntax tiers and
says so in a note.

Not covered: Luau, shaders, Godot `.tscn`, Unreal macros; dynamic dispatch, reflection, generated
or minified files; files over 1 MB; projects over 20,000 supported files. Binary and dependency
folders (`node_modules`, `target`, `dist`, `build`, `venv`, `.git`, …) are skipped. Import
resolution is syntax-level, not a type checker; type-directed binding stays on the roadmap.

## Privacy and footprint

- The index lives in `<project>/.ruqam-eye-map/` — inside the project, ignored by git via its own
  `.gitignore` (`*`). Nothing is sent anywhere; the daemon listens on `127.0.0.1` on an ephemeral
  port and requires a random per-launch token written to `.ruqam-eye-map/daemon.json`.
- `ruqam-eye-map clean` stops the watcher and removes the cache directory. `ruqam-eye-map stop`
  only stops the watcher; the cache stays for a warm start.
- The daemon exits after 30 minutes without queries (override with `RUQAM_EYE_IDLE_SECS`).
- The release binary is about 19 MB (all 14 tree-sitter grammars are compiled in). The cache is
  roughly 1–5% of the indexed source size.

## Environment variables

| Variable | Effect |
|---|---|
| `RUQAM_EYE_ROOT` | Default project root when `--root` is not given |
| `RUQAM_EYE_IDLE_SECS` | Daemon idle timeout (default `1800`, minimum 3) |
| `RUQAM_EYE_GUARD` | `0` disables the Claude Code guard hook |
| `RUQAM_EYE_LSP_<LANG>` | Language server command for `--lsp` (e.g. `RUQAM_EYE_LSP_RUST="rust-analyzer"`) |
| `RUQAM_EYE_LSP_TIMEOUT_MS` | Timeout for an `--lsp` request (default `20000`, clamped 1–120 s) |

## Repository layout

```
src/
  main.rs      CLI (clap): ensure, map, outline, find, refs, slice, file, impact, status, stop, clean, run, mcp, setup, unsetup, hook
  lib.rs       module root
  model.rs     persisted data model (schema version, FileInfo, SymbolInfo)
  lang.rs      language detection + tree-sitter symbol extraction
  index.rs     scanning, incremental reconcile, atomic cache writes
  daemon.rs    per-project daemon: loopback TCP + token auth, watcher, read-your-writes barrier
  query.rs     compact renderers for every query and the JSON variants
  resolve.rs   syntax-level reference tiers: import parsing + module resolution per language
  lsp.rs       optional local language-server tier (`--lsp`): JSON-RPC over stdio, timeout, cache
  proto.rs     request/response types and the compact command parser
  commands.rs  shared compact-command dispatcher
  mcp.rs       MCP stdio server (one `eye` tool)
  setup.rs     agent adapters: MCP config + rule block + guard hook, install and uninstall
  hook.rs      PreToolUse guard (fail-open)
tests/
  cli_e2e.rs   end-to-end: real daemon, freshness, MCP roundtrip, guard, setup
docs/agents.md per-agent configuration and manual snippets
install/       install.ps1, install.sh
.github/workflows/release.yml
```

## Development

```bash
cargo test          # unit tests + end-to-end tests (spawns the real binary and daemon)
cargo build --release
```

## Roadmap

- Type-directed binding on top of the syntax-level import tiers (method calls on inferred types,
  re-exports, workspace-aware module graphs).
- Incremental tree-sitter re-parsing (`tree.edit`) and a compact binary index format.
- Per-agent hook adapters for harnesses beyond Claude Code.
- Persistent language-server pool (servers are currently started per cached request).

## License

MIT — see [LICENSE](LICENSE).
