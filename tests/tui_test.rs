use agent_config_manager::catalog::store::add_skill;
use agent_config_manager::paths::home_dir;
use agent_config_manager::tui::app::{ActiveTab, App};
use agent_config_manager::types::TargetName;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::sync::Mutex;
use tempfile::tempdir;

static TUI_TEST_LOCK: Mutex<()> = Mutex::new(());

fn make_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn make_ctrl_key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::CONTROL)
}

#[test]
fn test_tui_full_interaction_scenarios() {
    let _guard = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());

    let _restore = IsolatedEnvironment::capture();
    let dir = tempdir().unwrap();
    let test_home = tempdir().unwrap();
    std::env::set_var("HOME", test_home.path());
    std::env::set_var("USERPROFILE", test_home.path());
    let cat_dir = tempdir().unwrap();
    std::env::set_var("ACM_CATALOG_DIR", cat_dir.path().to_str().unwrap());

    // Populate catalog with skills
    add_skill("alpha-skill", "---\nname: alpha-skill\ndescription: Alpha description\n---\n# Header\nLine 1\nLine 2\nLine 3\nLine 4\nLine 5\nLine 6\nLine 7\nLine 8\nLine 9\nLine 10").unwrap();
    add_skill(
        "beta-skill",
        "---\nname: beta-skill\ndescription: Beta description\n---\n",
    )
    .unwrap();
    add_skill(
        "gamma-skill",
        "---\nname: gamma-skill\ndescription: Gamma description\n---\n",
    )
    .unwrap();

    let targets = vec![
        TargetName::Claude,
        TargetName::Codex,
        TargetName::Antigravity,
        TargetName::Grok,
    ];
    let mut app = App::new(dir.path().to_path_buf(), targets);

    exercise_navigation(&mut app, dir.path());
    confirm_destinations(&mut app, dir.path());
    scroll_and_search(&mut app);
    for (key, label) in [
        ('1', "スキル"),
        ('2', "MCP"),
        ('3', "プラグイン"),
        ('4', "診断"),
    ] {
        press(&mut app, key);
        assert_eq!(app.active_tab, ActiveTab::ALL[key as usize - '1' as usize]);
        let rendered = screen(&mut app, 140, 45);
        assert!(rendered.contains(label), "{rendered}");
    }
    // --- Scenario 8: Exit Key ('q') ---
    assert!(app.running);
    app.handle_key(make_key(KeyCode::Char('q')));
    assert!(!app.running);
}

fn exercise_navigation(app: &mut App, project: &std::path::Path) {
    assert_eq!(app.active_tab, ActiveTab::Skills);
    assert_eq!(app.skills.len(), 3);
    assert!(!app.is_home_scope);

    app.handle_key(make_key(KeyCode::Char('H')));
    assert!(app.is_home_scope);
    assert_eq!(app.project_root, home_dir());

    app.handle_key(make_key(KeyCode::Char('H')));
    assert!(!app.is_home_scope);
    assert_eq!(app.project_root, project);

    assert_eq!(app.index(), 0);
    app.handle_key(make_ctrl_key(KeyCode::Char('n')));
    assert_eq!(app.index(), 1);
    app.handle_key(make_ctrl_key(KeyCode::Char('n')));
    assert_eq!(app.index(), 2);
    app.handle_key(make_ctrl_key(KeyCode::Char('p')));
    assert_eq!(app.index(), 1);
    app.handle_key(make_ctrl_key(KeyCode::Char('p')));
    assert_eq!(app.index(), 0);
}
fn confirm_destinations(app: &mut App, project: &std::path::Path) {
    assert_eq!(app.index(), 0);
    assert_eq!(app.filtered_skills()[0].targets.len(), 0);

    // Toggle Claude only
    app.handle_key(make_key(KeyCode::Char('c')));
    assert!(app.overlay().is_none());
    app.handle_key(make_key(KeyCode::Right));

    press(app, ' ');
    enter(app);
    press(app, 'y');
    enter(app);
    assert!(project
        .join(".claude")
        .join("skills")
        .join("alpha-skill")
        .exists());
    assert!(!project
        .join(".codex")
        .join("skills")
        .join("alpha-skill")
        .exists());

    // Toggle Codex only
    app.handle_key(make_key(KeyCode::Char('x')));
    assert!(app.overlay().is_none());
    app.handle_key(make_key(KeyCode::Right));
    press(app, 'j');
    press(app, ' ');
    enter(app);
    press(app, 'y');
    enter(app);
    assert!(project
        .join(".codex")
        .join("skills")
        .join("alpha-skill")
        .exists());
}
fn scroll_and_search(app: &mut App) {
    // In details, Emacs movement scrolls text without changing the selection.
    press(app, 'i');
    let before = screen(app, 80, 14);
    ctrl(app, 'n');
    assert_ne!(screen(app, 80, 14), before);
    assert_eq!(app.preview_scroll, 1);
    assert_eq!(app.index(), 0);
    ctrl(app, 'p');
    ctrl(app, 'p');
    assert_eq!(screen(app, 80, 14), before);
    assert_eq!(app.index(), 0);
    press(app, 'i');
    ctrl(app, 'n');
    assert_eq!(app.index(), 1);
    ctrl(app, 'p');

    assert_eq!(app.preview_scroll, 0);
    app.handle_key(make_key(KeyCode::Char('J')));
    assert!(app.preview_scroll > 0);
    app.handle_key(make_key(KeyCode::Char('K')));
    assert_eq!(app.preview_scroll, 0);

    app.handle_key(make_key(KeyCode::Char('/')));
    assert!(app.search_mode());

    app.handle_key(make_key(KeyCode::Char('s')));
    app.handle_key(make_key(KeyCode::Char('k')));
    app.handle_key(make_key(KeyCode::Char('i')));
    app.handle_key(make_key(KeyCode::Char('l')));
    app.handle_key(make_key(KeyCode::Char('l')));
    assert_eq!(app.filtered_skills().len(), 3);

    // Navigate inside search mode with Ctrl+N
    app.handle_key(make_ctrl_key(KeyCode::Char('n')));
    assert_eq!(app.index(), 1);

    // Exit search mode
    app.handle_key(make_key(KeyCode::Enter));
    assert!(!app.search_mode());
}

mod common;
use common::{json_file, toml_file, write, Fixture};
use std::ffi::OsString;
use std::fs;

