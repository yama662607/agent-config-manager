pub mod common;
use common::*;
use std::fs;

#[cfg(unix)]
#[test]
fn development_link_preview_matches_home_links_and_grok_registration() {
    let f = Fixture::new();
    let source = f.skill("probe");
    let args = [
        "skill",
        "link",
        source.to_str().unwrap(),
        "--as",
        "probe",
        "--distribute",
        "--home",
        "-t",
        "claude,grok",
    ];
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    let plan = f.json(&preview);
    let targets = plan["distribution"]["targets"].as_array().unwrap();
    assert_eq!(targets[0]["action"], "link");
    assert_eq!(
        targets[0]["linkTarget"],
        f.catalog.join("skills/probe").to_str().unwrap()
    );
    assert_eq!(targets[1]["action"], "register");
    assert_eq!(
        targets[1]["directory"],
        f.catalog.join("skills").to_str().unwrap()
    );
    assert!(!f.catalog.join("skills/probe").exists());
    f.ok(&args);
    assert_eq!(
        fs::read_link(f.home.join(".claude/skills/probe")).unwrap(),
        f.catalog.join("skills/probe")
    );
    assert!(!f.home.join(".grok/skills/probe").exists());
    assert_eq!(
        toml_file(&f.home.join(".grok/config.toml"))["skills"]["paths"][0],
        f.catalog.join("skills").to_str().unwrap()
    );
}

#[cfg(unix)]
#[test]
fn registered_import_preview_names_the_catalog_link_target() {
    let f = Fixture::new();
    let source = f.skill("probe");
    let args = [
        "skill",
        "import",
        source.to_str().unwrap(),
        "--as",
        "probe",
        "--home",
        "-t",
        "claude",
    ];
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    let plan = f.json(&preview);
    assert_eq!(plan["targets"][0]["action"], "link");
    let destination = f.catalog.join("skills/probe");
    assert_eq!(
        plan["targets"][0]["linkTarget"],
        destination.to_str().unwrap()
    );
    f.ok(&args);
    assert_eq!(
        fs::read_link(f.home.join(".claude/skills/probe")).unwrap(),
        destination
    );
}

#[cfg(unix)]
#[test]
fn direct_add_honors_persistent_link_and_refuses_temporary_link() {
    let f = Fixture::new();
    let source = f.skill("probe");
    let file = source.join("SKILL.md");
    let args = [
        "skill",
        "add",
        "probe",
        "--file",
        file.to_str().unwrap(),
        "--no-register",
        "--link",
        "--home",
        "-t",
        "claude",
    ];
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    let plan = f.json(&preview);
    assert_eq!(plan["targets"][0]["action"], "link");
    f.ok(&args);
    let actual = fs::read_link(f.home.join(".claude/skills/probe")).unwrap();
    assert_eq!(plan["targets"][0]["linkTarget"], actual.to_str().unwrap());
    let ordinary = f.file("ordinary.md", "Standalone Markdown");
    let args = [
        "skill",
        "add",
        "ordinary",
        "--file",
        ordinary.to_str().unwrap(),
        "--no-register",
        "--link",
        "-t",
        "claude",
    ];
    assert!(f.fail(&args).contains("requires a SKILL.md"));
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    assert!(f.fail(&preview).contains("requires a SKILL.md"));
    assert!(!f.project.join(".claude/skills/ordinary").exists());
}

#[cfg(unix)]
#[test]
fn link_preview_propagates_distribution_conflicts_and_allows_link_repointing() {
    let f = Fixture::new();
    let source = f.skill("probe");
    f.file(
        "home/.claude/skills/probe/SKILL.md",
        "Locally authored content",
    );
    let plan = f.json(&[
        "skill",
        "link",
        source.to_str().unwrap(),
        "--as",
        "probe",
        "--distribute",
        "--home",
        "-t",
        "claude",
        "--dry-run",
    ]);
    assert_eq!(plan["blocked"], true);
    assert_eq!(plan["distribution"]["blocked"], true);
    f.ok(&[
        "skill",
        "link",
        source.to_str().unwrap(),
        "--as",
        "probe",
        "--catalog",
    ]);
    let replacement = f.skill("replacement");
    let plan = f.json(&[
        "skill",
        "link",
        replacement.to_str().unwrap(),
        "--as",
        "probe",
        "--catalog",
        "--dry-run",
    ]);
    assert_eq!(plan["blocked"], false);
    f.ok(&[
        "skill",
        "link",
        replacement.to_str().unwrap(),
        "--as",
        "probe",
        "--catalog",
    ]);
    assert_eq!(
        fs::read_link(f.catalog.join("skills/probe")).unwrap(),
        replacement.canonicalize().unwrap()
    );
}

