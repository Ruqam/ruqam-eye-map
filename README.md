<p align="center">
  <img src="assets/icon.png" alt="ruqam-eye-map icon" width="120" height="120">
</p>

<h1 align="center">ruqam-eye-map</h1>

<p align="center">
  <strong>The project eye for AI coding agents.</strong><br>
  A live map of the whole project, kept fresh by a background watcher —<br>
  without spending a single agent token on indexing.
</p>

<p align="center">
  <a href="https://github.com/Ruqam/ruqam-eye-map/releases/latest"><img src="https://img.shields.io/github/v/release/Ruqam/ruqam-eye-map?style=flat-square&color=22d3ee" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-34d399?style=flat-square" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/rust-1.99%2B-orange?style=flat-square" alt="Rust 1.99+">
  <img src="https://img.shields.io/badge/protocol-MCP-0ea5e9?style=flat-square" alt="Model Context Protocol">
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-7c3aed?style=flat-square" alt="Windows, macOS, Linux">
</p>

<p align="center">
  <img src="assets/how-it-works.png" alt="How ruqam-eye-map works: an agent calls the eye MCP tool, which talks over loopback to a per-project background daemon that watches files, parses them with tree-sitter, and writes an atomic cache in .ruqam-eye-map/ — answered from a live project map." width="900">
</p>

One Rust binary is a local **MCP server** that gives **any** coding agent — Claude Code, Codex,
OpenCode, Cursor, Gemini CLI, Windsurf, Cline, Copilot, or any MCP client — a live **code map** of
the whole project and keeps it fresh in the background. No agent-specific plugin, no external
service, no index build paid for in tokens.

---

## Why ruqam-eye-map?

- **Zero tokens for indexing.** Parsing happens in a background daemon. The agent only receives the
  compact answer to the question it actually asked.
- **Fresh answers, not stale ones.** Every query passes a read-your-writes barrier: an edit made a
  millisecond ago is already visible. A file watcher keeps the map warm between queries too.
- **Warm start, inside the project.** The cache lives in `<project>/.ruqam-eye-map/` (ignored by
  git) and survives restarts and weeks away. Reopening a project is a delta scan, not a re-index.
- **Honest about precision.** Every reference hit is labelled `[decl]`, `[same-file]`, `[import]`,
  `[inferred]` or `[ambiguous]` — so you know what is proven by syntax and what is a candidate.
- **Agent-agnostic by design.** One binary, one `setup` command, eight agent adapters, one MCP tool
  named `eye`. Nothing in the repo depends on any particular agent vendor.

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

### Install