struct IsolatedEnvironment(Vec<(&'static str, Option<OsString>)>);
impl IsolatedEnvironment {
    fn capture() -> Self {
        let keys = [
            "HOME",
            "USERPROFILE",
            "ACM_CATALOG_DIR",
            "PATH",
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
        ];
        let original = keys
            .into_iter()
            .map(|key| (key, std::env::var_os(key)))
            .collect();
        Self(original)
    }
    fn new(fixture: &Fixture) -> Self {
        let original = Self::capture();
        std::env::set_var("HOME", &fixture.home);
        std::env::set_var("USERPROFILE", &fixture.home);
        std::env::set_var("ACM_CATALOG_DIR", &fixture.catalog);
        std::env::remove_var("CODEX_HOME");
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        original
    }
    #[cfg(unix)]
    fn providers(&self, fixture: &Fixture) {
        let mut paths = vec![fixture.providers()];
        paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    }
}
impl Drop for IsolatedEnvironment {
    fn drop(&mut self) {
        for (key, value) in &self.0 {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn catalog_skill() {
    add_skill(
        "alpha",
        "---\nname: alpha\ndescription: An isolated test skill.\n---\nOriginal content",
    )
    .unwrap();
}

#[test]
fn tui_deletion_preserves_partial_results_and_reports_failure() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    let targets = vec![TargetName::Claude, TargetName::Grok];
    agent_config_manager::core::skill::skill_add(&fixture.project, "alpha", &targets, None)
        .unwrap();
    let mut app = App::new(fixture.project.clone(), targets);
    let blocked = fixture.project.join(".grok/config.toml");
    fs::write(&blocked, "invalid = [").unwrap();
    app.handle_key(make_key(KeyCode::Char('d')));
    app.handle_key(make_key(KeyCode::Char('y')));
    let message = result_text(&mut app);
    assert!(message.contains("Claude Code  解除しました"), "{message}");
    assert!(message.contains("Grok  失敗"), "{message}");
    assert!(message.contains("再試行の対象  Grok"), "{message}");
    assert!(message.contains("Refresh: Error:"), "{message}");
    assert!(!fixture.project.join(".claude/skills/alpha").exists());
    assert_eq!(fs::read_to_string(blocked).unwrap(), "invalid = [");
}

#[test]
fn tui_empty_search_update_and_unconfigured_target_never_mutate() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Codex]);
    app.handle_key(make_key(KeyCode::Char('c')));
    assert!(!app.editing());
    assert!(!fixture.project.join(".claude").exists());
    agent_config_manager::core::skill::skill_add(
        &fixture.project,
        "alpha",
        &[TargetName::Codex],
        None,
    )
    .unwrap();
    let destination = fixture.project.join(".codex/skills/alpha/SKILL.md");
    let original = fs::read(&destination).unwrap();
    write(
        &fixture.catalog.join("skills/alpha/SKILL.md"),
        "---\nname: alpha\ndescription: Changed upstream.\n---\nChanged",
    );
    app.refresh().unwrap();
    app.search_query = "does-not-exist".into();
    app.handle_key(make_key(KeyCode::Char('u')));
    assert!(result_text(&mut app).contains("選択できる項目"));
    assert_eq!(fs::read(&destination).unwrap(), original);
}

#[test]
fn tui_update_and_doctor_errors_replace_stale_success_messages() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Grok]);
    write(&fixture.project.join(".grok/config.toml"), "invalid = [");
    app.outcome = Some("Previous operation succeeded".into());
    press(&mut app, 'u');
    press(&mut app, 'y');
    assert!(result_text(&mut app).contains("失敗した処理  スキルの更新"));
    enter(&mut app);
    app.active_tab = ActiveTab::Doctor;
    app.handle_key(make_key(KeyCode::Char(' ')));
    app.handle_key(make_key(KeyCode::Char('y')));
    let message = result_text(&mut app);
    assert!(message.contains("残っている警告・エラー"), "{message}");
    assert!(app.doctor_report.as_ref().unwrap().has_errors);
}

#[test]
fn tui_editor_selects_configured_target_and_preserves_disabled_state() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    write(
        &fixture.project.join(".mcp.json"),
        r#"{"mcpServers":{"echo":{"command":"echo","args":["claude"]}}}"#,
    );
    let codex = fixture.project.join(".codex/config.toml");
    write(&codex, "# keep this comment\n[mcp_servers.echo]\ncommand = 'echo'\nargs = ['codex']\nenabled = false\ncustom_field = 'retain'\n");
    let before_claude = fs::read(fixture.project.join(".mcp.json")).unwrap();
    let mut app = App::new(
        fixture.project.clone(),
        vec![TargetName::Claude, TargetName::Codex],
    );
    app.active_tab = ActiveTab::Mcp;
    app.handle_key(make_key(KeyCode::Char('e')));
    assert!(app.pending_editor_file.is_none());
    assert_eq!(app.pending_edit_targets().len(), 2);
    app.handle_key(make_key(KeyCode::Char('x')));
    assert!(app.pending_edit_targets().is_empty());
    let editor = app.pending_editor_file.take().unwrap();
    assert_ne!(editor, codex);
    assert_eq!(json_file(&editor)["args"][0], "codex");
    fs::write(&editor, r#"{"command":"echo","args":["edited"]}"#).unwrap();
    app.complete_editor(&editor, Ok(()));
    assert!(result_text(&mut app).contains("Updated MCP echo on codex"));
    assert_eq!(
        toml_file(&codex)["mcp_servers"]["echo"]["args"][0],
        "edited"
    );
    assert_eq!(toml_file(&codex)["mcp_servers"]["echo"]["enabled"], false);
    assert_eq!(
        toml_file(&codex)["mcp_servers"]["echo"]["custom_field"],
        "retain"
    );
    assert!(fs::read_to_string(&codex)
        .unwrap()
        .contains("# keep this comment"));
    assert_eq!(
        fs::read(fixture.project.join(".mcp.json")).unwrap(),
        before_claude
    );
}

