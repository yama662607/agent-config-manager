//! Provider command syntax and the corresponding list schema.
//! Identity still needs provider-specific scope and source checks.
use super::MARKETPLACE;
use crate::paths::is_home_scope;
use crate::types::TargetName;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Copy)]
enum Source {
    Marketplace,
    Directory,
}

pub(crate) struct Protocol {
    list_key: Option<&'static str>,
    pub identity_key: &'static str,
    install: &'static str,
    remove: &'static str,
    source: Source,
    scoped: bool,
    desktop: bool,
    trust: bool,
    confirm: bool,
}

impl Protocol {
    pub fn for_target(target: TargetName) -> Self {
        let base = Self {
            list_key: None,
            identity_key: "name",
            install: "install",
            remove: "uninstall",
            source: Source::Directory,
            scoped: false,
            desktop: false,
            trust: false,
            confirm: false,
        };
        match target.provider() {
            TargetName::Claude => Self {
                identity_key: "id",
                source: Source::Marketplace,
                scoped: true,
                ..base
            },
            TargetName::Codex => Self {
                list_key: Some("installed"),
                identity_key: "pluginId",
                install: "add",
                remove: "remove",
                source: Source::Marketplace,
                ..base
            },
            TargetName::Grok => Self {
                trust: true,
                confirm: true,
                ..base
            },
            TargetName::Antigravity => Self {
                list_key: Some("imports"),
                ..base
            },
            TargetName::DeepSeek => Self {
                install: "add",
                remove: "remove",
                desktop: true,
                ..base
            },
            TargetName::Profile(_) => unreachable!(),
        }
    }

    pub fn entries<'a>(&self, value: &'a Value) -> Option<&'a Vec<Value>> {
        match self.list_key {
            Some(key) => value.get(key)?,
            None => value,
        }
        .as_array()
    }

    fn command(&self, root: &Path, verb: &str, argument: String) -> Vec<String> {
        let mut args = vec!["plugin".into()];
        if self.desktop {
            args.extend(["--profile".into(), "desktop".into()]);
        }
        args.push(verb.into());
        args.push(argument);
        if self.scoped {
            args.extend([
                "--scope".into(),
                if is_home_scope(root) {
                    "user"
                } else {
                    "project"
                }
                .into(),
            ]);
        }
        args
    }

    pub fn install(&self, root: &Path, marketplace: &Path, id: &str) -> Vec<String> {
        let source = match self.source {
            Source::Marketplace => format!("{id}@{MARKETPLACE}"),
            Source::Directory => marketplace.join("plugins").join(id).display().to_string(),
        };
        let mut args = self.command(root, self.install, source);
        if self.trust {
            args.push("--trust".into());
        }
        args
    }

    pub fn remove(&self, root: &Path, id: &str) -> Vec<String> {
        let selector = match self.source {
            Source::Marketplace => format!("{id}@{MARKETPLACE}"),
            Source::Directory => id.into(),
        };
        let mut args = self.command(root, self.remove, selector);
        if self.confirm {
            args.push("--confirm".into());
        }
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_mutations_keep_scope_selectors_and_confirmation() {
        let root = Path::new("project");
        let market = Path::new("market");
        let claude = Protocol::for_target(TargetName::Claude);
        assert_eq!(
            claude.install(root, market, "demo"),
            [
                "plugin",
                "install",
                "demo@acm-catalog",
                "--scope",
                "project"
            ]
        );
        assert_eq!(
            claude.remove(root, "demo"),
            [
                "plugin",
                "uninstall",
                "demo@acm-catalog",
                "--scope",
                "project"
            ]
        );
        let home = crate::paths::home_dir();
        assert_eq!(
            claude.install(&home, market, "demo"),
            ["plugin", "install", "demo@acm-catalog", "--scope", "user"]
        );
        assert_eq!(
            claude.remove(&home, "demo"),
            ["plugin", "uninstall", "demo@acm-catalog", "--scope", "user"]
        );

        let path = market.join("plugins").join("demo");
        let path = path.to_str().unwrap();
        use TargetName::*;
        for (target, install, remove) in [
            (
                Codex,
                vec!["plugin", "add", "demo@acm-catalog"],
                vec!["plugin", "remove", "demo@acm-catalog"],
            ),
            (
                Grok,
                vec!["plugin", "install", path, "--trust"],
                vec!["plugin", "uninstall", "demo", "--confirm"],
            ),
            (
                Antigravity,
                vec!["plugin", "install", path],
                vec!["plugin", "uninstall", "demo"],
            ),
            (
                DeepSeek,
                vec!["plugin", "--profile", "desktop", "add", path],
                vec!["plugin", "--profile", "desktop", "remove", "demo"],
            ),
        ] {
            let protocol = Protocol::for_target(target);
            assert_eq!(protocol.install(&home, market, "demo"), install, "{target}");
            assert_eq!(protocol.remove(&home, "demo"), remove, "{target}");
        }
    }
}
