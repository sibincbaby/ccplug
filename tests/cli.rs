use assert_cmd::Command;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;

#[test]
fn help_lists_subcommands() {
    let out = Command::cargo_bin("ccplug")
        .unwrap()
        .arg("--help")
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    for sub in ["list", "status", "enable", "disable"] {
        assert!(text.contains(sub), "help missing `{sub}`");
    }
}

/// Build a fake ~/.claude with one user-scope plugin owning one skill.
fn fake_home(home: &Path) {
    let install = home.join("install/demo/1.0.0");
    fs::create_dir_all(install.join("skills/foo")).unwrap();
    fs::write(
        install.join("skills/foo/SKILL.md"),
        "---\nname: foo\ndescription: a skill\n---\n",
    )
    .unwrap();
    fs::create_dir_all(install.join("agents")).unwrap();

    let pdir = home.join(".claude/plugins");
    fs::create_dir_all(&pdir).unwrap();
    let json = serde_json::json!({
        "version": 2,
        "plugins": {
            "demo@mkt": [
                {"scope": "user", "installPath": install.to_str().unwrap(), "version": "1.0.0"}
            ]
        }
    });
    fs::write(pdir.join("installed_plugins.json"), json.to_string()).unwrap();
}

fn run(home: &Path, project: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    let mut cmd = Command::cargo_bin("ccplug").unwrap();
    cmd.env_remove("SLASH_COMMAND_TOOL_CHAR_BUDGET")
        .args(args)
        .arg("--home-dir")
        .arg(home)
        .arg("--project-dir")
        .arg(project);
    cmd.assert()
}

#[test]
fn enable_writes_project_settings() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home(home.path());

    let out = run(home.path(), project.path(), &["enable", "demo", "--json"]).success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["results"][0]["target"], "demo");
    assert_eq!(v["results"][0]["type"], "plugin");
    assert_eq!(v["results"][0]["action"], "enabled");
    assert_eq!(v["results"][0]["ok"], true);

    let settings: Value = serde_json::from_str(
        &fs::read_to_string(project.path().join(".claude/settings.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(settings["enabledPlugins"]["demo@mkt"], true);
}

#[test]
fn mixed_batch_continues_and_marks_unsupported() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home(home.path());

    // demo (plugin, ok) + demo:foo (plugin-owned skill, unsupported-v1)
    let out = run(
        home.path(),
        project.path(),
        &["disable", "demo", "demo:foo", "--json"],
    )
    .success(); // exit 0 because at least one target succeeded
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let results = v["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);

    let plugin = results.iter().find(|r| r["target"] == "demo").unwrap();
    assert_eq!(plugin["ok"], true);
    assert_eq!(plugin["action"], "disabled");

    let skill = results.iter().find(|r| r["target"] == "demo:foo").unwrap();
    assert_eq!(skill["ok"], false);
    assert_eq!(skill["type"], "plugin-skill");
    assert_eq!(skill["reason"], "unsupported-v1");

    // disabling demo warns about its agents
    let warnings = v["warnings"].as_array().unwrap();
    assert!(warnings
        .iter()
        .any(|w| w.as_str().unwrap().contains("agents")));
}

#[test]
fn all_failed_exits_nonzero() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home(home.path());
    run(home.path(), project.path(), &["enable", "nope", "--json"]).code(2);
}

#[test]
fn dry_run_writes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home(home.path());
    run(
        home.path(),
        project.path(),
        &["enable", "demo", "--dry-run", "--json"],
    )
    .success();
    assert!(!project.path().join(".claude/settings.json").exists());
}

#[test]
fn stdin_json_array_targets() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home(home.path());

    let mut cmd = Command::cargo_bin("ccplug").unwrap();
    cmd.args(["enable", "--stdin", "--json"])
        .arg("--home-dir")
        .arg(home.path())
        .arg("--project-dir")
        .arg(project.path())
        .write_stdin(r#"["demo"]"#);
    let out = cmd.assert().success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(v["results"][0]["target"], "demo");
}

/// Two user-scope plugins: `cheap` (tiny description) and `pricey` (long description).
fn fake_home_two(home: &Path) {
    let pdir = home.join(".claude/plugins");
    fs::create_dir_all(&pdir).unwrap();
    let mut entries = serde_json::Map::new();
    for (name, desc) in [("cheap", "x"), ("pricey", &"word ".repeat(200)[..])] {
        let install = home.join(format!("install/{name}/1.0.0"));
        fs::create_dir_all(install.join("skills/s")).unwrap();
        fs::write(
            install.join("skills/s/SKILL.md"),
            format!("---\nname: {name}-skill\ndescription: {desc}\n---\n"),
        )
        .unwrap();
        entries.insert(
            format!("{name}@mkt"),
            serde_json::json!([{"scope":"user","installPath":install.to_str().unwrap(),"version":"1.0.0"}]),
        );
    }
    let json = serde_json::json!({ "version": 2, "plugins": entries });
    fs::write(pdir.join("installed_plugins.json"), json.to_string()).unwrap();

    // Claude Code records an explicit enabledPlugins:true per install at user scope.
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"cheap@mkt":true,"pricey@mkt":true}}"#,
    )
    .unwrap();
}