#[test]
fn tui_mcp_editor_rejects_invalid_or_concurrently_changed_recipes() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let config = fixture.project.join(".codex/config.toml");
    write(
        &config,
        "[mcp_servers.echo]\ncommand = 'echo'\nargs = ['original']\n",
    );
    let original = fs::read(&config).unwrap();
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Codex]);
    app.active_tab = ActiveTab::Mcp;
    app.handle_key(make_key(KeyCode::Char('e')));
    let file = app.pending_editor_file.take().unwrap();
    fs::write(&file, r#"{"command":"echo","argument_typo":["lost"]}"#).unwrap();
    app.complete_editor(&file, Ok(()));
    assert!(result_text(&mut app).contains("Unknown MCP recipe field"));
    assert_eq!(fs::read(&config).unwrap(), original);
    app.handle_key(make_key(KeyCode::Char('e')));
    let file = app.pending_editor_file.take().unwrap();
    fs::write(&file, r#"{"command":"echo","args":["my edit"]}"#).unwrap();
    write(
        &config,
        "[mcp_servers.echo]\ncommand = 'echo'\nargs = ['concurrent edit']\n",
    );
    app.complete_editor(&file, Ok(()));
    assert!(result_text(&mut app).contains("conflict"));
    assert_eq!(
        toml_file(&config)["mcp_servers"]["echo"]["args"][0],
        "concurrent edit"
    );
}

#[test]
fn tui_inline_skill_preview_and_plugin_edit_respect_targets() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let skill = fixture.project.join(".codex/skills/inline/SKILL.md");
    write(
        &skill,
        "---\nname: inline\ndescription: Codex only.\n---\nCodex preview",
    );
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Codex]);
    app.handle_key(make_key(KeyCode::Char('e')));
    assert_eq!(app.pending_editor_file.take().unwrap(), skill);
    assert_eq!(app.skill_editor_path("inline").unwrap(), skill);
    for target in ["claude", "codex"] {
        write(
            &fixture
                .catalog
                .join(format!("plugins/test/.{target}-plugin/plugin.json")),
            r#"{"name":"test","version":"1"}"#,
        );
    }
    app.refresh().unwrap();
    app.active_tab = ActiveTab::Plugins;
    app.handle_key(make_key(KeyCode::Char('e')));
    assert_eq!(
        app.pending_editor_file.take().unwrap(),
        fixture
            .catalog
            .join("plugins/test/.codex-plugin/plugin.json")
    );
}

#[cfg(unix)]
#[test]
fn tui_native_plugin_failure_never_claims_uninstalled() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let env = IsolatedEnvironment::new(&fixture);
    env.providers(&fixture);
    let plugin = fixture.file(
        "source/.codex-plugin/plugin.json",
        r#"{"name":"test","version":"1.0"}"#,
    );
    agent_config_manager::core::plugin::plugin_import(
        plugin.parent().unwrap().parent().unwrap(),
        None,
        false,
    )
    .unwrap();
    agent_config_manager::core::plugin::plugin_install(&fixture.home, "test", &[TargetName::Codex])
        .unwrap();
    let mut app = App::new(fixture.home.clone(), vec![TargetName::Codex]);
    app.active_tab = ActiveTab::Plugins;
    fixture.file("home/fail-provider", "fail");
    app.handle_key(make_key(KeyCode::Char('d')));
    app.handle_key(make_key(KeyCode::Char('y')));
    let message = result_text(&mut app);
    assert!(message.contains("Codex  失敗"), "{message}");
    assert!(!message.contains("Codex  解除しました"), "{message}");
    assert!(app.plugins[0].enabled);
}

#[cfg(unix)]
#[test]
fn tui_claude_home_editor_delegates_and_failed_editor_does_not_apply() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let env = IsolatedEnvironment::new(&fixture);
    env.providers(&fixture);
    let config = fixture.home.join(".claude.json");
    write(
        &config,
        r#"{"mcpServers":{"echo":{"command":"echo","args":["original"],"custom":"keep"}},"runtimeState":{"keep":true}}"#,
    );
    let mut app = App::new(fixture.home.clone(), vec![TargetName::Claude]);
    app.active_tab = ActiveTab::Mcp;
    app.handle_key(make_key(KeyCode::Char('e')));
    let file = app.pending_editor_file.take().unwrap();
    fs::write(&file, r#"{"command":"echo","args":["cancelled"]}"#).unwrap();
    app.complete_editor(&file, Err(anyhow::anyhow!("editor failed")));
    assert!(result_text(&mut app).contains("editor failed"));
    assert!(!fixture.home.join("calls.jsonl").exists());
    assert_eq!(
        json_file(&config)["mcpServers"]["echo"]["args"][0],
        "original"
    );
    app.handle_key(make_key(KeyCode::Char('e')));
    let file = app.pending_editor_file.take().unwrap();
    fs::write(&file, r#"{"command":"echo","args":["applied"]}"#).unwrap();
    app.complete_editor(&file, Ok(()));
    assert!(result_text(&mut app).contains("Updated MCP echo on claude"));
    let calls = fs::read_to_string(fixture.home.join("calls.jsonl")).unwrap();
    assert!(calls.contains("add-json"));
    assert_eq!(
        json_file(&config)["mcpServers"]["echo"]["args"][0],
        "applied"
    );
    assert_eq!(json_file(&config)["mcpServers"]["echo"]["custom"], "keep");
    fixture.file("home/fail-provider", "fail");
    app.handle_key(make_key(KeyCode::Char('e')));
    let file = app.pending_editor_file.take().unwrap();
    fs::write(&file, r#"{"command":"echo","args":["failed apply"]}"#).unwrap();
    app.complete_editor(&file, Ok(()));
    assert!(result_text(&mut app).contains("Error editing"));
    assert_eq!(
        json_file(&config)["mcpServers"]["echo"]["args"][0],
        "applied"
    );
}

#[cfg(unix)]
#[test]
fn external_editor_checks_exit_status_spawn_errors_and_quoted_arguments() {
    use agent_config_manager::tui::app::run_external_editor;
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let file = fixture.temp.path().join("file with spaces.json");
    let editor = fixture.file(
        "editor with spaces",
        "#!/bin/sh\nprintf '%s' \"$1\" > \"$2\"\n",
    );
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o755)).unwrap();
    run_external_editor(
        &format!("'{}' 'argument with spaces'", editor.display()),
        &file,
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "argument with spaces");
    assert!(run_external_editor("/bin/sh -c 'exit 23'", &file)
        .unwrap_err()
        .to_string()
        .contains("unsuccessfully"));
    assert!(run_external_editor("/missing/editor", &file)
        .unwrap_err()
        .to_string()
        .contains("Could not start"));
    assert!(run_external_editor("", &file)
        .unwrap_err()
        .to_string()
        .contains("empty"));
    assert!(run_external_editor("'unterminated", &file)
        .unwrap_err()
        .to_string()
        .contains("unterminated"));
}

