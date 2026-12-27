# Changelog

## 0.4.0

After upgrading, run `ccplug skill install --force`: the skill from 0.3.x expects descriptions in `list --json`.

- **Synced plugins:** `list` and `status` now include plugins synced from the signed-in claude.ai account (`<name>@synced`), and `enable`/`disable` accept them. They are on unless a settings file or the plugin's own `defaultEnabled` says otherwise (`source: "default"`), and off when an installed plugin of the same name replaces them (`source: "shadowed"`). Disabling that installed plugin warns that the synced one loads instead.
- **Personal and project skills:** `list` now shows skills from `~/.claude/skills` and `.claude/skills` with their `skillOverrides` state and cost (`skills` in `--json`), and accepts the bare skill name as a target.
- **Smaller `list --json` (breaking for scripts):** it now returns names, states and costs on one line, with each plugin's `skills` as plain names. `ccplug list <name>... --json` returns the chosen items in full, with skill descriptions and the plugin's own `description`.
- **Totals account for Claude Code's cap on the skill list:** `enabledEst` and `totalEst` now include personal and project skills, and stop where Claude Code starts cutting descriptions (1% of the context window, or your `skillListingBudgetFraction` / `SLASH_COMMAND_TOOL_CHAR_BUDGET`). Built-in skills, claude.ai skills and your own commands count against the cap first. Previously the totals added up full descriptions, which overstated savings many times over with a lot of skills installed. New `overBudget` and `skillListBudget` fields show how far past the cap the list is. `estTokens` per item is still the full cost. `summary` always covers the whole project, even when `list` is given names.
- Skills with `disable-model-invocation` count as 0 tokens, because their description never loads. Skills without a `name` use their folder name instead of being skipped.
- **Skill overrides:** personal and project skills now go by their folder name, which is what Claude Code matches in `skillOverrides`. Previously ccplug used the frontmatter `name`, so disabling a skill whose folder is named differently did nothing.
- **LSP detection:** plugins that declare language servers through `lspServers` in `plugin.json` or a `.lsp.json` file now show `lsp` in `provides`, and `disable` warns about them. Previously ccplug looked for a key plugins don't use, so neither happened.
- **Backup:** `<file>.bak` now keeps the settings file as it was before ccplug's first write. Previously every write replaced it, so the original was lost on the second one. Delete the `.bak` to have the next write take a fresh one.

## 0.3.3

- **Cost accuracy:** the frontmatter parser now handles YAML block scalars (`description: >` / `|`) and multi-line plain values — previously such descriptions were read as the literal `>` (e.g. ponytail showed ~19 tok instead of ~600).
- Cost now also counts **agent and command descriptions** (Claude Code counts them) and a small per-entry listing overhead. Estimates now land within ~12% of `claude plugin details` for the plugins checked (was off by up to 30x).
- `.claude-plugin/plugin.json` version re-synced with `Cargo.toml` (it had stayed at 0.3.1).
- Docs: `/reload-plugins` works in the desktop app and SDK sessions since Claude Code v2.1.260; cloud sessions don't load user/local-scope plugins at all.

## 0.3.2

- **Reload reminder:** `ccplug enable`/`disable` now print a hint after any real write — `run /reload-plugins to apply, or restart Claude Code if that doesn't pick it up (always required in cloud/desktop sessions)`. Shown as a trailing line in human output and appended to `warnings` in `--json`; suppressed on `--dry-run` and no-op writes.
- README/SKILL.md now point at `/reload-plugins` instead of a blanket "restart the session".

## 0.3.1

- **Self-protect:** `ccplug disable` now refuses any target that resolves to ccplug itself (its plugin or a loose `ccplug` skill) — returns `{"ok":false,"reason":"self-protect: refusing to disable ccplug"}` without failing the rest of the batch. Enabling ccplug is still allowed.

## 0.3.0

- **ccplug is now also a Claude Code plugin.** The repo is a self-hosted marketplace (`.claude-plugin/marketplace.json` + `plugin.json`); `SKILL.md` moved to `skills/ccplug/SKILL.md`. Install with `claude plugin marketplace add sibincbaby/ccplug && claude plugin install ccplug@ccplug`.
- New `ccplug skill install` subcommand writes the bundled skill (embedded in the binary) to `~/.claude/skills/ccplug/SKILL.md`; `--force` refreshes, `--dry-run` previews. `install.sh` now runs it automatically.
- Skill/README guidance: decide which plugins to enable by reading each skill's **description** (features), not its name; weigh fit × cost; re-evaluate the subset as the work changes.

## 0.2.1

- `ccplug status` now shows a per-plugin **COST (tok)** column (it previously only had the `enabledEst` total); `status --json` adds `estTokens` per effective plugin.
- Cost column headers in both `list` and `status` are labelled `COST (tok)` so the numbers read as tokens.

## 0.2.0

Cost-aware listing.

- `ccplug list` now shows an estimated **always-on token cost** per plugin (COST column), plus a footer total of enabled vs all cost — so you can see what each plugin costs before deciding to enable/disable it.
- `ccplug list --sort cost` ranks the most expensive plugins first.
- `ccplug status` reports `enabledEst` — the project's estimated always-on cost after the cascade.
- `--json`: `list` gains `estTokens` per plugin and a `summary{totalEst,enabledEst}`; `status` gains `enabledEst`.
- Cost is a local estimate from skill descriptions (`chars/4`, per the spec §2 cost model); `claude plugin details <name>` gives exact numbers. No new dependencies, no subprocess — stays fast.
- Design note: project-type **presets** and **per-skill** (plugin-owned) toggling were evaluated and deliberately rejected — presets ossify a per-project-varying mix, and per-skill control requires fragile extraction that severs a skill from its plugin's hooks/MCP/commands. The plugin remains the unit of on/off.

## 0.1.0

Initial release.

- `ccplug list` — global plugin inventory with skills, `provides`, and effective enabled state.
- `ccplug status` — effective per-project plugins (with winning source scope) and skill overrides.
- `ccplug enable` / `ccplug disable` — bulk toggles for `plugin`, `plugin@market`, `plugin:skill`, `plugin:*`.
  - Targets via positional args, `--from FILE`, or `--stdin` (JSON array).
  - `--scope project|local|user`, `--json`, `--dry-run`.
  - Safe read-modify-write of the settings cascade (preserves all unrelated keys + order; `.bak` backup).
  - Partial-batch semantics: plugin-owned skills return `unsupported-v1` without failing the batch; exit non-zero only if every target fails.
  - Warns when disabling a plugin also removes its MCP server / LSP / agents.
- Ships `SKILL.md` so Claude Code can drive it.

Verified empirically (2026-06-19): a project-scope `enabledPlugins: {"x@mkt": false}` disables a user-enabled plugin via Claude Code's own resolver; ccplug's output format is byte-identical to native `claude plugin disable`.
