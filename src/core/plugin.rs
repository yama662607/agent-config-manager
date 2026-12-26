//! Plugin manifests, digests and workspace status.
mod catalog;
mod native;
pub(crate) mod observation;
mod protocol;
mod update;

pub use super::provider_command::bounded_provider_command as provider_command;
use crate::adapters::recipe_from_native;
use crate::core::payload::payload_files;
use crate::error::ErrorCode;
use crate::paths::{format_home_path, get_catalog_plugin_dir, get_catalog_plugins_dir};
use crate::storage::{read_value, validate_id};
use crate::types::{
    McpRecipe, PluginPlacementState, PluginStatus, PluginWorkspaceStatus, TargetName,
};
use anyhow::{bail, Context};
pub use catalog::{
    assemble_plugin, build_marketplace, catalog_plugin_ids, plugin_add_to_catalog, plugin_import,
    plugin_remove_from_catalog, plugin_repair, plugin_unlink_from_catalog,
};
pub(crate) use native::plugin_remove_with_options;
pub use native::{plugin_install, plugin_remove, register_marketplace};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
pub use update::{plugin_update, plugin_update_options, resolve_plugin_source};
pub const MANIFESTS: &[&str] = &[
    ".claude-plugin/plugin.json",
    ".codex-plugin/plugin.json",
    ".grok-plugin/plugin.json",
    "plugin.json",
];
pub const MARKETPLACE: &str = "acm-catalog";

#[derive(Debug, Clone)]
pub struct ParsedPluginInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub skills: Vec<String>,
    pub mcp_servers: HashMap<String, McpRecipe>,
    pub manifest: Value,
}

pub fn validate_plugin_id(id: &str) -> anyhow::Result<()> {
    validate_id(id)?;
    if id.len() > 100 || id.starts_with('-') || id.contains("..") {
        bail!("Invalid plugin name: {id}");
    }
    Ok(())
}

mod metadata;
pub(crate) use metadata::{installation_key, update_metadata, NativeInstallation};
pub(crate) use metadata::{load_plugin_metadata, PluginMetadata};
pub use metadata::{metadata_path, plugin_metadata};

pub fn parse_plugin_dir<P: AsRef<Path>>(dir: P) -> anyhow::Result<ParsedPluginInfo> {
    let dir = dir.as_ref();
    if !dir.is_dir() {
        bail!(ErrorCode::NotFound.says(format!("Plugin directory not found: {}", dir.display())));
    }
    let manifest = if let Some(file) = MANIFESTS
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
    {
        read_value(&file)?
    } else if dir.join("skills").is_dir() {
        json!({"name": dir.file_name().context("Plugin directory name missing")?.to_string_lossy()})
    } else {
        bail!(
            "No plugin manifest or skills directory in {}",
            dir.display()
        );
    };
    let name = manifest
        .get("name")
        .and_then(Value::as_str)
        .context("Plugin manifest has no name")?
        .to_owned();
    validate_plugin_id(&name)?;
    let mut skills = Vec::new();
    if dir.join("skills").is_dir() {
        for entry in fs::read_dir(dir.join("skills"))? {
            let entry = entry?;
            if entry.path().join("SKILL.md").is_file() {
                skills.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    skills.sort();
    let mut mcp_servers = HashMap::new();
    let mcp_file = [".mcp.json", "mcp_config.json"]
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file());
    if let Some(file) = mcp_file {
        let config = read_value(&file)?;
        let servers = config
            .get("mcpServers")
            .unwrap_or(&config)
            .as_object()
            .context("Invalid plugin MCP config")?;
        for (name, server) in servers {
            mcp_servers.insert(name.clone(), recipe_from_native(server)?);
        }
    } else if let Some(servers) = manifest.get("mcpServers").and_then(Value::as_object) {
        for (name, server) in servers {
            mcp_servers.insert(name.clone(), recipe_from_native(server)?);
        }
    }
    Ok(ParsedPluginInfo {
        name,
        version: manifest
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("0.0.0")
            .into(),
        description: manifest
            .get("description")
            .or_else(|| {
                manifest
                    .get("interface")
                    .and_then(|v| v.get("shortDescription"))
            })
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into(),
        skills,
        mcp_servers,
        manifest,
    })
}

pub fn digest_plugin(dir: &Path) -> anyhow::Result<String> {
    let mut hash = Sha256::new();
    for file in payload_files(dir)? {
        hash.update(file.strip_prefix(dir)?.to_string_lossy().as_bytes());
        hash.update(b"\0");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            hash.update((fs::metadata(&file)?.permissions().mode() & 0o777).to_le_bytes());
        }
        let bytes = fs::read(&file)?;
        if file.extension().is_some_and(|e| e == "json") {
            if let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(object) = value.as_object_mut() {
                    for field in [
                        "installedAt",
                        "updatedAt",
                        "lastUpdated",
                        "installedFor",
                        "sourceAgent",
                    ] {
                        object.remove(field);
                    }
                }
                hash.update(serde_json::to_vec(&value)?);
            } else {
                hash.update(&bytes);
            }
        } else {
            hash.update(&bytes);
        }
        hash.update(b"\0");
    }
    Ok(format!("{:x}", hash.finalize()))
}