#[cfg(unix)]
#[test]
fn tui_repair_filesystem_failure_is_visible() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let dir = fixture.project.join(".codex/skills");
    fs::create_dir_all(&dir).unwrap();
    symlink(fixture.temp.path().join("missing"), dir.join("dangling")).unwrap();
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Codex]);
    app.active_tab = ActiveTab::Doctor;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    app.handle_key(make_key(KeyCode::Char(' ')));
    app.handle_key(make_key(KeyCode::Char('y')));
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    // Root can remove entries despite directory permissions; ordinary users exercise the failure.
    if fs::symlink_metadata(dir.join("dangling")).is_ok() {
        let message = result_text(&mut app);
        assert!(message.contains("修復に失敗"), "{message}");
        assert!(!message.contains("修復済み"), "{message}");
    }
}

#[test]
fn tui_home_scope_cannot_be_mislabelled_as_project() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = App::new(fixture.home.clone(), vec![TargetName::Codex]);
    app.handle_key(make_key(KeyCode::Char('H')));
    assert!(app.is_home_scope);
    assert_eq!(app.project_root, fixture.home);
    assert!(result_text(&mut app).contains("プロジェクト内で acm"));
}

#[test]
fn tui_plugin_update_failure_is_visible_and_preserves_catalog() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let source = fixture.file(
        "source/.codex-plugin/plugin.json",
        r#"{"name":"test","version":"1.0"}"#,
    );
    agent_config_manager::core::plugin::plugin_import(
        source.parent().unwrap().parent().unwrap(),
        None,
        false,
    )
    .unwrap();
    let catalog_manifest = fixture
        .catalog
        .join("plugins/test/.codex-plugin/plugin.json");
    let before = fs::read(&catalog_manifest).unwrap();
    let mut app = App::new(fixture.home.clone(), vec![TargetName::Codex]);
    app.active_tab = ActiveTab::Plugins;
    fs::write(&source, "invalid JSON").unwrap();
    press(&mut app, 'u');
    press(&mut app, 'y');
    assert!(result_text(&mut app).contains("プラグイン test の更新に失敗"));
    assert_eq!(fs::read(&catalog_manifest).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn tui_disabled_claude_recipe_can_be_edited_without_activation() {
    let _lock = TUI_TEST_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let fixture = Fixture::new();
    let env = IsolatedEnvironment::new(&fixture);
    env.providers(&fixture);
    let config = fixture.home.join(".claude.json");
    write(
        &config,
        r#"{"mcpServers":{"echo":{"command":"echo","args":["original"]}}}"#,
    );
    agent_config_manager::adapters::set_mcp_enabled(TargetName::Claude, &config, "echo", false)
        .unwrap();
    let calls = fs::read(fixture.home.join("calls.jsonl")).unwrap();
    let mut app = App::new(fixture.home.clone(), vec![TargetName::Claude]);
    app.active_tab = ActiveTab::Mcp;
    app.handle_key(make_key(KeyCode::Char('e')));
    let file = app.pending_editor_file.take().unwrap();
    fs::write(&file, r#"{"command":"echo","args":["saved edit"]}"#).unwrap();
    app.complete_editor(&file, Ok(()));
    assert!(result_text(&mut app).contains("Updated MCP echo on claude"));
    assert_eq!(fs::read(fixture.home.join("calls.jsonl")).unwrap(), calls);
    assert!(json_file(&config)["mcpServers"].get("echo").is_none());
    let servers =
        agent_config_manager::adapters::get_mcp_servers(TargetName::Claude, &config).unwrap();
    assert!(!servers["echo"].enabled);
    assert_eq!(
        servers["echo"]
            .recipe
            .as_ref()
            .unwrap()
            .args
            .as_ref()
            .unwrap()[0],
        "saved edit"
    );
}

fn result_text(app: &mut App) -> String {
    let was_open = app.overlay() == Some(agent_config_manager::tui::app::Overlay::Result);
    if !was_open {
        press(app, '!');
    }
    assert!(app.overlay() == Some(agent_config_manager::tui::app::Overlay::Result));
    let text = screen(app, 120, 40);
    assert!(text.contains("操作結果"));
    if !was_open {
        enter(app);
    }
    text
}

fn screen(app: &mut App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| agent_config_manager::tui::ui::render(frame, app))
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        // Ratatui reserves a continuation cell for each wide character.
        .scan(0usize, |skip, cell| {
            if *skip > 0 {
                *skip -= 1;
                return Some("");
            }
            *skip = unicode_width::UnicodeWidthStr::width(cell.symbol()).saturating_sub(1);
            Some(cell.symbol())
        })
        .collect()
}

fn ctrl(app: &mut App, c: char) {
    app.handle_key(make_ctrl_key(KeyCode::Char(c)));
}
fn press(app: &mut App, c: char) {
    app.handle_key(make_key(KeyCode::Char(c)));
}

#[test]
fn emacs_query_editor_handles_multibyte_input_and_tab_local_state() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Claude]);
    ctrl(&mut app, 's');
    for c in "a猫pha".chars() {
        press(&mut app, c);
    }
    ctrl(&mut app, 'a');
    ctrl(&mut app, 'f');
    ctrl(&mut app, 'd');
    press(&mut app, 'l');
    assert_eq!(app.search_query, "alpha");
    ctrl(&mut app, 'e');
    press(&mut app, ' ');
    press(&mut app, '語');
    ctrl(&mut app, 'w');
    ctrl(&mut app, 'b');
    ctrl(&mut app, 'k');
    assert_eq!(app.search_query, "alpha");
    app.handle_key(make_key(KeyCode::Enter));
    press(&mut app, 'f');
    assert!(screen(&mut app, 80, 24).contains("該当なし"));
    press(&mut app, '2');
    assert!(app.search_query.is_empty());
    app.handle_key(make_key(KeyCode::BackTab));
    assert_eq!(app.search_query, "alpha");
    assert!(app.filtered_skills().is_empty());
    press(&mut app, '/');
    ctrl(&mut app, 'u');
    assert_eq!(app.search_query, "");
    ctrl(&mut app, 'g');
    assert_eq!(app.search_query, "alpha");
    ctrl(&mut app, 'g');
    assert_eq!(app.filtered_skills().len(), 1);
    assert!(app.running);
    assert!(!fixture.project.join(".claude/skills/alpha").exists());
}

