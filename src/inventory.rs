use anyhow::{Context, Result};
use rayon::prelude::*;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// A globally available plugin (user-scope install or synced from claude.ai) and what it ships.
#[derive(Debug, Clone, Serialize)]
pub struct Plugin {
    pub id: String, // "name@marketplace"
    pub name: String,
    pub marketplace: String, // "synced" for claude.ai plugins
    pub version: String,
    pub description: String, // from plugin.json, "" if it has none
    // ponytail: kept though only tests read it today — v2 skill extraction copies from here.
    #[serde(skip)]
    #[allow(dead_code)]
    pub install_path: PathBuf,
    pub provides: Vec<String>,
    pub skills: Vec<Skill>,
    // Always-on tokens from command and agent descriptions. Commands share the skill list.
    #[serde(skip)]
    pub command_tokens: u32,
    #[serde(skip)]
    pub agent_tokens: u32,
    // Loads without an `enabledPlugins` entry (claude.ai-synced plugins).
    #[serde(skip)]
    pub default_on: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub owner: String, // "plugin" | "personal" | "project"
    // `disable-model-invocation`: the description never enters context.
    #[serde(skip)]
    pub hidden: bool,
}

impl Skill {
    /// Estimated always-on tokens under a `skillOverrides` state.
    pub fn est_tokens(&self, state: &str) -> u32 {
        match state {
            _ if self.hidden => 0,
            "on" => SKILL_OVERHEAD + est_tokens(&format!("{}\n{}", self.name, self.description)),
            "name-only" => SKILL_OVERHEAD + est_tokens(&self.name),
            _ => 0, // "off" | "user-invocable-only"
        }
    }
}

/// Per-entry listing overhead Claude Code adds around each skill/agent/command (measured against
/// `claude plugin details`: ~25-40 tok per skill, ~20 per agent/command).
const SKILL_OVERHEAD: u32 = 30;
const EXTRA_OVERHEAD: u32 = 20;

/// Rough chars→tokens heuristic (~4 chars/token). For relative ranking, not billing.
pub fn est_tokens(text: &str) -> u32 {
    (text.chars().count() / 4) as u32
}

impl Plugin {
    /// Estimated always-on token cost = Σ over skills of est_tokens(name + description),
    /// plus agent/command descriptions. Bodies are lazy and not counted.
    pub fn est_tokens(&self) -> u32 {
        self.listed_tokens() + self.agent_tokens
    }

    /// The part of `est_tokens` that goes in the skill list, which Claude Code caps.
    pub fn listed_tokens(&self) -> u32 {
        let skills: u32 = self.skills.iter().map(|s| s.est_tokens("on")).sum();
        skills + self.command_tokens
    }
}

/// Skills built into Claude Code: 7,946 characters in v2.1.358's list, at 3 to a token.
// shortcut: a fixed size, since they aren't on disk; re-measure if the totals drift from /context.
const BUNDLED_TOKENS: u32 = 2650;

/// Tokens in the skill list from entries ccplug doesn't manage: built-in skills, claude.ai skills
/// and your own commands.
pub fn unmanaged_tokens(project: &Path, home: &Path, bundled: bool) -> u32 {
    let mut total = if bundled { BUNDLED_TOKENS } else { 0 };
    total += scan_md_tokens(&home.join(".claude/commands"));
    if project != home {
        total += scan_md_tokens(&project.join(".claude/commands"));
    }
    if let Some(account) = account_dir(home) {
        let skills = scan_skills(&home.join(".claude/skills/synced").join(account), "synced");
        total += skills.iter().map(|s| s.est_tokens("on")).sum::<u32>();
    }
    total
}

/// Load every global plugin, user-scope installs and claude.ai-synced ones, sorted by name.
pub fn load(home: &Path) -> Result<Vec<Plugin>> {
    let mut plugins = load_installed(home)?;
    plugins.extend(load_synced(home));
    plugins.sort_by(|a, b| (&a.name, &a.marketplace).cmp(&(&b.name, &b.marketplace)));
    Ok(plugins)
}