Prebuilt binaries are attached to
[GitHub Releases](https://github.com/Ruqam/ruqam-eye-map/releases/latest):
Windows x64, Linux x64, and macOS (Intel and Apple Silicon).

From a clone of this repository:

```powershell
# Windows (PowerShell)
powershell -ExecutionPolicy Bypass -File install\install.ps1
```

```bash
# macOS / Linux
sh install/install.sh
```

Both scripts download the latest release binary into `~/.local/bin` (override with `-InstallDir`
on Windows or `INSTALL_DIR=...` on Unix). `install.sh` reads the `REPO` and `VERSION` environment
variables; `install.ps1` accepts `-Repo` and `-Version`.

**From source** (needs a current stable Rust toolchain; tested with 1.99):

```bash
cargo install --path .          # or: cargo install --git https://github.com/Ruqam/ruqam-eye-map
# or build a single binary:
cargo build --release           # target/release/ruqam-eye-map(.exe)
```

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

A hit is `[decl]` at the definition site, `[same-file]` when the file defines that name, `[import]`
when an import statement of the file resolves to a defining file, and otherwise `[inferred]` (one
definition file) or `[ambiguous]` (several). The first three are linked by syntax; the last two are
explicitly name-match candidates and should be verified with `slice`.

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

## FAQ

**Is ruqam-eye-map an MCP server?**
Yes. It is a local stdio MCP server launched as `ruqam-eye-map mcp`, exposing one tool, `eye`.
`ruqam-eye-map setup --yes` registers it with every detected agent and adds a three-sentence rule
block telling the agent to use it. Nothing is tied to a single editor or agent vendor.

**Which coding agents does it work with?**
Claude Code, Codex, OpenCode, Cursor, Gemini CLI, Windsurf, Cline and VS Code / Copilot through the
bundled adapters — or any MCP client manually. See [docs/agents.md](docs/agents.md) for per-agent
paths and snippets.

**Does indexing spend agent tokens?**
No. Parsing runs in the per-project background daemon, and the agent receives only the compact
answer to the query it asked. `ensure` prints a single status line (about 20 tokens), and nothing
is injected into the agent's context automatically besides the short rule block.

**Does it send my code anywhere?**
No. The index stays in `<project>/.ruqam-eye-map/`, the daemon listens only on `127.0.0.1` and
requires a random per-launch token, and no network service is involved.

**How accurate are the references?**
`refs` and `impact` label every hit: `[decl]`, `[same-file]` and `[import]` are linked by syntax,
while `[inferred]` and `[ambiguous]` are name-match candidates to verify with `slice`. The optional
`--lsp` tier asks a local language server for exact locations, is timeout-bounded and cached per
index generation, and falls back with a note. It is not a type checker.

**Which languages are supported?**
14 tree-sitter languages — Rust, Python, JavaScript and TypeScript (including TSX), Go, Java, C#, C,
C++, Lua, Bash, JSON, TOML and YAML — plus Markdown headings.

**Is it free?**
Yes, MIT licensed. Optional support is described under [Support the project](#support-the-project).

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
assets/        original icon, architecture diagram and support card (see assets/README.md)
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

## Support the project

`ruqam-eye-map` is free, MIT-licensed and maintained by
**Dr Mohammed Almahdi Hussein** at **Ruqam Software Solutions Company**. If it saves you tokens and
time, the best ways to help are:

- ⭐ **Star the repository** and share it with a developer who uses an AI coding agent.
- 💬 **Send feedback or ideas** on WhatsApp: [+964 771 984 3264](https://wa.me/9647719843264) —
  `wa.me/9647719843264`.
- 💚 **Donate in USDT on the TRC-20 (Tron) network** — works from any country with a crypto wallet
  or exchange, and can be withdrawn locally in Iraq:

```
TVUHq6rjJcFwYHos7q7UYKcSeQxSbU6dDz
```

<p align="center">
  <img src="assets/contact-donate.png" alt="Support ruqam-eye-map — donate USDT on the TRC-20 (Tron) network to TVUHq6rjJcFwYHos7q7UYKcSeQxSbU6dDz, or WhatsApp +964 771 984 3264" width="900">
</p>

> ⚠️ Send **only USDT on the TRC-20 (Tron) network** to this address. A transfer on any other
> network may be lost. Donations are voluntary and non-refundable.

---

## بالعربية

**ruqam-eye-map** أداة مفتوحة المصدر مكتوبة بلغة Rust تمنح أي وكيل برمجة بالذكاء الاصطناعي (Claude
Code، Codex، OpenCode، Cursor، Gemini CLI وغيرها) خريطة حيّة للمشروع كله، تحدّثها مراقبة ملفات تعمل
في الخلفية — دون صرف رموز (tokens) على الفهرسة.

- أمر واحد للبدء: `ruqam-eye-map ensure`، ثم يبدأ الوكيل بسؤال أداة `eye` الواحدة: `map`، `outline`،
  `find`، `slice`، `refs`، `impact`.
- كل نتيجة مرجع تُصنَّف بصدق: `[decl]`، `[same-file]`، `[import]`، `[inferred]`، `[ambiguous]`، مع
  طبقة اختيارية `--lsp` لدقة أعلى.
- الفهرسة تعمل محلياً داخل `.ruqam-eye-map/` في مشروعك ولا يُرسل أي شيء إلى الخارج.
- التثبيت وربط الوكلاء مشروحان بالأعلى، وكل شيء تحت رخصة MIT.

**الدعم والتواصل:** واتساب [+964 771 984 3264](https://wa.me/9647719843264) — والتبرع بعملة
**USDT على شبكة TRC-20 (Tron)** إلى العنوان:

```
TVUHq6rjJcFwYHos7q7UYKcSeQxSbU6dDz
```

> أرسل **USDT على شبكة TRC-20 فقط**؛ أي شبكة أخرى قد تؤدي إلى فقدان المبلغ. التبرعات طوعية وغير قابلة
> للاسترداد.

## License

MIT — see [LICENSE](LICENSE). © Dr Mohammed Almahdi Hussein, Ruqam Software Solutions Company.