#[test]
fn review_is_modal_cancellable_and_can_apply_to_only_one_target() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    let mut app = App::new(
        fixture.project.clone(),
        vec![TargetName::Claude, TargetName::Codex],
    );
    let dest = fixture.project.join(".codex/skills/alpha");
    ctrl(&mut app, 'f');
    ctrl(&mut app, 'n');
    press(&mut app, ' ');
    press(&mut app, 'H');
    press(&mut app, '2');
    enter(&mut app);
    assert!(screen(&mut app, 90, 20).contains("追加する   Codex"));
    assert!(!app.is_home_scope);
    ctrl(&mut app, 'g');
    assert!(app.editing());
    ctrl(&mut app, 'b');
    press(&mut app, 'y');
    assert!(!app.editing());
    assert!(!dest.exists());
    enter(&mut app);
    ctrl(&mut app, 'n');
    press(&mut app, ' ');
    enter(&mut app);
    press(&mut app, 'y');
    assert!(dest.exists());
    assert!(!fixture.project.join(".claude/skills/alpha").exists());
    enter(&mut app);
    press(&mut app, 'd');
    press(&mut app, 'n');
    assert!(dest.exists());
    press(&mut app, '!');
    assert!(screen(&mut app, 80, 18).contains("操作結果"));
    ctrl(&mut app, 'g');
    assert!(app.overlay().is_none());
}

fn enter(app: &mut App) {
    app.handle_key(make_key(KeyCode::Enter));
}

#[test]
fn mixed_changes_wait_for_confirmation() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    agent_config_manager::core::skill::skill_add(
        &fixture.project,
        "alpha",
        &[TargetName::Claude],
        None,
    )
    .unwrap();
    let mut app = App::new(
        fixture.project.clone(),
        vec![TargetName::Claude, TargetName::Codex],
    );
    let old = fixture.project.join(".claude/skills/alpha");
    let new = fixture.project.join(".codex/skills/alpha");
    enter(&mut app);
    assert!(screen(&mut app, 48, 14).contains("Claude Code"));
    press(&mut app, ' ');
    ctrl(&mut app, 'n');
    press(&mut app, ' ');
    enter(&mut app);
    let review = screen(&mut app, 96, 24);
    assert!(review.contains("解除する") && review.contains("追加する"));
    assert!(review.contains("削除"));
    enter(&mut app);
    assert!(old.exists() && !new.exists());
    press(&mut app, 'y');
    assert!(!old.exists() && new.exists());
}

#[test]
fn doctor_supports_paging_filtering_and_narrow_layouts() {
    use agent_config_manager::core::doctor::{CheckStatus, DiagnosticCheck, DiagnosticReport};
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Claude]);
    app.active_tab = ActiveTab::Doctor;
    app.doctor_report = Some(DiagnosticReport {
        checks: (0..32)
            .map(|i| DiagnosticCheck {
                category: "Fixture".into(),
                title: format!("Check {i}"),
                status: if i == 31 {
                    CheckStatus::Warning
                } else {
                    CheckStatus::Pass
                },
                detail: Some("日本語の説明 ".repeat(80)),
                fix_applied: None,
            })
            .collect(),
        ..Default::default()
    });
    for (w, h) in [(1, 1), (32, 9), (50, 14), (80, 24), (132, 38)] {
        screen(&mut app, w, h);
        press(&mut app, '?');
        screen(&mut app, w, h);
        ctrl(&mut app, 'g');
    }
    screen(&mut app, 50, 14);
    ctrl(&mut app, 'v');
    assert_eq!(app.index(), app.page_size);
    app.handle_key(KeyEvent::new(KeyCode::Char('v'), KeyModifiers::ALT));
    assert_eq!(app.index(), 0);
    ctrl(&mut app, 'e');
    assert!(screen(&mut app, 50, 14).contains("Check 31"));
    press(&mut app, 'f');
    assert_eq!(app.rows().len(), 1);
    ctrl(&mut app, 'f');
    assert!(screen(&mut app, 50, 14).contains("警告"));
    press(&mut app, 'J');
    screen(&mut app, 50, 14);
    assert!(app.preview_scroll > 0);
    ctrl(&mut app, 'b');
    assert!(!app.expanded());
    press(&mut app, ' ');
    assert!(screen(&mut app, 80, 24).contains("隠れた項目"));
    press(&mut app, 'n');
    assert_eq!(app.rows().len(), 1);
}

fn batch_fixture(fixture: &Fixture, targets: Vec<TargetName>) -> App {
    for name in ["alpha", "beta", "other"] {
        add_skill(
            name,
            &format!("---\nname: {name}\ndescription: Test skill.\n---\n{name}"),
        )
        .unwrap();
    }
    App::new(fixture.project.clone(), targets)
}

#[test]
fn batch_distributes_only_missing_pairs_across_searches() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = batch_fixture(&fixture, vec![TargetName::Claude, TargetName::Codex]);
    let existing = fixture.project.join(".claude/skills/alpha/SKILL.md");
    write(&existing, "local edits");
    app.refresh().unwrap();
    press(&mut app, ' ');
    press(&mut app, '/');
    for c in "beta".chars() {
        press(&mut app, c);
    }
    enter(&mut app);
    press(&mut app, 'a');
    assert!(screen(&mut app, 90, 20).contains("非表示1件"));
    ctrl(&mut app, 'f');
    press(&mut app, ' ');
    ctrl(&mut app, 'n');
    press(&mut app, ' ');
    enter(&mut app);
    let review = screen(&mut app, 90, 20);
    assert!(review.contains("追加3件") && review.contains("配布済み1件"));
    assert_eq!(review.matches("+ alpha").count(), 1);
    assert_eq!(review.matches("+ beta").count(), 2);
    ctrl(&mut app, 'g');
    assert!(!fixture.project.join(".codex").exists());
    enter(&mut app);
    press(&mut app, 'y');
    assert!(screen(&mut app, 90, 20).contains("3件追加"));
    assert_eq!(fs::read_to_string(&existing).unwrap(), "local edits");
    for provider in [".claude", ".codex"] {
        let skills = fixture.project.join(provider).join("skills");
        for name in ["alpha", "beta"] {
            assert!(skills.join(name).join("SKILL.md").is_file());
        }
        assert!(!skills.join("other").exists());
    }
}

#[test]
fn batch_select_all_cancels_and_clears_on_scope_change() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = batch_fixture(&fixture, vec![TargetName::Claude, TargetName::Codex]);
    press(&mut app, 'a');
    enter(&mut app);
    press(&mut app, 'a');
    assert!(screen(&mut app, 42, 12).contains("追加6件"));
    press(&mut app, 'a');
    assert!(app.changes.is_empty());
    press(&mut app, 'a');
    ctrl(&mut app, 'b');
    press(&mut app, 'y');
    assert!(!app.editing() && app.changes.is_empty());
    assert!(screen(&mut app, 80, 18).contains("3件選択中"));
    press(&mut app, 'H');
    assert!(!screen(&mut app, 80, 18).contains("一括配布"));
    assert!(!fixture.project.join(".claude").exists());
    assert!(!fixture.project.join(".codex").exists());
}

