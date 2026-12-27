---
name: ccplug
description: Use when you want to reduce a project's Claude Code startup/context cost by enabling only the plugins (and loose skills) it actually needs. Manages per-project `enabledPlugins`/`skillOverrides` in the settings cascade. Run `ccplug list/status/enable/disable`.
---

# ccplug

A fast CLI to control **which globally-installed Claude Code plugins and personal skills are enabled per project**. Everything stays installed globally (auto-update on); ccplug writes a per-project enabled subset into `.claude/settings.json`, so a project only pays the context cost of the plugins it needs.

**Prerequisite:** this skill drives the `ccplug` binary — it does not ship it. If `ccplug` is not on PATH, tell the user to install it (`cargo install ccplug`, or the `install.sh` one-liner in the README) and stop; do not try to build it from source yourself.

## The loop (do this)

1. **See the inventory + current state:**
   ```bash
   ccplug list --json
   ```
   → names, states and costs, without descriptions. `plugins` has `id`, `enabled`, `estTokens`, `provides` and skill names; ids ending in `@synced` come from claude.ai. `skills` holds personal and project skills with `owner`, `state` and `estTokens`. `summary.enabledEst` is how many tokens they add to a session together, after Claude Code's cap on the skill list; `summary.overBudget` is how many tokens the list is past that cap.

2. **Decide the subset by reading descriptions, not names.** Get them for the enabled items that cost the most or whose fit is unclear, several names at once:
   ```bash
   ccplug list vercel deploy --json
   ```
   → the plugin's own `description` and each skill's, the same text Claude uses to decide when to fire the skill. A name like `vercel` tells you little; the descriptions tell you whether this project will ever call it. Only open a skill's full `SKILL.md` if its description is ambiguous, because bodies are large.

   Decide on **fit × cost**: a high `estTokens` skill the project will never trigger is the first to disable; a cheap, occasionally-useful one can stay.

3. **Re-evaluate when the work changes, not just at startup.** The right subset is dynamic. Re-run `ccplug list --json` and adjust when: the task moves into a new domain (added a DB → maybe enable its plugin), a skill keeps not firing (disable it), or a newly-installed plugin appears in the list. ccplug only governs the *already-installed* global set — discovering and installing a new plugin from a marketplace is a separate `claude plugin install` step; once installed it shows up here and you reason about it like any other.

4. **Apply** — disable what's not needed (or enable a curated set). Bulk via positional args or a JSON array on stdin:
   ```bash
   ccplug disable firebase pyright-lsp --json
   ccplug enable --stdin --json <<< '["vercel","ponytail"]'
   ```
   Preview first with `--dry-run`.

5. **Verify:**
   ```bash
   ccplug status --json
   ```
   → `effectivePlugins` (with the winning `source` scope) after the cascade.

   Report the saving as the drop in `enabledEst`, not as a sum of `estTokens`: those are full costs, and Claude Code was already cutting descriptions to fit. If `overBudget` was above 0 the drop is often small, and the main gain is that the skills you kept now show fuller descriptions. Neither number includes a plugin's MCP tools or startup-hook text; `/context` shows the real total.

## Targets

```
plugin            e.g. vercel                 → the whole plugin
plugin@market     e.g. vercel@claude-...      → disambiguate same name across marketplaces
name@synced       e.g. design@synced          → a plugin synced from claude.ai
skill             e.g. deploy                 → a personal/project skill (loose:deploy if a plugin has that name)
plugin:skill      e.g. vercel:nextjs          → a single skill  (see v1 limit below)
plugin:*          e.g. vercel:*               → all skills of a plugin (v1: same as whole plugin)
```
A bare `plugin` name auto-resolves to `name@marketplace`. If a name exists in two marketplaces, use the full `name@marketplace`.

## Flags

- `--json` — machine-readable output (use this when driving ccplug as an agent).
- `--scope project|local|user` (default `project` = `.claude/settings.json`; `local` = `.claude/settings.local.json`; `user` = `~/.claude/settings.json`).
- `--from FILE` / `--stdin` — read targets as a JSON array of strings.
- `--dry-run` — print what would change, write nothing.

## v1 limits (important)

- **Per-skill toggling of a plugin-owned skill is NOT supported.** Claude Code's native switch is per-plugin only. A `plugin:skill` target where the skill belongs to a plugin returns `{"ok":false,"reason":"unsupported-v1"}` — it does **not** fail the rest of the batch. To drop those skills, disable the whole plugin, or wait for v2 extraction.
- `plugin:*` is treated as the whole plugin (with a warning), for the same reason.
- Disabling a plugin also removes any MCP server / LSP / agents it ships in that project — ccplug warns when this applies.

## Safety

- Mutations only touch `enabledPlugins` / `skillOverrides`; all other settings keys are preserved.
- The target settings file is backed up to `<file>.bak` before the first write.
- **ccplug refuses to disable itself.** A `disable` target that resolves to ccplug (its own plugin or a loose `ccplug` skill) returns `{"ok":false,"reason":"self-protect: refusing to disable ccplug"}` and does not fail the rest of the batch — disabling it would remove the very tool running the command. Enabling ccplug is allowed.
- Run `/reload-plugins` for changes to take effect, or restart if that doesn't pick it up (cloud sessions never load user/local-scope plugins). `enable`/`disable` print this reminder automatically.

This skill leaves `disable-model-invocation` unset — you may invoke `ccplug`. Mutations are project-scoped and reversible; prefer `--dry-run` first when unsure.