#[test]
fn list_sort_cost_orders_expensive_first() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home_two(home.path());

    let out = run(
        home.path(),
        project.path(),
        &["list", "--sort", "cost", "--json"],
    )
    .success();
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(
        v["plugins"][0]["name"], "pricey",
        "expensive plugin should sort first"
    );
    let pricey = v["plugins"][0]["estTokens"].as_u64().unwrap();
    let cheap = v["plugins"][1]["estTokens"].as_u64().unwrap();
    assert!(pricey > cheap);
    // both enabled at user scope → enabledEst == totalEst
    assert_eq!(v["summary"]["enabledEst"], v["summary"]["totalEst"]);
    assert_eq!(v["summary"]["totalEst"].as_u64().unwrap(), pricey + cheap);
}

#[test]
fn status_enabled_est_matches_list_summary() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fake_home_two(home.path());
    // disable the pricey one at project scope → enabledEst should drop to cheap's cost
    run(
        home.path(),
        project.path(),
        &["disable", "pricey", "--json"],
    )
    .success();

    let list_out = run(home.path(), project.path(), &["list", "--json"]).success();
    let lv: Value = serde_json::from_slice(&list_out.get_output().stdout).unwrap();
    let list_enabled = lv["summary"]["enabledEst"].as_u64().unwrap();

    let status_out = run(home.path(), project.path(), &["status", "--json"]).success();
    let sv: Value = serde_json::from_slice(&status_out.get_output().stdout).unwrap();
    let status_enabled = sv["enabledEst"].as_u64().unwrap();

    assert_eq!(status_enabled, list_enabled, "status & list must agree");
    // pricey disabled → its cost excluded; cheap still counts
    let cheap = lv["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "cheap")
        .unwrap()["estTokens"]
        .as_u64()
        .unwrap();
    assert_eq!(status_enabled, cheap);
}

#[test]
fn skill_install_writes_then_respects_existing() {
    let home = tempfile::tempdir().unwrap();
    let dest = home.path().join(".claude/skills/ccplug/SKILL.md");

    // dry-run writes nothing
    Command::cargo_bin("ccplug")
        .unwrap()
        .args(["skill", "install", "--dry-run", "--home-dir"])
        .arg(home.path())
        .assert()
        .success();
    assert!(!dest.exists(), "dry-run must not write");

    // real install writes the embedded skill
    Command::cargo_bin("ccplug")
        .unwrap()
        .args(["skill", "install", "--home-dir"])
        .arg(home.path())
        .assert()
        .success();
    let body = fs::read_to_string(&dest).unwrap();
    assert!(
        body.contains("name: ccplug"),
        "embedded SKILL.md frontmatter"
    );

    // second run without --force leaves it (idempotent), reports already installed
    let out = Command::cargo_bin("ccplug")
        .unwrap()
        .args(["skill", "install", "--home-dir"])
        .arg(home.path())
        .assert()
        .success();
    let text = String::from_utf8_lossy(&out.get_output().stdout);
    assert!(text.contains("already installed"), "should be idempotent");
}

#[test]
fn refuses_to_disable_itself() {
    let home = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();

    // fake ccplug installed as a user-scope plugin (the marketplace scenario)
    let install = home.path().join("install/ccplug/0.3.0");
    fs::create_dir_all(install.join("skills/ccplug")).unwrap();
    fs::write(
        install.join("skills/ccplug/SKILL.md"),
        "---\nname: ccplug\ndescription: self\n---\n",
    )
    .unwrap();
    let pdir = home.path().join(".claude/plugins");
    fs::create_dir_all(&pdir).unwrap();
    let json = serde_json::json!({
        "version": 2,
        "plugins": { "ccplug@ccplug": [
            {"scope": "user", "installPath": install.to_str().unwrap(), "version": "0.3.0"}
        ]}
    });
    fs::write(pdir.join("installed_plugins.json"), json.to_string()).unwrap();

    // disable ccplug → refused; the only target failed → exit 2
    let out = run(
        home.path(),
        project.path(),
        &["disable", "ccplug", "--json"],
    )
    .code(2);
    let v: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    let res = &v["results"][0];
    assert_eq!(res["ok"], false);
    assert!(res["reason"].as_str().unwrap().contains("self-protect"));

    // enabling ccplug is still allowed
    run(home.path(), project.path(), &["enable", "ccplug", "--json"]).success();
}