#[test]
fn batch_preserves_late_files_and_reports_partial_failure() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = batch_fixture(&fixture, vec![TargetName::Claude, TargetName::Grok]);
    press(&mut app, ' ');
    enter(&mut app);
    press(&mut app, 'a');
    assert_eq!(app.changes, vec![TargetName::Claude]);
    assert!(screen(&mut app, 100, 18).contains("部分配布できません"));
    ctrl(&mut app, 'g');
    press(&mut app, 'y');
    ctrl(&mut app, 'n');
    press(&mut app, ' ');
    enter(&mut app);
    press(&mut app, ' ');
    enter(&mut app);
    let path = fixture.project.join(".claude/skills/alpha/SKILL.md");
    write(&path, "preserve");
    press(&mut app, 'y');
    assert!(screen(&mut app, 100, 20).contains("追加 1件  失敗 1件"));
    assert_eq!(fs::read_to_string(path).unwrap(), "preserve");
    assert!(fixture
        .project
        .join(".claude/skills/beta/SKILL.md")
        .is_file());
    assert!(!fixture.project.join(".grok").exists());
}

fn mark_two(app: &mut App) {
    ctrl(app, 'a');
    press(app, ' ');
    ctrl(app, 'n');
    press(app, ' ');
}

fn confirm_batch(app: &mut App, action: char) {
    press(app, action);
    assert!(app.editing());
    press(app, 'a');
    enter(app);
    press(app, 'y');
    enter(app);
}

#[test]
fn skill_batch_diff_update_removal_and_durable_undo() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let targets = vec![TargetName::Claude, TargetName::Codex];
    let mut app = batch_fixture(&fixture, targets.clone());
    mark_two(&mut app);
    enter(&mut app);
    press(&mut app, 'a');
    enter(&mut app);
    press(&mut app, 'y');
    enter(&mut app);
    let copy = fixture.project.join(".codex/skills/alpha/SKILL.md");
    let original = fs::read_to_string(&copy).unwrap();
    for name in ["alpha", "beta"] {
        write(
            &fixture.catalog.join(format!("skills/{name}/SKILL.md")),
            &format!("---\nname: {name}\ndescription: Test skill.\n---\nChanged {name}"),
        );
    }
    app.refresh().unwrap();
    mark_two(&mut app);
    press(&mut app, 'u');
    press(&mut app, 'a');
    enter(&mut app);
    let review = screen(&mut app, 104, 38);
    assert!(
        review.contains("- alpha") && review.contains("+ Changed alpha"),
        "{review}"
    );
    assert_eq!(fs::read_to_string(&copy).unwrap(), original);
    press(&mut app, 'y');
    enter(&mut app);
    for provider in [".claude", ".codex"] {
        for name in ["alpha", "beta"] {
            let p = fixture
                .project
                .join(format!("{provider}/skills/{name}/SKILL.md"));
            assert!(fs::read_to_string(p).unwrap().contains("Changed"));
        }
    }
    mark_two(&mut app);
    confirm_batch(&mut app, 'd');
    assert!(!copy.exists());
    let mut app = App::new(fixture.project.clone(), targets);
    press(&mut app, 'h');
    assert!(screen(&mut app, 100, 28).contains("解除"));
    press(&mut app, 'z');
    assert!(!copy.exists());
    press(&mut app, 'y');
    assert!(fs::read_to_string(&copy).unwrap().contains("Changed"));
    enter(&mut app);
    press(&mut app, 'z');
    press(&mut app, 'y');
    assert_eq!(fs::read_to_string(&copy).unwrap(), original);
    enter(&mut app);
    write(&copy, "manually changed");
    press(&mut app, 'z');
    press(&mut app, 'y');
    assert!(result_text(&mut app).contains("失敗"));
    assert_eq!(fs::read_to_string(&copy).unwrap(), "manually changed");
    assert!(!fixture.project.join(".claude/skills/alpha").exists());

    // Only the failed receipt remains pending after restarting the application.
    write(&copy, &original);
    let mut restarted = App::new(
        fixture.project.clone(),
        vec![TargetName::Claude, TargetName::Codex],
    );
    press(&mut restarted, 'z');
    press(&mut restarted, 'y');
    let results = result_text(&mut restarted);
    assert!(
        results.contains("alpha  codex  取り消しました"),
        "{results}"
    );
    assert!(
        !results.contains("失敗") && !results.contains("beta") && !results.contains("claude"),
        "{results}"
    );
    assert!(!copy.exists());
}

#[test]
fn review_detects_edits_between_preview_and_commit() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = batch_fixture(&fixture, vec![TargetName::Codex]);
    enter(&mut app);
    press(&mut app, ' ');
    enter(&mut app);
    press(&mut app, 'y');
    enter(&mut app);
    let copy = fixture.project.join(".codex/skills/alpha/SKILL.md");
    let original = fs::read_to_string(&copy).unwrap();
    let source = fixture.catalog.join("skills/alpha/SKILL.md");
    write(&source, &format!("{original}\npreview"));
    app.refresh().unwrap();
    press(&mut app, 'u');
    write(&source, &format!("{original}\nlater"));
    press(&mut app, 'y');
    assert_eq!(fs::read_to_string(&copy).unwrap(), original);
    enter(&mut app);
    press(&mut app, 'd');
    write(&copy, "later change");
    press(&mut app, 'y');
    assert_eq!(fs::read_to_string(&copy).unwrap(), "later change");
}

#[test]
fn sets_description_and_matrix_position_survive_restart() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let targets = vec![TargetName::Claude, TargetName::Codex];
    let mut app = batch_fixture(&fixture, targets.clone());
    mark_two(&mut app);
    press(&mut app, 's');
    for c in "開発用".chars() {
        press(&mut app, c);
    }
    enter(&mut app);
    press(&mut app, 'm');
    press(&mut app, '/');
    for c in "Test skill".chars() {
        press(&mut app, c);
    }
    enter(&mut app);
    assert_eq!(app.filtered_skills().len(), 3);
    ctrl(&mut app, 'e');
    app.save_position().unwrap();
    let mut app = App::new(fixture.project.clone(), targets);
    app.restore_position().unwrap();
    assert_eq!(app.index(), 2);
    assert_eq!(app.search_query, "Test skill");
    let grid = screen(&mut app, 92, 18);
    assert!(grid.contains("配布状況") && grid.contains("Claude Code") && grid.contains("Codex"));
    assert!(!grid.contains("[x]"));
    press(&mut app, ']');
    assert!(screen(&mut app, 36, 12).contains("Codex"));
    press(&mut app, 'l');
    assert!(screen(&mut app, 90, 20).contains("開発用"));
    enter(&mut app);
    assert_eq!(screen(&mut app, 94, 20).matches("[x]").count(), 2);
    press(&mut app, 'l');
    press(&mut app, 'd');
    press(&mut app, 'y');
    enter(&mut app);
    press(&mut app, 'l');
    assert!(!screen(&mut app, 90, 20).contains("開発用"));
    assert!(!fixture.project.join(".codex").exists());
}

