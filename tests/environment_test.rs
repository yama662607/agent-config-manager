// This binary has one test so the observations outside the guard cannot race
// another test installing its own environment.
pub mod common;
use common::Fixture;

#[test]
fn fixture_restores_environment_after_unwinding() {
    let keys = [
        "HOME",
        "USERPROFILE",
        "ACM_CATALOG_DIR",
        "PATH",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "ACM_CLAUDE_BIN",
        "ACM_CODEX_BIN",
        "ACM_GROK_BIN",
        "ACM_ANTIGRAVITY_BIN",
        "ACM_DEEPSEEK_BIN",
    ];
    let before = keys.map(std::env::var_os);
    let fixture = Fixture::new();
    let result = std::panic::catch_unwind(|| {
        let _environment = fixture.isolate();
        #[cfg(unix)]
        {
            _environment.providers();
            assert!(std::env::var_os("PATH") != before[3]);
        }
        assert_eq!(
            std::env::var_os("HOME").as_deref(),
            Some(fixture.home.as_os_str())
        );
        assert_eq!(
            std::env::var_os("USERPROFILE").as_deref(),
            Some(fixture.home.as_os_str())
        );
        assert_eq!(
            std::env::var_os("ACM_CATALOG_DIR").as_deref(),
            Some(fixture.catalog.as_os_str())
        );
        for key in &keys[4..] {
            assert!(std::env::var_os(key).is_none(), "inherited {key}");
        }
        panic!("fixture unwind probe");
    });
    let error = result.unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"fixture unwind probe"));
    assert!(keys.map(std::env::var_os) == before);
    // A previous panic must not prevent the next test from acquiring the lock.
    drop(fixture.isolate());
    assert!(keys.map(std::env::var_os) == before);
}
