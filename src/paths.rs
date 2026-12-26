use crate::types::TargetName;
use std::path::{Path, PathBuf};

/// Get the home directory path
pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// Format absolute path with ~ for user home
pub fn format_home_path<P: AsRef<Path>>(path: P) -> String {
    let path_ref = path.as_ref();
    let home = home_dir();
    if path_ref == home {
        "~".to_string()
    } else if let Ok(stripped) = path_ref.strip_prefix(&home) {
        format!("~/{}", stripped.display())
    } else {
        path_ref.display().to_string()
    }
}

/// Get the catalog directory path (~/.acm by default, or ACM_CATALOG_DIR env)
pub fn get_catalog_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("ACM_CATALOG_DIR") {
        if !dir.is_empty() {
            return absolute_path(&dir);
        }
    }
    if let Ok(config) = read_acm_config() {
        if let Some(dir) = AcmConfig(&config).catalog_dir() {
            return absolute_path(dir);
        }
    }
    get_state_dir()
}

pub fn get_state_dir() -> PathBuf {
    home_dir().join(".acm")
}

/// Definitions of disabled MCP servers whose provider has no native disabled flag.
pub fn get_disabled_mcps_dir() -> PathBuf {
    get_state_dir().join("disabled-mcps")
}

/// Saved TUI views and skill sets
pub fn get_tui_state_path() -> PathBuf {
    get_state_dir().join("tui.json")
}

/// Undo history of skill changes made in the TUI
pub fn get_tui_history_path() -> PathBuf {
    get_state_dir().join("tui-history.json")
}

pub fn expand_home(value: &str) -> PathBuf {
    if value == "~" {
        home_dir()
    } else if let Some(rest) = value.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(value)
    }
}

pub fn absolute_path(value: &str) -> PathBuf {
    let path = expand_home(value);
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    }
}

// Validate a setting when it is used. An explicit target must still bypass
// malformed defaults, and discovery tolerates non-string entries in its roots.
// Borrow the original values. Deserializing a parsed TOML table again
// would turn datetime values into strings accepted as paths and commands.
pub(crate) struct AcmConfig<'a>(pub &'a toml::Table);

impl AcmConfig<'_> {
    fn catalog_dir(&self) -> Option<&str> {
        self.0
            .get("catalog_dir")?
            .as_str()
            .filter(|s| !s.is_empty())
    }

    pub(crate) fn discovery_roots(&self) -> Option<impl Iterator<Item = &str>> {
        Some(
            self.0
                .get("discovery_roots")?
                .as_array()?
                .iter()
                .filter_map(toml::Value::as_str),
        )
    }

    pub(crate) fn profiles(&self) -> Option<&toml::Value> {
        self.0.get("profiles")
    }

    pub(crate) fn default_targets(&self) -> anyhow::Result<Vec<String>> {
        use anyhow::Context;
        let Some(value) = self.0.get("default_targets") else {
            return Ok(Vec::new());
        };
        value
            .as_array()
            .context("default_targets must be an array")?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .context("default_targets must contain strings")
            })
            .collect()
    }

    pub(crate) fn provider_command(&self, target: TargetName) -> anyhow::Result<Option<PathBuf>> {
        use anyhow::Context;

        if let Some(commands) = self.0.get("provider_commands") {
            let commands = commands
                .as_table()
                .context("provider_commands must be a table")?;
            if let Some(path) = commands.get(target.provider().as_str()) {
                let path = path
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .context("provider_commands values must be nonempty executable paths")?;
                return Ok(Some(expand_home(path)));
            }
        }
        Ok(None)
    }
}

pub fn read_acm_config() -> anyhow::Result<toml::Table> {
    let path = get_state_dir().join("config.toml");
    match std::fs::read_to_string(&path) {
        Ok(raw) => Ok(toml::from_str(&raw)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(e.into()),
    }
}

pub fn discover_project(start: &Path) -> anyhow::Result<PathBuf> {
    let start = start.canonicalize()?;
    if is_home_scope(&start) || home_dir().parent() == Some(start.as_path()) {
        anyhow::bail!("Use --home to manage home configuration, or enter a project directory");
    }
    for candidate in start.ancestors() {
        if is_home_scope(candidate) {
            break;
        }
        if candidate.join(".git").exists()
            || TargetName::all()
                .iter()
                .any(|target| candidate.join(target.spec().project_mcp_config).is_file())
        {
            return Ok(candidate.to_path_buf());
        }
    }
    // Standalone directories have always been valid explicit project scopes.
    Ok(start)
}

pub fn warn_unsupported_scope(root: &Path, targets: &[TargetName], kind: &str) {
    if is_home_scope(root) {
        return;
    }
    for &target in targets {
        let supported = if kind.contains("MCP") {
            target.spec().supports_project_mcp
        } else {
            target.spec().supports_project_skills
        };
        if !supported {
            eprintln!(
                "Warning: the {} CLI does not read project-scope {kind}; use --home. Project files may be used by other clients.",
                target.display_name()
            );
        }
    }
}

/// Get the catalog.toml path
pub fn get_catalog_path() -> PathBuf {
    get_catalog_dir().join("catalog.toml")
}

/// Get the catalog skills directory path (~/.acm/skills)
pub fn get_catalog_skills_dir() -> PathBuf {
    get_catalog_dir().join("skills")
}

/// Get a specific skill directory in catalog (~/.acm/skills/<id>)
pub fn get_catalog_skill_dir(id: &str) -> PathBuf {
    get_catalog_skills_dir().join(id)
}

/// Get skills-metadata.toml path
pub fn get_skills_metadata_path() -> PathBuf {
    get_catalog_dir().join("skills-metadata.toml")
}

/// Get mcps-metadata.toml path
pub fn get_mcps_metadata_path() -> PathBuf {
    get_catalog_dir().join("mcps-metadata.toml")
}

/// Get the catalog plugins directory path (~/.acm/plugins)
pub fn get_catalog_plugins_dir() -> PathBuf {
    get_catalog_dir().join("plugins")
}

/// Get a specific plugin directory in catalog (~/.acm/plugins/<id>)
pub fn get_catalog_plugin_dir(id: &str) -> PathBuf {
    get_catalog_plugins_dir().join(id)
}

pub(crate) fn provider_home_env(target: TargetName) -> Option<&'static str> {
    target.spec().relocatable_home.map(|home| home.env)
}