#[cfg(unix)]
#[test]
fn home_link_and_registry_undo_preserve_payload_and_unknown_configuration() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    let config = fixture.home.join(".grok/config.toml");
    write(&config, "# keep\nunrelated = 42\n");
    let mut app = App::new(
        fixture.home.clone(),
        vec![TargetName::Claude, TargetName::Grok],
    );
    press(&mut app, ' ');
    enter(&mut app);
    press(&mut app, 'a');
    enter(&mut app);
    press(&mut app, 'y');
    enter(&mut app);
    let link = fixture.home.join(".claude/skills/alpha");
    assert!(link.is_symlink());
    let original = fs::read_link(&link).unwrap();
    press(&mut app, 'd');
    press(&mut app, 'y');
    enter(&mut app);
    assert!(!link.exists());
    press(&mut app, 'z');
    press(&mut app, 'y');
    enter(&mut app);
    assert_eq!(fs::read_link(&link).unwrap(), original);
    press(&mut app, 'z');
    press(&mut app, 'y');
    assert!(!link.is_symlink());
    assert!(fixture.catalog.join("skills/alpha/SKILL.md").exists());
    assert_eq!(toml_file(&config)["unrelated"], 42);
    assert!(toml_file(&config)["skills"].get("paths").is_none());
}

#[test]
fn mouse_clicks_follow_layout_and_wheel_scrolls_details() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = batch_fixture(&fixture, vec![TargetName::Claude, TargetName::Codex]);
    let click = MouseEventKind::Down(MouseButton::Left);
    let event = |column, row, kind| MouseEvent {
        column,
        row,
        kind,
        modifiers: KeyModifiers::NONE,
    };
    screen(&mut app, 96, 20);
    app.handle_mouse(event(4, 5, click));
    assert!(screen(&mut app, 96, 20).contains("1件選択中"));
    app.handle_mouse(event(52, 7, click));
    assert_eq!(app.changes, vec![TargetName::Codex]);
    assert!(!fixture.project.join(".codex").exists());
    ctrl(&mut app, 'g');
    press(&mut app, 'y');
    press(&mut app, 'i');
    screen(&mut app, 60, 12);
    app.handle_mouse(event(6, 6, MouseEventKind::ScrollDown));
    assert_eq!(app.index(), 0);
    assert!(app.preview_scroll > 0);
}

#[test]
fn registry_review_and_undo_do_not_overwrite_later_changes() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    let mut app = batch_fixture(&fixture, vec![TargetName::Grok]);
    let config = fixture.project.join(".grok/config.toml");
    press(&mut app, 'a');
    enter(&mut app);
    press(&mut app, 'a');
    enter(&mut app);
    write(&config, "[skills]\ndisabled = ['other']\n");
    press(&mut app, 'y');
    assert!(result_text(&mut app).contains("失敗"));
    assert_eq!(toml_file(&config)["skills"]["disabled"][0], "other");
    enter(&mut app);
    enter(&mut app);
    press(&mut app, 'a');
    enter(&mut app);
    press(&mut app, 'y');
    assert!(!result_text(&mut app).contains("失敗"));
    enter(&mut app);
    assert_eq!(
        toml_file(&config)["skills"]["disabled"],
        serde_json::json!([])
    );
    press(&mut app, 'z');
    press(&mut app, 'y');
    assert_eq!(toml_file(&config)["skills"]["disabled"][0], "other");
    assert!(toml_file(&config)["skills"].get("paths").is_none());
}