pub(crate) fn native_operation_lock(id: &str) -> anyhow::Result<crate::storage::FileLock> {
    validate_plugin_id(id)?;
    crate::storage::FileLock::acquire(&crate::storage::resource_lock_path(
        &get_catalog_plugins_dir().join(format!("{id}.native-operation")),
    ))
}

pub fn get_plugin_status(
    root: &Path,
    id: &str,
    targets: &[TargetName],
) -> anyhow::Result<PluginStatus> {
    Ok(Definition::read(id, load_plugin_metadata(id)?)?.status(root, targets))
}

struct Definition {
    id: String,
    metadata: PluginMetadata,
    info: Option<ParsedPluginInfo>,
}

impl Definition {
    fn read(id: &str, metadata: PluginMetadata) -> anyhow::Result<Self> {
        validate_plugin_id(id)?;
        let dir = get_catalog_plugin_dir(id);
        let info = dir.is_dir().then(|| parse_plugin_dir(dir)).transpose()?;
        Ok(Self {
            id: id.to_owned(),
            metadata,
            info,
        })
    }

    fn status(&self, root: &Path, targets: &[TargetName]) -> PluginStatus {
        let Self { id, metadata, info } = self;
        let dir = get_catalog_plugin_dir(id);
        let mut placement = HashMap::new();
        let mut installed = Vec::new();
        let mut enabled = false;
        for &target in targets {
            let key = installation_key(root, target);
            let state = if info.is_none() {
                PluginPlacementState::Broken
            } else if metadata.recorded(root, target, &key) {
                installed.push(target);
                let installation = metadata.installation(&key);
                if installation.and_then(|i| i.enabled) == Some(false) {
                    PluginPlacementState::Disabled
                } else {
                    enabled |= installation
                        .is_none_or(|i| i.recorded_enabled() && i.activation_pending != Some(true));
                    PluginPlacementState::NativeLinked
                }
            } else {
                PluginPlacementState::Missing
            };
            placement.insert(target, state);
        }
        let mut skills = info.as_ref().map(|i| i.skills.clone()).unwrap_or_default();
        if let Some(legacy) = metadata.source.skills.as_ref().and_then(Value::as_array) {
            for id in legacy.iter().filter_map(Value::as_str) {
                if !skills.iter().any(|s| s == id) {
                    skills.push(id.to_owned());
                }
            }
        }
        PluginStatus {
            id: id.clone(),
            name: info
                .as_ref()
                .map(|i| i.name.clone())
                .unwrap_or_else(|| id.clone()),
            description: info
                .as_ref()
                .map(|i| i.description.clone())
                .unwrap_or_default(),
            version: info.as_ref().map(|i| i.version.clone()).unwrap_or_default(),
            enabled,
            targets: installed,
            placement,
            skills,
            mcp_servers: info
                .as_ref()
                .map(|i| i.mcp_servers.keys().cloned().collect())
                .unwrap_or_default(),
            source_path: metadata
                .source
                .source_path
                .as_ref()
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format_home_path(&dir)),
        }
    }
}

/// Parsed once per refresh. The same definitions may be installed for different
/// targets in the project and at home.
pub(super) struct Inventory(Vec<Definition>);

impl Inventory {
    pub fn read() -> anyhow::Result<Self> {
        let metadata = read_value(&metadata_path())?;
        let mut definitions = Vec::new();
        for id in catalog::plugin_ids(&metadata)? {
            let entry = metadata
                .get("plugins")
                .and_then(|v| v.get(&id))
                .map(PluginMetadata::parse)
                .transpose()?
                .unwrap_or_default();
            definitions.push(Definition::read(&id, entry)?);
        }
        Ok(Self(definitions))
    }

    pub fn status(&self, root: &Path, targets: &[TargetName]) -> PluginWorkspaceStatus {
        let plugins: Vec<_> = self
            .0
            .iter()
            .map(|entry| entry.status(root, targets))
            .collect();
        PluginWorkspaceStatus {
            project_root: root.display().to_string(),
            total_count: plugins.len(),
            enabled_count: plugins.iter().filter(|p| p.enabled).count(),
            plugins,
        }
    }

    pub fn servers<'a>(
        &'a self,
        workspace: &'a PluginWorkspaceStatus,
    ) -> impl Iterator<Item = (&'a PluginStatus, &'a HashMap<String, McpRecipe>)> {
        self.0
            .iter()
            .zip(&workspace.plugins)
            .filter_map(|(entry, status)| {
                entry.info.as_ref().map(|info| (status, &info.mcp_servers))
            })
    }
}

pub fn get_plugin_workspace_status(
    root: &Path,
    targets: &[TargetName],
) -> anyhow::Result<PluginWorkspaceStatus> {
    Ok(Inventory::read()?.status(root, targets))
}
