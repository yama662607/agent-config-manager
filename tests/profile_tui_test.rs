use agent_config_manager::catalog::store::add_skill;
use agent_config_manager::tui::{app::App, ui};
use agent_config_manager::types::TargetName;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{backend::TestBackend, Terminal};
use std::fs;
pub mod common;
use common::Fixture;

#[test]
fn profile_checkboxes_operate_on_the_selected_home() {
    let fixture = Fixture::new();
    let _environment = fixture.isolate();
    let home = fixture.home.clone();
    fs::create_dir_all(home.join(".acm")).unwrap();
    fs::write(
        home.join(".acm/config.toml"),
        r#"
[[profiles]]
id = "claude-personal"
provider = "claude"
display_name = "Claude Personal"
short_code = "cp"
tui_key = "P"
home_dir = "~/.claude-personal"
"#,
    )
    .unwrap();
    add_skill(
        "fixture",
        "---\nname: fixture\ndescription: Fixture for profile testing.\n---\n# Fixture\n",
    )
    .unwrap();
    let profile: TargetName = "claude-personal".parse().unwrap();
    let mut app = App::new(home.clone(), vec![TargetName::Claude, profile]);
    let mut terminal = Terminal::new(TestBackend::new(160, 30)).unwrap();
    terminal.draw(|frame| ui::render(frame, &mut app)).unwrap();
    let buffer = terminal.backend().buffer();
    let rendered: String = buffer.content().iter().map(|c| c.symbol()).collect();
    assert!(rendered.contains("Claude Personal"));
    for code in [
        KeyCode::Char('P'),
        KeyCode::Right,
        KeyCode::Down,
        KeyCode::Char(' '),
        KeyCode::Enter,
    ] {
        app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
    }
    assert!(!home.join(".claude-personal/skills/fixture").exists());
    app.handle_key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE));
    assert!(
        home.join(".claude-personal/skills/fixture/SKILL.md")
            .is_file(),
        "{:?}",
        app.outcome
    );
    assert!(!home.join(".claude/skills/fixture").exists());
}