/// Read the inherited native home before provider commands change directory.
pub(crate) fn provider_home_from_env(target: TargetName) -> Option<PathBuf> {
    let variable = provider_home_env(target)?;
    let value = std::env::var_os(variable).filter(|value| !value.is_empty())?;
    let path = PathBuf::from(value);
    Some(if path.is_absolute() {
        path
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    })
}

/// The native home override accepted for a built-in target by the registry.
pub fn provider_home_override(target: TargetName) -> Option<PathBuf> {
    crate::targets::global_registry()
        .ok()?
        .builtin_home_override(target)
        .map(Path::to_path_buf)
}

/// Resolve a provider-owned path under its home directory, respecting native overrides.
pub fn provider_home_path(target: TargetName, relative: &str) -> PathBuf {
    if let (Some(home), Some(dir)) = (
        target.spec().relocatable_home,
        provider_home_override(target),
    ) {
        if relative == target.spec().home_mcp_config {
            return home.mcp_config_in(&dir);
        }
        if let Ok(suffix) = Path::new(relative).strip_prefix(home.default_dir) {
            return dir.join(suffix);
        }
    }
    home_dir().join(relative)
}

/// Get the agent plugins directory for a provider, if it has a single directory
pub fn get_agent_plugins_dir<P: AsRef<Path>>(
    project_root: P,
    target: TargetName,
) -> Option<PathBuf> {
    let root = project_root.as_ref();
    let spec = target.spec();
    if is_home_scope(root) {
        if let TargetName::Profile(instance) = target {
            return instance.plugins_dir.clone();
        }
        spec.home_plugins_dir
            .map(|rel| provider_home_path(target, rel))
    } else {
        spec.project_plugins_dir.map(|rel| root.join(rel))
    }
}

/// Whether the given path is the user's home directory
pub fn is_home_scope<P: AsRef<Path>>(path: P) -> bool {
    let p = path.as_ref();
    if let Ok(canon) = p.canonicalize() {
        if let Ok(home_canon) = home_dir().canonicalize() {
            return canon == home_canon;
        }
    }
    p == home_dir()
}

/// Get the skill directory for a specific target in a project or globally
pub fn get_agent_skills_dir<P: AsRef<Path>>(project_root: P, target: TargetName) -> PathBuf {
    let root = project_root.as_ref();
    let spec = target.spec();
    if is_home_scope(root) {
        if let TargetName::Profile(instance) = target {
            return instance.skills_dir.clone();
        }
        provider_home_path(target, spec.home_skills_dir)
    } else {
        root.join(spec.project_skills_dir)
    }
}

/// Get the skill directory for a specific skill name and target
pub fn get_skill_path<P: AsRef<Path>>(
    project_root: P,
    target: TargetName,
    skill_name: &str,
) -> PathBuf {
    get_agent_skills_dir(project_root, target).join(skill_name)
}

/// Get the MCP config file path for a target in a project or globally
pub fn get_agent_mcp_config_path<P: AsRef<Path>>(project_root: P, target: TargetName) -> PathBuf {
    let root = project_root.as_ref();
    let spec = target.spec();
    if is_home_scope(root) {
        if let TargetName::Profile(instance) = target {
            return instance.mcp_config.clone();
        }
        provider_home_path(target, spec.home_mcp_config)
    } else {
        root.join(spec.project_mcp_config)
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    #[test]
    fn unrelated_settings_do_not_disable_valid_provider_commands() {
        let config: toml::Table = toml::from_str(
            r#"
            default_targets = "invalid"
            [provider_commands]
            claude = "test-claude"
            codex = false
            [future]
            introduced = 2026-01-01
        "#,
        )
        .unwrap();
        let settings = AcmConfig(&config);
        assert_eq!(
            settings.provider_command(TargetName::Claude).unwrap(),
            Some(PathBuf::from("test-claude"))
        );
        assert!(settings.provider_command(TargetName::Codex).is_err());
        assert!(settings
            .provider_command(TargetName::Grok)
            .unwrap()
            .is_none());
        assert!(crate::targets::configured_default_targets(&config).is_err());
    }

    #[test]
    fn config_dates_do_not_turn_into_paths_or_commands() {
        let config: toml::Table = toml::from_str(
            r#"
            default_targets = [2026-01-01]
            catalog_dir = 2026-01-01
            discovery_roots = [2026-01-01]
            [provider_commands]
            claude = 2026-01-01
        "#,
        )
        .unwrap();
        let settings = AcmConfig(&config);
        assert!(settings.catalog_dir().is_none());
        assert!(settings.discovery_roots().unwrap().next().is_none());
        assert!(settings.provider_command(TargetName::Claude).is_err());
        assert!(crate::targets::configured_default_targets(&config).is_err());
    }
}
