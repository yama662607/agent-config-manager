//! For integration tests that exercise Rust APIs in process. The target registry
//! is cached for the process lifetime, so distinct profiles need separate binaries.
use super::{Fixture, PROVIDER_OVERRIDES};
use std::ffi::OsString;
use std::sync::{Mutex, MutexGuard};

static ENVIRONMENT: Mutex<()> = Mutex::new(());

pub struct IsolatedEnvironment<'a> {
    _lock: MutexGuard<'static, ()>,
    original: Vec<(&'static str, Option<OsString>)>,
    fixture: &'a Fixture,
}

impl Fixture {
    pub fn isolate(&self) -> IsolatedEnvironment<'_> {
        let lock = ENVIRONMENT.lock().unwrap_or_else(|err| err.into_inner());
        let keys = ["HOME", "USERPROFILE", "ACM_CATALOG_DIR", "PATH"];
        let guard = IsolatedEnvironment {
            _lock: lock,
            original: keys
                .into_iter()
                .chain(PROVIDER_OVERRIDES)
                .map(|key| (key, std::env::var_os(key)))
                .collect(),
            fixture: self,
        };
        std::env::set_var("HOME", &guard.fixture.home);
        std::env::set_var("USERPROFILE", &guard.fixture.home);
        std::env::set_var("ACM_CATALOG_DIR", &guard.fixture.catalog);
        for key in PROVIDER_OVERRIDES {
            std::env::remove_var(key);
        }
        guard
    }
}

impl IsolatedEnvironment<'_> {
    #[cfg(unix)]
    pub fn providers(&self) {
        let mut paths = vec![self.fixture.providers()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    }
}

impl Drop for IsolatedEnvironment<'_> {
    fn drop(&mut self) {
        for (key, value) in &self.original {
            match value {
                Some(value) => std::env::set_var(key, value),
                None => std::env::remove_var(key),
            }
        }
    }
}
