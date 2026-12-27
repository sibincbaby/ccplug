use crate::inventory::{Plugin, Skill};
use anyhow::Result;
use comfy_table::presets::UTF8_BORDERS_ONLY;
use comfy_table::Table;

/// Project-wide cost estimates in tokens, after Claude Code's cap on the skill list.
pub struct Totals {
    pub enabled: u32,
    pub all: u32,
    pub budget: u32,
    pub over: u32, // how far the enabled skill list is past the budget
}

impl Totals {
    pub fn over_note(&self) -> Option<String> {
        (self.over > 0).then(|| {
            format!(
                "skill list is ~{over} tok over Claude Code's ~{} tok cap, so descriptions are cut short; \
                 trimming the first ~{over} tok of skills saves nothing but gives the rest fuller descriptions",
                self.budget,
                over = self.over
            )
        })
    }
}

/// `ccplug list` — JSON with effective `enabled` + `estTokens` per plugin,
/// the loose `skills` with their `skillOverrides` state, and a `summary` for the whole project.
/// Descriptions make up most of the text and Claude pays to read it, so they need `full`.
pub fn list_json(
    plugins: &[Plugin],
    skills: &[(Skill, String)],
    enabled: &dyn Fn(&str) -> bool,
    totals: &Totals,
    full: bool,
) -> Result<String> {
    let arr: Vec<serde_json::Value> = plugins
        .iter()
        .map(|p| {
            let mut v = if full {
                serde_json::to_value(p).unwrap()
            } else {
                let skills: Vec<&str> = p.skills.iter().map(|s| s.name.as_str()).collect();
                serde_json::json!({
                    "id": p.id, "name": p.name, "provides": p.provides, "skills": skills
                })
            };
            v["enabled"] = serde_json::Value::Bool(enabled(&p.id));
            v["estTokens"] = serde_json::Value::from(p.est_tokens());
            v
        })
        .collect();
    let skill_rows: Vec<serde_json::Value> = skills
        .iter()
        .map(|(s, state)| {
            let mut v = if full {
                serde_json::to_value(s).unwrap()
            } else {
                serde_json::json!({ "name": s.name, "owner": s.owner })
            };
            v["state"] = serde_json::Value::from(state.as_str());
            v["estTokens"] = serde_json::Value::from(s.est_tokens("on"));
            v
        })
        .collect();
    Ok(serde_json::to_string(&serde_json::json!({
        "plugins": arr,
        "skills": skill_rows,
        "summary": {
            "totalEst": totals.all,
            "enabledEst": totals.enabled,
            "skillListBudget": totals.budget,
            "overBudget": totals.over,
        },
    }))?)
}

/// `ccplug list` — human tables with a COST column and total/enabled cost footer.
pub fn list_table(
    plugins: &[Plugin],
    skills: &[(Skill, String)],
    enabled: &dyn Fn(&str) -> bool,
    totals: &Totals,
) -> String {
    let mut table = Table::new();
    table.load_preset(UTF8_BORDERS_ONLY);
    table.set_header(vec!["PLUGIN", "ON", "COST (tok)", "PROVIDES", "SKILLS"]);
    for p in plugins {
        let cost = p.est_tokens();
        let on = enabled(&p.id);
        let skills = p
            .skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        table.add_row(vec![
            p.id.clone(),
            if on { "✓".into() } else { "·".into() },
            format!("~{cost}"),
            p.provides.join(","),
            truncate(&skills, 60),
        ]);
    }
    let mut out = table.to_string();
    if !skills.is_empty() {
        let mut table = Table::new();
        table.load_preset(UTF8_BORDERS_ONLY);
        table.set_header(vec!["SKILL", "STATE", "COST (tok)", "OWNER"]);
        for (s, state) in skills {
            let cost = s.est_tokens("on");
            table.add_row(vec![&s.name, state, &format!("~{cost}"), &s.owner]);
        }
        out = format!("{out}\n{table}");
    }
    out = format!(
        "{out}\n{} plugins, {} personal/project skills | project total ~{} tok enabled / ~{} tok if all on\n\
         cost = est. always-on tokens from full skill descriptions; exact: claude plugin details <name>",
        plugins.len(),
        skills.len(),
        totals.enabled,
        totals.all
    );
    if let Some(note) = totals.over_note() {
        out = format!("{out}\n{note}");
    }
    out
}