fn read_json(path: PathBuf) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn read_plugin(id: &str, install_path: &Path, version: &str, default_on: bool) -> Plugin {
    let (name, marketplace) = split_id(id);
    let skills = scan_skills(&install_path.join("skills"), "plugin");
    Plugin {
        id: id.to_string(),
        name,
        marketplace,
        version: version.to_string(),
        description: read_json(install_path.join(".claude-plugin/plugin.json"))
            .and_then(|m| Some(m["description"].as_str()?.to_string()))
            .unwrap_or_default(),
        install_path: install_path.to_path_buf(),
        provides: detect_provides(install_path, &skills),
        skills,
        command_tokens: scan_md_tokens(&install_path.join("commands")),
        agent_tokens: scan_md_tokens(&install_path.join("agents")),
        default_on,
    }
}

/// Folder name (`<org>_<account>`) that claude.ai content for the signed-in account syncs into.
fn account_dir(home: &Path) -> Option<String> {
    let account = read_json(home.join(".claude.json"))?;
    let org = account["oauthAccount"]["organizationUuid"].as_str()?;
    let user = account["oauthAccount"]["accountUuid"].as_str()?;
    Some(format!("{org}_{user}"))
}

/// Plugins synced from the signed-in claude.ai account, which Claude Code loads as `<name>@synced`.
/// They live in `plugins/synced/<org>_<account>/<dir>[~gN]`; updates add a higher `~gN` copy.
// shortcut: ignores `syncClaudeAiPlugins: false` in settings.local.json; read it if someone uses it
// (in user settings Claude Code moves the folders away itself).
fn load_synced(home: &Path) -> Vec<Plugin> {
    let Some(account) = account_dir(home) else {
        return Vec::new(); // not signed in, so nothing synced loads
    };
    let dir = home.join(".claude/plugins/synced").join(account);
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut copies: Vec<(u32, PathBuf, serde_json::Value)> = rd
        .flatten()
        .filter_map(|e| {
            let manifest = read_json(e.path().join(".claude-plugin/plugin.json"))?;
            let generation = e
                .file_name()
                .to_string_lossy()
                .rsplit_once("~g")
                .and_then(|(_, n)| n.parse().ok())
                .unwrap_or(1);
            Some((generation, e.path(), manifest))
        })
        .collect();
    copies.sort_by_key(|c| c.0);

    // Ascending order, so the newest copy of each name is the one that stays.
    let mut newest = std::collections::BTreeMap::new();
    for (_, path, manifest) in &copies {
        if let Some(name) = manifest["name"].as_str() {
            newest.insert(name, (path, manifest));
        }
    }
    newest
        .into_iter()
        .map(|(name, (path, manifest))| {
            read_plugin(
                &format!("{name}@synced"),
                path,
                manifest["version"].as_str().unwrap_or("unknown"),
                manifest["defaultEnabled"].as_bool().unwrap_or(true),
            )
        })
        .collect()
}

/// User-scope records from installed_plugins.json.
fn load_installed(home: &Path) -> Result<Vec<Plugin>> {
    let path = home.join(".claude/plugins/installed_plugins.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(_) => return Ok(Vec::new()), // no plugins installed
    };
    let root: serde_json::Value =
        serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;

    let map = match root.get("plugins").and_then(|p| p.as_object()) {
        Some(m) => m,
        None => return Ok(Vec::new()),
    };

    // Collect (id, user-scope record) pairs first, then parse skills in parallel.
    let entries: Vec<(String, PathBuf, String)> = map
        .iter()
        .filter_map(|(id, recs)| {
            let arr = recs.as_array()?;
            let user = arr
                .iter()
                .find(|r| r.get("scope").and_then(|s| s.as_str()) == Some("user"))?;
            let install = user.get("installPath").and_then(|p| p.as_str())?;
            let version = user
                .get("version")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            Some((id.clone(), PathBuf::from(install), version))
        })
        .collect();

    Ok(entries
        .par_iter()
        .map(|(id, path, version)| read_plugin(id, path, version, false))
        .collect())
}