fn write(path: std::path::PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// `demo@mkt` installed, plus claude.ai-synced `demo` (same name), `notes` (two generations) and
/// `quiet` (off by default), another account's `other`, and personal/project skills.
fn fake_home_synced(home: &Path, project: &Path) {
    fake_home(home);
    write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"demo@mkt":true}}"#,
    );
    write(
        home.join(".claude.json"),
        r#"{"oauthAccount":{"accountUuid":"acct","organizationUuid":"org"}}"#,
    );
    let synced = home.join(".claude/plugins/synced");
    for (dir, manifest) in [
        (
            "org_acct/u1",
            r#"{"name":"demo","description":"about demo"}"#,
        ),
        ("org_acct/u2", r#"{"name":"notes","version":"1"}"#),
        ("org_acct/u2~g10", r#"{"name":"notes","version":"10"}"#),
        ("org_acct/u2~g9", r#"{"name":"notes","version":"9"}"#),
        ("org_acct/u3", r#"{"name":"quiet","defaultEnabled":false}"#),
        ("org_other/u4", r#"{"name":"other"}"#),
    ] {
        write(
            synced.join(dir).join(".claude-plugin/plugin.json"),
            manifest,
        );
        write(
            synced.join(dir).join("skills/s/SKILL.md"),
            "---\nname: s\ndescription: some words\n---\n",
        );
    }
    let personal = home.join(".claude/skills");
    let mine = "---\nname: mine\ndescription: personal copy\n---\n";
    write(personal.join("mine/SKILL.md"), mine);
    write(
        personal.join("noname/SKILL.md"),
        "---\ndescription: d\n---\n",
    );
    write(
        personal.join("manual/SKILL.md"),
        "---\nname: manual\ndescription: d\ndisable-model-invocation: true\n---\n",
    );
    // Claude Code goes by the folder, whatever `name` says.
    write(
        personal.join("folder/SKILL.md"),
        "---\nname: alias\ndescription: d\n---\n",
    );
    let theirs = "---\nname: mine\ndescription: project copy\n---\n";
    write(project.join(".claude/skills/mine/SKILL.md"), theirs);
    let team = "---\nname: team\ndescription: d\n---\n";
    write(project.join(".claude/skills/team/SKILL.md"), team);
}

fn json(home: &Path, project: &Path, args: &[&str]) -> Value {
    let out = run(home, project, args).success();
    serde_json::from_slice(&out.get_output().stdout).unwrap()
}

fn find<'a>(rows: &'a Value, key: &str, value: &str) -> &'a Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|r| r[key] == value)
        .unwrap_or_else(|| panic!("no {value} in {rows}"))
}

#[test]
fn list_includes_synced_plugins_of_the_signed_in_account() {
    let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (h, p) = (home.path(), project.path());
    fake_home_synced(h, p);

    let v = json(h, p, &["list", "--json"]);
    let ids: Vec<&str> = v["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["demo@mkt", "demo@synced", "notes@synced", "quiet@synced"]
    );
    let notes = find(&v["plugins"], "id", "notes@synced");
    let detail = json(h, p, &["list", "notes", "--json"]);
    let version = &detail["plugins"][0]["version"];
    assert_eq!(version, "10", "newest generation wins");
    assert_eq!(notes["enabled"], true, "synced plugins default to on");
    let on = |id| find(&v["plugins"], "id", id)["enabled"].clone();
    assert_eq!(on("quiet@synced"), false);
    assert_eq!(on("demo@synced"), false, "installed copy takes precedence");

    let s = json(h, p, &["status", "--json"]);
    let source = |id| find(&s["effectivePlugins"], "id", id)["source"].clone();
    assert_eq!(source("notes@synced"), "default");
    assert_eq!(source("demo@synced"), "shadowed");
    assert_eq!(s["enabledEst"], v["summary"]["enabledEst"]);
}

#[test]
fn synced_plugins_can_be_disabled() {
    let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (h, p) = (home.path(), project.path());
    fake_home_synced(h, p);

    // A bare name still means the installed copy; the synced one would then load instead.
    let v = json(h, p, &["disable", "demo", "notes", "--json"]);
    assert!(v["warnings"].to_string().contains("demo@synced"));
    let v = json(h, p, &["list", "--json"]);
    let on = |id| find(&v["plugins"], "id", id)["enabled"].clone();
    assert_eq!(on("demo@mkt"), false);
    assert_eq!(on("demo@synced"), true);
    assert_eq!(on("notes@synced"), false);

    // No warning when both copies go.
    let both = ["disable", "demo", "demo@synced", "--dry-run", "--json"];
    let v = json(h, p, &both);
    assert!(!v["warnings"].to_string().contains("loads instead"));
}

#[test]
fn list_includes_personal_and_project_skills() {
    let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (h, p) = (home.path(), project.path());
    fake_home_synced(h, p);

    let before = json(h, p, &["list", "--json"]);
    let names: Vec<&str> = before["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["folder", "manual", "mine", "noname", "team"]);
    let mine = find(&before["skills"], "name", "mine");
    let detail = json(h, p, &["list", "mine", "--json"]);
    assert_eq!(detail["skills"][0]["description"], "personal copy");
    assert_eq!(mine["owner"], "personal");
    assert_eq!(mine["state"], "on");
    assert_eq!(find(&before["skills"], "name", "team")["owner"], "project");
    let manual = find(&before["skills"], "name", "manual");
    assert_eq!(manual["estTokens"], 0, "description never loads");

    // The name shown by `list` works as a target, and the saving shows in both totals.
    json(h, p, &["disable", "mine", "--json"]);
    let after = json(h, p, &["list", "--json"]);
    let mine_after = find(&after["skills"], "name", "mine");
    assert_eq!(mine_after["state"], "off");
    let est = |v: &Value| v["summary"]["enabledEst"].as_u64().unwrap();
    assert_eq!(
        est(&before) - est(&after),
        mine["estTokens"].as_u64().unwrap()
    );
    assert_eq!(
        after["summary"]["enabledEst"],
        json(h, p, &["status", "--json"])["enabledEst"]
    );
}

#[test]
fn list_json_is_brief_until_names_are_given() {
    let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (h, p) = (home.path(), project.path());
    fake_home_synced(h, p);

    let out = run(h, p, &["list", "--json"]).success();
    let text = String::from_utf8_lossy(&out.get_output().stdout).to_string();
    assert!(!text.contains("description"), "no descriptions by default");
    assert_eq!(text.lines().count(), 1, "compact JSON");
    let v: Value = serde_json::from_str(&text).unwrap();
    let demo = find(&v["plugins"], "id", "demo@synced");
    assert_eq!(demo["skills"], serde_json::json!(["s"]));
    assert!(demo["estTokens"].as_u64().unwrap() > 0);

    // Naming items returns only those, in full.
    let args = ["list", "demo@synced", "loose:team", "--json"];
    let v = json(h, p, &args);
    assert_eq!(v["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(v["plugins"][0]["description"], "about demo");
    let skill = &v["plugins"][0]["skills"][0];
    assert_eq!(skill["description"], "some words");
    assert_eq!(v["skills"].as_array().unwrap().len(), 1);
    assert_eq!(v["skills"][0]["name"], "team");

    // A plugin's skill shows the plugin it belongs to; a wrong name is an error, not an empty list.
    let v = json(h, p, &["list", "notes:s", "--json"]);
    assert_eq!(v["plugins"][0]["id"], "notes@synced");
    let out = run(h, p, &["list", "demo", "nope", "--json"]).code(1);
    assert!(String::from_utf8_lossy(&out.get_output().stderr).contains("nope"));
}

#[test]
fn totals_stop_at_the_skill_list_cap() {
    let (home, project) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (h, p) = (home.path(), project.path());
    fake_home_two(h);
    let v = json(h, p, &["list", "--json"]);
    let est = |v: &Value, name| {
        find(&v["plugins"], "name", name)["estTokens"]
            .as_u64()
            .unwrap()
    };
    let (pricey, cheap) = (est(&v, "pricey"), est(&v, "cheap"));
    assert_eq!(v["summary"]["overBudget"], 0);

    // Room for `cheap` and nothing more (the variable counts characters, 3 to a token).
    let settings = json!({
        "disableBundledSkills": true,
        "env": { "SLASH_COMMAND_TOOL_CHAR_BUDGET": (cheap * 3).to_string() },
    });
    write(p.join(".claude/settings.local.json"), &settings.to_string());
    let before = json(h, p, &["list", "--json"]);
    assert_eq!(before["summary"]["enabledEst"], cheap);
    assert_eq!(before["summary"]["totalEst"], cheap);
    assert_eq!(before["summary"]["overBudget"], pricey);
    assert_eq!(est(&before, "pricey"), pricey, "rows keep the full cost");
    let one = json(h, p, &["list", "cheap", "--json"]);
    assert_eq!(
        one["summary"], before["summary"],
        "always the whole project"
    );

    // Dropping what was cut anyway saves nothing.
    json(h, p, &["disable", "pricey", "--json"]);
    let after = json(h, p, &["status", "--json"]);
    assert_eq!(after["enabledEst"], cheap);
    assert_eq!(after["overBudget"], 0);

    // Skills ccplug doesn't manage use up the cap first.
    write(
        h.join(".claude/commands/mine.md"),
        "---\ndescription: some words\n---\n",
    );
    let crowded = json(h, p, &["status", "--json"]);
    assert!(crowded["enabledEst"].as_u64().unwrap() < cheap);
    assert!(crowded["overBudget"].as_u64().unwrap() > 0);
}
