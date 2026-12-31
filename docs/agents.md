# Connecting agents

`ruqam-eye-map setup` does all of this for you (dry-run first, `--yes` to apply, `unsetup --yes`
to undo). This page lists exactly what it writes, plus the manual equivalent for any MCP client.

Rule of thumb for every agent: the MCP server entry runs `ruqam-eye-map mcp` and the server uses the
directory the agent was started in as the project root. If your client starts servers from another
directory, add `--root <project>` to the args (`["mcp", "--root", "C:\\path\\to\\project"]`).

## Claude Code

- User scope: `~/.claude.json` → `mcpServers.ruqam-eye-map`; `~/.claude/CLAUDE.md` rule block.
- Project scope: `.mcp.json` → `mcpServers`; `CLAUDE.md`.

```json
{
  "mcpServers": {
    "ruqam-eye-map": { "command": "/path/to/ruqam-eye-map", "args": ["mcp"] }
  }
}
```

Guard hook (`setup --hooks`), written to `~/.claude/settings.json`:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Read|Grep|Glob|LS|NotebookRead",
        "hooks": [{ "type": "command", "command": "\"/path/to/ruqam-eye-map\" hook guard", "timeout": 5 }]
      }
    ]
  }
}
```

## Codex

- User scope: `~/.codex/config.toml` gets a marker-delimited table; `~/.codex/AGENTS.md` rule block.
- Project scope: `AGENTS.md` rule block (the table is global).

```toml
# >>> ruqam-eye-map
[mcp_servers.ruqam-eye-map]
command = "C:\\path\\to\\ruqam-eye-map.exe"
args = ["mcp"]
# <<< ruqam-eye-map
```

## OpenCode

- User scope: `~/.config/opencode/opencode.json` → `mcp.ruqam-eye-map`; `~/.config/opencode/AGENTS.md`.
- Project scope: `opencode.json`; `AGENTS.md`.

```json
{
  "mcp": {
    "ruqam-eye-map": {
      "type": "local",
      "command": ["/path/to/ruqam-eye-map", "mcp"],
      "enabled": true
    }
  }
}
```

If `opencode.json` contains comments (JSONC), `setup` will not rewrite it; add the entry above by hand.
`opencode.json` may live under `~/.config/opencode/` on every platform.

## Cursor

- `~/.cursor/mcp.json` (or `.cursor/mcp.json` in the project) → `mcpServers`.
- Rules: `.cursor/rules/ruqam-eye-map.mdc` (or `~/.cursor/rules/ruqam-eye-map.mdc`) with
  `alwaysApply: true` frontmatter and the block between the `ruqam-eye-map` markers.

```json
{
  "mcpServers": {
    "ruqam-eye-map": { "command": "/path/to/ruqam-eye-map", "args": ["mcp"] }
  }
}
```

## Gemini CLI

- `~/.gemini/settings.json` (or project `.gemini/settings.json`) → `mcpServers` (same shape as Claude).
- Rules: `~/.gemini/GEMINI.md` or `GEMINI.md`.

## Windsurf

- `~/.codeium/windsurf/mcp_config.json` → `mcpServers` (same shape as Claude).
- Rules: `~/.codeium/windsurf/memories/global_rules.md` or `.windsurfrules`.

## Cline

- `%APPDATA%/Code/User/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` → `mcpServers`.
- Rules: `~/Documents/Cline/Rules/ruqam-eye-map.md` or `.clinerules/ruqam-eye-map.md`.

## VS Code / Copilot

- `%APPDATA%/Code/User/mcp.json` or `.vscode/mcp.json` → `servers`:

```json
{
  "servers": {
    "ruqam-eye-map": { "type": "stdio", "command": "/path/to/ruqam-eye-map", "args": ["mcp"] }
  }
}
```

- Rules: project `.github/copilot-instructions.md` (global instructions are a VS Code setting).

## Any other agent

- **MCP capable:** register the stdio command `ruqam-eye-map mcp` however the client prefers.
- **No MCP:** add the rule block to the file the agent reads (or `AGENTS.md` at the project root)
  and let it call the CLI through its shell: `ruqam-eye-map ensure`, then `ruqam-eye-map map`,
  `ruqam-eye-map outline <file>`, and so on. The compact form is `ruqam-eye-map run "<command>"`.

The rule block:

```markdown
<!-- ruqam-eye-map:start -->
## Project eye (ruqam-eye-map)

The `eye` MCP tool (server `ruqam-eye-map`) maps this project. Call `eye` with `"map"` before exploring
files, then `outline <file>`, `find <name>`, `slice <file> --symbol <name>`, `refs <name>` or
`impact <name>` for a targeted answer (add `--lsp` for exact references from a local language server).
Query the map instead of guessing.
<!-- ruqam-eye-map:end -->
```

## What setup guarantees

- Dry by default: without `--yes` it only prints the plan (path, agent, what is written).
- Backs up each touched file once to `<file>.ruqam-eye-map.bak` (never overwritten afterwards).
- Idempotent: rule blocks are replaced between markers, JSON entries are keyed by `ruqam-eye-map`,
  the TOML table sits between `# >>> ruqam-eye-map` / `# <<< ruqam-eye-map`.
- `unsetup` removes only those entries; a rules file left with no other content is deleted.
- Files that are not plain JSON (comments) are reported and left untouched.