/// One per-target outcome for `enable`/`disable` (spec §6).
#[derive(serde::Serialize)]
pub struct TargetResult {
    pub target: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Printed/appended after a real (non-dry-run) write so changes actually take effect
/// in the running session — plugin/settings changes aren't picked up automatically.
pub const RELOAD_HINT: &str =
    "run /reload-plugins to apply, or restart Claude Code if that doesn't pick it up (cloud sessions never load user/local-scope plugins)";

/// `enable`/`disable` — JSON result per spec §6, plus `warnings` gets a reload
/// reminder appended when a write actually happened.
pub fn mutate_json(
    file: &str,
    scope: &str,
    dry_run: bool,
    results: &[TargetResult],
    warnings: &[String],
    wrote: bool,
) -> Result<String> {
    let mut warnings = warnings.to_vec();
    if wrote && !dry_run {
        warnings.push(RELOAD_HINT.to_string());
    }
    Ok(serde_json::to_string_pretty(&serde_json::json!({
        "file": file,
        "scope": scope,
        "dryRun": dry_run,
        "results": results,
        "warnings": warnings,
    }))?)
}

/// `enable`/`disable` — human summary.
pub fn mutate_human(
    file: &str,
    dry_run: bool,
    results: &[TargetResult],
    warnings: &[String],
    diff: Option<&str>,
    wrote: bool,
    backup: Option<&str>,
) -> String {
    let mut out = String::new();
    for r in results {
        let mark = if r.ok { "✓" } else { "✗" };
        let detail = r
            .action
            .clone()
            .or_else(|| r.reason.clone())
            .unwrap_or_default();
        out.push_str(&format!("{mark} {} ({}) {detail}\n", r.target, r.kind));
    }
    for w in warnings {
        out.push_str(&format!("! {w}\n"));
    }
    if dry_run {
        out.push_str(&format!("dry-run: no changes written to {file}\n"));
        if let Some(d) = diff {
            out.push_str(d);
            out.push('\n');
        }
    } else if wrote {
        out.push_str(&format!("wrote {file}\n"));
        if let Some(b) = backup {
            out.push_str(&format!("backup: {b}\n"));
        }
        out.push_str(&format!("{RELOAD_HINT}\n"));
    } else {
        out.push_str(&format!("no changes ({file} already up to date)\n"));
    }
    out.trim_end().to_string()
}

pub fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let head: String = chars[..max.saturating_sub(1)].iter().collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOTALS: Totals = Totals {
        enabled: 40,
        all: 90,
        budget: 10_000,
        over: 7,
    };

    fn sample() -> Plugin {
        Plugin {
            id: "vercel@official".into(),
            name: "vercel".into(),
            marketplace: "official".into(),
            version: "1".into(),
            description: String::new(),
            install_path: Default::default(),
            provides: vec!["skills".into(), "mcp".into()],
            skills: vec![Skill {
                name: "nextjs".into(),
                description: "x".into(),
                owner: "plugin".into(),
                hidden: false,
            }],
            command_tokens: 0,
            agent_tokens: 0,
            default_on: false,
        }
    }

    #[test]
    fn json_has_plugins_key() {
        let out = list_json(&[sample()], &[], &|_| true, &TOTALS, true).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["plugins"][0]["name"], "vercel");
        assert_eq!(v["plugins"][0]["skills"][0]["owner"], "plugin");
    }

    #[test]
    fn table_marks_enabled() {
        let out = list_table(&[sample()], &[], &|id| id == "vercel@official", &TOTALS);
        assert!(out.contains("vercel@official"));
        assert!(out.contains("✓"));
        assert!(out.contains("1 plugins"));
    }

    #[test]
    fn table_shows_cost_column_and_footer() {
        let out = list_table(&[sample()], &[], &|_| true, &TOTALS);
        assert!(out.contains("COST"));
        assert!(out.contains(&format!("~{}", sample().est_tokens())));
        assert!(out.contains("~40 tok enabled / ~90 tok if all on"));
        assert!(out.contains("~7 tok over Claude Code's ~10000 tok cap"));
    }
}