#[test]
fn tui_enables_missing_mcp_from_catalog_without_copying_local_changes() {
    let _lock = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    fixture.ok(&[
        "-g",
        "mcp",
        "add",
        "@scope/server-echo",
        "--command",
        "other",
    ]);
    fixture.ok(&["-g", "mcp", "add", "echo", "--command", "catalog"]);
    let _env = IsolatedEnvironment::new(&fixture);
    let claude = fixture.project.join(".mcp.json");
    write(&claude, r#"{"mcpServers":{"echo":{"command":"local"}}}"#);
    let mut app = App::new(
        fixture.project.clone(),
        vec![TargetName::Claude, TargetName::Codex],
    );
    app.active_tab = ActiveTab::Mcp;
    for code in [
        KeyCode::Right,
        KeyCode::Down,
        KeyCode::Char(' '),
        KeyCode::Enter,
        KeyCode::Char('y'),
    ] {
        app.handle_key(make_key(code));
    }
    assert_eq!(json_file(&claude)["mcpServers"]["echo"]["command"], "local");
    assert_eq!(
        toml_file(&fixture.project.join(".codex/config.toml"))["mcp_servers"]["echo"]["command"],
        "catalog"
    );
}

#[test]
fn tui_warns_about_ignored_project_mcp_config() {
    let _lock = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    f.ok(&["-g", "mcp", "add", "echo", "--command", "catalog"]);
    let _env = IsolatedEnvironment::new(&f);
    write(
        &f.project.join(".mcp.json"),
        r#"{"mcpServers":{"echo":{"command":"local"}}}"#,
    );
    let mut app = App::new(
        f.project.clone(),
        vec![TargetName::Claude, TargetName::Antigravity],
    );
    press(&mut app, '2');
    for code in [
        KeyCode::Right,
        KeyCode::Down,
        KeyCode::Char(' '),
        KeyCode::Enter,
        KeyCode::Char('y'),
    ] {
        app.handle_key(make_key(code));
    }
    assert!(f.project.join(".agents/mcp_config.json").is_file());
    let text = screen(&mut app, 100, 25);
    assert!(text.contains("--home"), "{text}");
    assert!(!text.contains("有効にしました"));
}

#[cfg(unix)]
#[test]
fn tui_selects_the_filtered_doctor_repair_report() {
    let _lock = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    let link = f.project.join(".codex/skills/lostlink");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(f.temp.path().join("missing"), &link).unwrap();
    let mut app = App::new(f.project.clone(), vec![TargetName::Codex]);
    for key in "4/lostlink".chars() {
        press(&mut app, key);
    }
    enter(&mut app);
    press(&mut app, ' ');
    press(&mut app, 'y');
    enter(&mut app);
    assert!(fs::symlink_metadata(link).is_err());
    assert_eq!(app.rows().len(), 1);
    let text = screen(&mut app, 110, 22);
    assert!(text.contains("› "), "{text}");
}

#[test]
fn tui_reloads_skill_text_on_refresh_and_selection_change() {
    let _lock = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    catalog_skill();
    add_skill(
        "beta",
        "---\nname: beta\ndescription: Second test entry.\n---\nSecond content",
    )
    .unwrap();
    let mut app = App::new(f.project.clone(), vec![TargetName::Codex]);
    press(&mut app, 'i');
    assert!(screen(&mut app, 100, 30).contains("Original content"));
    let path = f.catalog.join("skills/alpha/SKILL.md");
    let original = fs::read_to_string(&path).unwrap();
    write(&path, &original.replace("Original content", "New body"));
    assert!(screen(&mut app, 100, 30).contains("Original content"));
    ctrl(&mut app, 'l');
    assert!(screen(&mut app, 100, 30).contains("New body"));
    press(&mut app, 'j');
    assert!(screen(&mut app, 100, 30).contains("Second content"));
}

#[test]
fn successful_editor_paths_cannot_signal_failure_or_split_the_result() {
    let _lock = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    let mut app = App::new(f.project.clone(), vec![TargetName::Codex]);
    app.complete_editor(std::path::Path::new("Error; failed.md"), Ok(()));
    let text = result_text(&mut app);
    assert!(!text.contains("失敗した処理があります"), "{text}");
    assert!(text.contains("Error; failed.md"), "{text}");
}

#[test]
fn editor_failure_shows_warning_and_redacts_sensitive_details() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    let mut app = App::new(f.project.clone(), vec![TargetName::Codex]);
    app.complete_editor(
        std::path::Path::new("example.md"),
        Err(anyhow::anyhow!("token=fixture-hidden")),
    );
    let text = result_text(&mut app);
    assert!(text.contains("失敗した処理があります"));
    assert!(text.contains("[REDACTED]"));
    assert!(!text.contains("fixture-hidden"));
}

#[test]
fn help_and_cancel_restore_the_original_pane_and_selection() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fixture = Fixture::new();
    let _env = IsolatedEnvironment::new(&fixture);
    catalog_skill();
    add_skill(
        "beta",
        "---\nname: beta\ndescription: Another selected skill.\n---\nBeta body",
    )
    .unwrap();
    let mut app = App::new(fixture.project.clone(), vec![TargetName::Codex]);
    press(&mut app, 'j');
    press(&mut app, 'i');
    let before = screen(&mut app, 90, 20);
    assert!(before.contains("Beta body"));
    press(&mut app, '?');
    assert!(screen(&mut app, 90, 20).contains("操作方法"));
    enter(&mut app);
    assert_eq!(screen(&mut app, 90, 20), before);
    app.handle_key(make_key(KeyCode::Right));
    press(&mut app, ' ');
    let pending = screen(&mut app, 90, 20);
    press(&mut app, '?');
    press(&mut app, 'q');
    assert_eq!(screen(&mut app, 90, 20), pending);
    enter(&mut app);
    ctrl(&mut app, 'g');
    assert_eq!(screen(&mut app, 90, 20), pending);
    ctrl(&mut app, 'g');
    press(&mut app, 'y');
    assert!(!fixture.project.join(".codex/skills/beta").exists());
    press(&mut app, '2');
    press(&mut app, '1');
    assert_eq!(app.index(), 1);
    press(&mut app, 'i');
    assert!(screen(&mut app, 90, 20).contains("Beta body"));
}

#[test]
fn confirming_an_update_from_details_keeps_the_skill_body_visible() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    catalog_skill();
    let mut app = App::new(f.project.clone(), vec![TargetName::Codex]);
    press(&mut app, 'i');
    assert!(screen(&mut app, 90, 20).contains("Original content"));
    press(&mut app, 'u');
    press(&mut app, 'y');
    enter(&mut app);
    assert!(screen(&mut app, 90, 20).contains("Original content"));
}

#[test]
fn direct_tab_selection_highlights_the_first_configured_server() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    write(
        &f.project.join(".mcp.json"),
        r#"{"mcpServers":{"demo":{"command":"echo"}}}"#,
    );
    let mut app = App::new(f.project.clone(), vec![TargetName::Claude]);
    app.active_tab = ActiveTab::Mcp;
    let text = screen(&mut app, 90, 20);
    assert!(text.contains("demo"));
    assert!(text.contains("› "));
}

#[test]
fn changed_history_blocks_undo_before_any_destination_is_touched() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    let mut app = batch_fixture(&f, vec![TargetName::Codex]);
    mark_two(&mut app);
    enter(&mut app);
    press(&mut app, 'a');
    enter(&mut app);
    press(&mut app, 'y');
    enter(&mut app);
    press(&mut app, 'z');
    let path = agent_config_manager::paths::get_tui_history_path();
    let mut history = json_file(&path);
    let root = f.project.canonicalize().unwrap();
    history[root.to_str().unwrap()][0]["time"] = serde_json::json!("a newer operation");
    let changed = history.to_string();
    write(&path, &changed);
    press(&mut app, 'y');
    assert!(result_text(&mut app).contains("履歴が変更されました"));
    assert_eq!(fs::read_to_string(path).unwrap(), changed);
    for name in ["alpha", "beta"] {
        assert!(f
            .project
            .join(".codex/skills")
            .join(name)
            .join("SKILL.md")
            .is_file());
    }
}

#[test]
fn saving_a_set_refuses_a_name_taken_while_the_dialog_is_open() {
    let _guard = TUI_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let _env = IsolatedEnvironment::new(&f);
    let mut app = batch_fixture(&f, vec![TargetName::Codex]);
    mark_two(&mut app);
    press(&mut app, 's');
    press(&mut app, 'a');
    let path = agent_config_manager::paths::get_tui_state_path();
    let changed = r#"{"sets":{"a":["gamma"]},"other":true}"#;
    write(&path, changed);
    enter(&mut app);
    assert!(result_text(&mut app).contains("セットが変更されました"));
    assert_eq!(fs::read_to_string(path).unwrap(), changed);
}