#[test]
fn direct_grok_import_previews_registration_inside_the_copy() {
    let f = Fixture::new();
    let source = f.skill("probe");
    let plan = f.json(&[
        "skill",
        "import",
        source.to_str().unwrap(),
        "--home",
        "-t",
        "grok",
        "--no-catalog",
        "--dry-run",
    ]);
    let targets = plan["targets"].as_array().unwrap();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["action"], "copy");
    assert_eq!(targets[0]["registration"]["action"], "register");
    assert_eq!(targets[0]["registration"]["scope"], "directory-wide");
    assert!(!f.home.join(".grok/config.toml").exists());
    let config = f.file(
        "home/.grok/config.toml",
        "[skills]\ndisabled = ['probe','other']\n",
    );
    f.ok(&[
        "skill",
        "import",
        source.to_str().unwrap(),
        "--home",
        "-t",
        "grok",
        "--no-catalog",
    ]);
    let dir = f.home.join(".grok/skills");
    assert_eq!(
        fs::read(dir.join("probe/SKILL.md")).unwrap(),
        fs::read(source.join("SKILL.md")).unwrap()
    );
    let settings = toml_file(&config);
    assert_eq!(settings["skills"]["paths"][0], dir.to_str().unwrap());
    assert_eq!(settings["skills"]["disabled"], serde_json::json!(["other"]));
    assert!(fs::read_dir(&f.catalog).unwrap().next().is_none());
}

#[test]
fn add_force_never_previews_overwriting_a_catalog_entry() {
    let f = Fixture::new();
    let source = f.skill("probe");
    let old = f.file("catalog/skills/probe/SKILL.md", "original");
    let plan = f.json(&[
        "-g",
        "skill",
        "add",
        "probe",
        "--file",
        source.join("SKILL.md").to_str().unwrap(),
        "--force",
        "--dry-run",
    ]);
    assert_eq!(plan["blocked"], true);
    assert_eq!(plan["targets"][0]["blocked"], true);
    assert!(plan["targets"][0]["conflict"]
        .as_str()
        .unwrap()
        .contains("import --force"));
    assert_eq!(fs::read_to_string(old).unwrap(), "original");
}

#[test]
fn preview_backup_flag_matches_new_repeated_and_changed_copies() {
    let f = Fixture::new();
    let source = f.skill("probe");
    f.ok(&["skill", "import", source.to_str().unwrap(), "--catalog"]);
    let args = ["skill", "add", "probe", "--copy", "-t", "codex"];
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    let count = || {
        f.json(&["skill", "backups", "probe", "-t", "codex"])["backups"]
            .as_array()
            .unwrap()
            .len()
    };
    for (revision, expected) in [("one", false), ("one", false), ("two", true)] {
        fs::write(f.catalog.join("skills/probe/revision"), revision).unwrap();
        let before = count();
        assert_eq!(f.json(&preview)["targets"][0]["backupRequired"], expected);
        assert_eq!(count(), before);
        f.ok(&args);
        assert_eq!(count(), before + usize::from(expected));
    }
}

#[test]
fn rename_preview_and_locked_commit_agree_on_provider_conflicts() {
    let f = Fixture::new();
    let source = f.skill("probe");
    f.ok(&[
        "skill",
        "import",
        source.to_str().unwrap(),
        "-t",
        "codex",
        "--copy",
    ]);
    let other = f.file("project/.codex/skills/taken/SKILL.md", "preserved");
    let args = ["skill", "rename", "probe", "taken", "-t", "codex"];
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    let data = f.json(&preview);
    assert_eq!(data["blocked"], true);
    assert_eq!(data["changes"][0]["blocked"], false);
    assert_eq!(data["changes"][1]["blocked"], true);
    assert_eq!(
        data["changes"][1]["to"],
        other
            .parent()
            .unwrap()
            .canonicalize()
            .unwrap()
            .to_str()
            .unwrap()
    );
    assert!(f.fail(&args).contains("Destination exists"));
    assert_eq!(fs::read_to_string(&other).unwrap(), "preserved");
    assert!(f.catalog.join("skills/probe/SKILL.md").is_file());
    fs::remove_file(&other).unwrap();
    fs::remove_dir(other.parent().unwrap()).unwrap();
    assert_eq!(f.json(&preview)["blocked"], false);
    f.ok(&args);
    assert!(other.is_file());
    assert!(f.catalog.join("skills/taken/SKILL.md").is_file());
}

#[test]
fn catalog_update_skip_reason_is_shared_by_preview_and_execution() {
    let f = Fixture::new();
    let source = f.skill("probe");
    f.ok(&["-g", "skill", "import", source.to_str().unwrap()]);
    f.ok(&["-g", "skill", "meta", "probe", "--forked"]);
    let manifest = f.catalog.join("skills/probe/SKILL.md");
    let before = fs::read_to_string(&manifest).unwrap();
    let after = before.replace("# Guide", "# Updated guide");
    assert_ne!(before, after);
    fs::write(source.join("SKILL.md"), &after).unwrap();
    let args = ["-g", "skill", "update", "probe"];
    let mut preview = args.to_vec();
    preview.push("--dry-run");
    assert_eq!(f.json(&preview)["results"][0]["state"], "forked");
    assert_eq!(f.json(&args)[0]["state"], "forked");
    assert_eq!(fs::read_to_string(&manifest).unwrap(), before);
    let mut forced = args.to_vec();
    forced.push("--force");
    f.ok(&forced);
    assert_eq!(fs::read_to_string(&manifest).unwrap(), after);
}