/// Loose skills living in `.claude/skills/`, governable via skillOverrides, sorted by name.
/// A personal skill hides a project one of the same name, as in Claude Code.
pub fn loose_skills(project: &Path, home: &Path) -> Vec<Skill> {
    let mut out = scan_skills(&home.join(".claude/skills"), "personal");
    out.extend(scan_skills(&project.join(".claude/skills"), "project"));
    out.sort_by(|a, b| a.name.cmp(&b.name)); // stable: personal stays first
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// Split "name@marketplace" on the last `@`. No `@` → marketplace = "".
fn split_id(id: &str) -> (String, String) {
    match id.rsplit_once('@') {
        Some((n, m)) => (n.to_string(), m.to_string()),
        None => (id.to_string(), String::new()),
    }
}

/// Read `<dir>/*/SKILL.md` frontmatter into Skills.
fn scan_skills(dir: &Path, owner: &str) -> Vec<Skill> {
    let rd = match std::fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let mut skills = Vec::new();
    for entry in rd.flatten() {
        let md = entry.path().join("SKILL.md");
        let text = match std::fs::read_to_string(&md) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let (name, desc) = parse_frontmatter(&text);
        let folder = entry.file_name().to_string_lossy().into_owned();
        skills.push(Skill {
            // Claude Code matches loose skills in `skillOverrides` by folder, not by `name`.
            name: name.filter(|_| owner == "plugin").unwrap_or(folder),
            description: desc.unwrap_or_default(),
            owner: owner.to_string(),
            hidden: is_hidden(&text),
        });
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// Σ est_tokens(name + description) over the `*.md` files of an agents or commands folder.
fn scan_md_tokens(dir: &Path) -> u32 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("md") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let (name, desc) = parse_frontmatter(&text);
        let name = name
            .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_default();
        total += EXTRA_OVERHEAD + est_tokens(&format!("{}\n{}", name, desc.unwrap_or_default()));
    }
    total
}

/// What the plugin ships, by directory/file presence + plugin.json `lspServers` key.
fn detect_provides(install_path: &Path, skills: &[Skill]) -> Vec<String> {
    let mut p = Vec::new();
    if !skills.is_empty() {
        p.push("skills".to_string());
    }
    if install_path.join(".mcp.json").is_file() {
        p.push("mcp".to_string());
    }
    for dir in ["agents", "commands", "hooks"] {
        if install_path.join(dir).is_dir() {
            p.push(dir.to_string());
        }
    }
    if plugin_has_lsp(install_path) {
        p.push("lsp".to_string());
    }
    p
}

// shortcut: ignores `lspServers` declared only in a marketplace entry; read marketplace.json if a
// plugin ships without its own manifest copy.
fn plugin_has_lsp(install_path: &Path) -> bool {
    if install_path.join(".lsp.json").is_file() {
        return true;
    }
    let pj = install_path.join(".claude-plugin/plugin.json");
    match std::fs::read_to_string(&pj) {
        Ok(t) => serde_json::from_str::<serde_json::Value>(&t)
            .ok()
            .and_then(|v| v.get("lspServers").cloned())
            .is_some(),
        Err(_) => false,
    }
}

/// Hand-split YAML frontmatter; returns (name, description). Handles plain, quoted, block
/// (`>`/`|`) and plain multi-line values for those two keys; other keys are ignored.
// ponytail: not a full YAML parser; add serde_yaml if a skill needs nested keys or anchors.
fn parse_frontmatter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(|l| l.trim()) != Some("---") {
        return (None, None);
    }
    let (mut name, mut desc) = (None, None);
    let mut lines = lines.peekable();
    while let Some(line) = lines.next() {
        let t = line.trim_end();
        if t.trim() == "---" {
            break;
        }
        let (key, v) = if let Some(v) = t.strip_prefix("name:") {
            ("name", v)
        } else if let Some(v) = t.strip_prefix("description:") {
            ("description", v)
        } else {
            continue;
        };
        // Indented lines after the key belong to its value (block scalar or plain continuation).
        let mut cont = Vec::new();
        while let Some(next) = lines.peek() {
            if next.trim().is_empty() || next.starts_with(' ') || next.starts_with('\t') {
                cont.push(lines.next().unwrap().trim());
            } else {
                break;
            }
        }
        let v = v.trim();
        let value = if v.starts_with('>') || v.starts_with('|') {
            let sep = if v.starts_with('>') { " " } else { "\n" };
            cont.iter()
                .filter(|l| !l.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(sep)
        } else {
            let mut parts = vec![v];
            parts.extend(cont.iter().filter(|l| !l.is_empty()));
            unquote(&parts.join(" "))
        };
        if key == "name" {
            name = Some(value);
        } else {
            desc = Some(value);
        }
    }
    (name, desc)
}

/// Whether the frontmatter sets `disable-model-invocation` to a value Claude Code reads as true.
fn is_hidden(text: &str) -> bool {
    text.lines()
        .skip(1)
        .take_while(|l| l.trim() != "---")
        .filter_map(|l| l.strip_prefix("disable-model-invocation:"))
        .any(|v| {
            matches!(
                v.trim().to_lowercase().as_str(),
                "true" | "yes" | "on" | "1"
            )
        })
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn parses_frontmatter() {
        let (n, d) = parse_frontmatter("---\nname: foo\ndescription: \"does X\"\n---\nbody");
        assert_eq!(n.as_deref(), Some("foo"));
        assert_eq!(d.as_deref(), Some("does X"));
    }

    #[test]
    fn parses_folded_and_literal_block_descriptions() {
        let (n, d) = parse_frontmatter(
            "---\nname: foo\ndescription: >\n  line one\n  line two\nother: x\n---\nbody",
        );
        assert_eq!(n.as_deref(), Some("foo"));
        assert_eq!(d.as_deref(), Some("line one line two"));
        let (_, d) = parse_frontmatter("---\nname: f\ndescription: |-\n  a\n  b\n---\n");
        assert_eq!(d.as_deref(), Some("a\nb"));
        let (_, d) = parse_frontmatter("---\nname: f\ndescription: plain\n  more\n---\n");
        assert_eq!(d.as_deref(), Some("plain more"));
    }

    #[test]
    fn agents_and_commands_count_toward_cost() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("agents")).unwrap();
        fs::create_dir_all(dir.path().join("commands")).unwrap();
        fs::write(
            dir.path().join("agents/a.md"),
            format!("---\nname: a\ndescription: {}\n---\n", "x".repeat(80)),
        )
        .unwrap();
        fs::write(
            dir.path().join("commands/c.md"),
            format!("---\ndescription: \"{}\"\n---\n", "y".repeat(80)),
        )
        .unwrap();
        assert_eq!(scan_md_tokens(&dir.path().join("agents")), 40);
        assert_eq!(scan_md_tokens(&dir.path().join("commands")), 40);
        assert_eq!(scan_md_tokens(Path::new("/no/such")), 0);
    }

    #[test]
    fn splits_id_on_last_at() {
        assert_eq!(split_id("vercel@mkt"), ("vercel".into(), "mkt".into()));
        assert_eq!(split_id("a@b@c"), ("a@b".into(), "c".into()));
    }

    fn skill(name: &str, desc: &str) -> Skill {
        Skill {
            name: name.into(),
            description: desc.into(),
            owner: "plugin".into(),
            hidden: false,
        }
    }

    #[test]
    fn est_tokens_heuristic() {
        assert_eq!(est_tokens(""), 0);
        assert!(est_tokens("a longer string here") > est_tokens("short"));
        // ~600 chars should land in the 100–200 tok ballpark (claude's per-skill range).
        let n = est_tokens(&"x".repeat(600));
        assert!((100..=200).contains(&n), "est {n} out of ballpark");
    }

    #[test]
    fn plugin_cost_sums_skills_and_zero_when_empty() {
        let empty = Plugin {
            id: "e@m".into(),
            name: "e".into(),
            marketplace: "m".into(),
            version: "1".into(),
            description: String::new(),
            install_path: Default::default(),
            provides: vec![],
            skills: vec![],
            command_tokens: 0,
            agent_tokens: 0,
            default_on: false,
        };
        assert_eq!(empty.est_tokens(), 0);

        let two = Plugin {
            skills: vec![skill("a", &"x".repeat(80)), skill("b", &"y".repeat(80))],
            ..empty.clone()
        };
        let expected = 2 * SKILL_OVERHEAD
            + est_tokens(&format!("a\n{}", "x".repeat(80)))
            + est_tokens(&format!("b\n{}", "y".repeat(80)));
        assert_eq!(two.est_tokens(), expected);
        assert!(two.est_tokens() > 0);
    }

    #[test]
    fn loads_user_scope_plugin_with_skills_and_provides() {
        let home = tempfile::tempdir().unwrap();
        let install = home.path().join("install/demo/1.0.0");
        fs::create_dir_all(install.join("skills/foo")).unwrap();
        fs::create_dir_all(install.join("agents")).unwrap();
        fs::write(
            install.join("skills/foo/SKILL.md"),
            "---\nname: foo\ndescription: a skill\n---\nbody",
        )
        .unwrap();
        fs::write(install.join(".mcp.json"), "{}").unwrap();

        let pdir = home.path().join(".claude/plugins");
        fs::create_dir_all(&pdir).unwrap();
        let json = serde_json::json!({
            "version": 2,
            "plugins": {
                "demo@mkt": [
                    {"scope": "local", "installPath": "/wrong"},
                    {"scope": "user", "installPath": install.to_str().unwrap(), "version": "1.0.0"}
                ]
            }
        });
        fs::write(pdir.join("installed_plugins.json"), json.to_string()).unwrap();

        let plugins = load(home.path()).unwrap();
        assert_eq!(plugins.len(), 1);
        let p = &plugins[0];
        assert_eq!(p.id, "demo@mkt");
        assert_eq!(p.name, "demo");
        assert_eq!(p.marketplace, "mkt");
        assert_eq!(p.install_path, install);
        assert_eq!(p.skills.len(), 1);
        assert_eq!(p.skills[0].name, "foo");
        assert!(p.provides.contains(&"skills".to_string()));
        assert!(p.provides.contains(&"mcp".to_string()));
        assert!(p.provides.contains(&"agents".to_string()));
    }

    #[test]
    fn detects_lsp_from_manifest_or_lsp_json() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!plugin_has_lsp(dir.path()));

        fs::write(dir.path().join(".lsp.json"), "{}").unwrap();
        assert!(plugin_has_lsp(dir.path()));
        fs::remove_file(dir.path().join(".lsp.json")).unwrap();

        fs::create_dir_all(dir.path().join(".claude-plugin")).unwrap();
        let manifest = dir.path().join(".claude-plugin/plugin.json");
        fs::write(&manifest, r#"{"name":"x"}"#).unwrap();
        assert!(!plugin_has_lsp(dir.path()));
        fs::write(&manifest, r#"{"name":"x","lspServers":{"rust":{}}}"#).unwrap();
        assert!(plugin_has_lsp(dir.path()));
    }

    #[test]
    fn skips_plugin_without_user_record() {
        let home = tempfile::tempdir().unwrap();
        let pdir = home.path().join(".claude/plugins");
        fs::create_dir_all(&pdir).unwrap();
        let json = serde_json::json!({
            "version": 2,
            "plugins": { "x@m": [ {"scope": "local", "installPath": "/p"} ] }
        });
        fs::write(pdir.join("installed_plugins.json"), json.to_string()).unwrap();
        assert!(load(home.path()).unwrap().is_empty());
    }
}
