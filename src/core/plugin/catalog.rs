//! Catalog registration, assembly, marketplace files and repair.
use super::{
    digest_plugin, load_plugin_metadata, metadata_path, native_operation_lock, parse_plugin_dir,
    validate_plugin_id, ParsedPluginInfo, PluginMetadata, MANIFESTS, MARKETPLACE,
};
use crate::catalog::metadata::update_skill_metadata;
use crate::core::payload::payload_files;
use crate::core::placement::{copy_dir_recursive, create_dir_link, replace_directory};
use crate::error::ErrorCode;
use crate::paths::{
    expand_home, format_home_path, get_catalog_dir, get_catalog_plugin_dir,
    get_catalog_plugins_dir, get_catalog_skill_dir,
};
use crate::storage::{atomic_write, object_at, read_value, update_value, validate_id, write_value};
use anyhow::{bail, Context};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub(super) fn register_source(
    id: &str,
    source: &Path,
    info: &ParsedPluginInfo,
) -> anyhow::Result<()> {
    let digest = digest_plugin(source)?;
    super::metadata::update_source(id, |entry| {
        entry.name = Some(json!(id));
        entry.version = Some(json!(info.version));
        entry.description = Some(json!(info.description));
        entry.source_name = Some(json!(info.name));
        let (app, version) = crate::core::discovery::source_origin(source);
        if let Some(app) = app {
            entry.source_app = Some(json!(app));
        }
        if let Some(version) = version {
            entry.source_app_version = Some(json!(version));
        }
        entry.source_path = Some(json!(format_home_path(source)));
        entry.source_digest = Some(json!(digest));
        entry.skills = Some(json!(info.skills));
        entry.mcps = Some(json!(info.mcp_servers.keys().collect::<Vec<_>>()));
        if entry.installed_at.is_none() {
            entry.installed_at = Some(json!(chrono::Utc::now().to_rfc3339()));
        }
        entry.updated_at = Some(json!(chrono::Utc::now().to_rfc3339()));
        Ok(())
    })
}

struct CatalogSource {
    source: PathBuf,
    info: ParsedPluginInfo,
    id: String,
    destination: PathBuf,
}

impl CatalogSource {
    fn resolve(source: &Path, id: Option<&str>) -> anyhow::Result<Self> {
        let source = source.canonicalize()?;
        let info = parse_plugin_dir(&source)?;
        let id = id.unwrap_or(&info.name).to_owned();
        validate_plugin_id(&id)?;
        let destination = get_catalog_plugin_dir(&id);
        Ok(Self {
            source,
            info,
            id,
            destination,
        })
    }

    fn is_registered(&self) -> bool {
        self.destination.canonicalize().ok().as_ref() == Some(&self.source)
    }
}

pub fn plugin_add_to_catalog<P: AsRef<Path>>(
    source: P,
    id: Option<&str>,
) -> anyhow::Result<String> {
    let entry = CatalogSource::resolve(source.as_ref(), id)?;
    if entry.is_registered() {
        return Ok(entry.id);
    }
    let CatalogSource {
        source,
        info,
        id,
        destination,
    } = entry;
    if source.starts_with(&destination) {
        bail!("Cannot link a plugin into itself");
    }
    if fs::symlink_metadata(&destination).is_ok_and(|m| !m.file_type().is_symlink()) {
        bail!("Catalog plugin {id} is a real directory; use import --force to replace it");
    }
    replace_directory(&destination, |stage| create_dir_link(&source, stage))?;
    register_source(&id, &source, &info)?;
    Ok(id)
}

pub fn plugin_import(source: &Path, id: Option<&str>, force: bool) -> anyhow::Result<String> {
    let entry = CatalogSource::resolve(source, id)?;
    if entry.is_registered() {
        return Ok(entry.id);
    }
    let CatalogSource {
        source,
        info,
        id,
        destination,
    } = entry;
    if source.starts_with(&destination) {
        bail!("Cannot import a plugin into itself");
    }
    if fs::symlink_metadata(&destination).is_ok() && !force {
        bail!("Plugin {id} already exists; use --force to replace it");
    }
    // Validate every skill to be indexed before replacing the plugin or creating any links.
    let mut needs_index = false;
    for skill in &info.skills {
        validate_id(skill)?;
        needs_index |= fs::symlink_metadata(get_catalog_skill_dir(skill)).is_err();
    }
    if needs_index {
        crate::catalog::metadata::load_skills_metadata()?;
    }
    replace_directory(&destination, |stage| copy_dir_recursive(&source, stage))?;
    register_source(&id, &source, &info)?;
    // Preserve the catalog's standalone skill index without duplicating payloads.
    for skill in &info.skills {
        let entry = get_catalog_skill_dir(skill);
        if fs::symlink_metadata(&entry).is_err() {
            replace_directory(&entry, |stage| {
                create_dir_link(&destination.join("skills").join(skill), stage)
            })?;
            update_skill_metadata(skill, |meta| {
                meta.plugin = Some(id.clone());
                meta.source_type = Some("plugin".into());
                Ok(())
            })?;
        }
    }
    Ok(id)
}

pub fn catalog_plugin_ids() -> anyhow::Result<Vec<String>> {
    plugin_ids(&read_value(&metadata_path())?)
}

pub(super) fn plugin_ids(metadata: &Value) -> anyhow::Result<Vec<String>> {
    let mut ids = BTreeSet::new();
    if let Some(plugins) = metadata.get("plugins").and_then(Value::as_object) {
        ids.extend(plugins.keys().cloned());
    }
    let dir = get_catalog_plugins_dir();
    if dir.is_dir() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && (entry.path().is_dir() || entry.file_type()?.is_symlink())
            {
                ids.insert(name);
            }
        }
    }
    Ok(ids.into_iter().collect())
}

pub fn assemble_plugin(id: &str, destination: &Path) -> anyhow::Result<Value> {
    validate_plugin_id(id)?;
    let source = get_catalog_plugin_dir(id);
    let metadata = load_plugin_metadata(id)?;
    let info = parse_plugin_dir(&source)?;
    let mut manifest = info.manifest;
    manifest["name"] = json!(id);
    for field in ["installedAt", "installedFor", "sourceAgent"] {
        manifest.as_object_mut().unwrap().remove(field);
    }
    let mut carried = Vec::new();
    for field in ["apps", "interface", "hooks", "agents", "commands"] {
        if manifest.get(field).is_some() {
            carried.push(field);
        }
    }
    replace_directory(destination, |stage| {
        copy_dir_recursive(&source, stage)?;
        if let Some(skills) = metadata.source.skills.as_ref().and_then(Value::as_array) {
            for skill in skills {
                let id = skill
                    .as_str()
                    .context("Invalid skill name in plugin metadata")?;
                validate_id(id)?;
                let dest = stage.join("skills").join(id);
                if !dest.join("SKILL.md").is_file() {
                    let skill = get_catalog_skill_dir(id);
                    if !skill.join("SKILL.md").is_file() {
                        bail!("Plugin {id} is missing a skill payload; run plugin repair");
                    }
                    copy_dir_recursive(&skill, &dest)?;
                }
            }
        }
        for file in MANIFESTS {
            write_value(&stage.join(file), &manifest)?;
        }
        let mcp = if stage.join(".mcp.json").exists() {
            Some(read_value(&stage.join(".mcp.json"))?)
        } else if stage.join("mcp_config.json").exists() {
            Some(read_value(&stage.join("mcp_config.json"))?)
        } else {
            manifest
                .get("mcpServers")
                .filter(|v| v.is_object())
                .map(|v| json!({"mcpServers": v}))
        };
        if let Some(mcp) = mcp {
            write_value(&stage.join(".mcp.json"), &mcp)?;
            write_value(&stage.join("mcp_config.json"), &mcp)?;
        }
        Ok(())
    })?;
    Ok(json!({"name": id, "path": destination, "carriedFields": carried}))
}

pub fn build_marketplace(ids: &[String]) -> anyhow::Result<PathBuf> {
    let destination = get_catalog_dir().join("marketplace");
    let _lock = crate::storage::FileLock::acquire(&get_catalog_dir().join("marketplace.lock"))?;
    let mut requested: BTreeSet<String> = ids.iter().cloned().collect();
    let plugins_dir = destination.join("plugins");
    if plugins_dir.is_dir() {
        for entry in fs::read_dir(&plugins_dir)? {
            let entry = entry?;
            let id = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() && get_catalog_plugin_dir(&id).is_dir() {
                requested.insert(id);
            }
        }
    }
    let mut listed = Vec::new();
    for id in requested {
        assemble_plugin(&id, &plugins_dir.join(&id))?;
        let info = parse_plugin_dir(plugins_dir.join(&id))?;
        listed.push(json!({"name": id, "version": info.version, "description": info.description, "source": format!("./plugins/{id}")}));
    }
    let claude = json!({"name": MARKETPLACE, "owner": {"name": "acm"}, "plugins": listed});
    write_value(
        &destination.join(".claude-plugin/marketplace.json"),
        &claude,
    )?;
    write_value(&destination.join(".grok-plugin/marketplace.json"), &claude)?;
    let codex_plugins: Vec<_> = listed.into_iter().map(|mut entry| {
        entry["source"] = json!({"source": "local", "path": format!("./plugins/{}", entry["name"].as_str().unwrap())});
        entry["policy"] = json!({"installation": "AVAILABLE"}); entry
    }).collect();
    write_value(
        &destination.join(".agents/plugins/marketplace.json"),
        &json!({"name": MARKETPLACE, "interface": {"displayName": "acm catalog"}, "plugins": codex_plugins}),
    )?;
    Ok(destination)
}

fn ensure_not_installed(id: &str, metadata: &PluginMetadata, action: &str) -> anyhow::Result<()> {
    if metadata.has_installations() {
        bail!("Uninstall {id} from its providers before {action}");
    }
    Ok(())
}

pub fn plugin_unlink_from_catalog(id: &str) -> anyhow::Result<()> {
    let _lock = native_operation_lock(id)?;
    let metadata = load_plugin_metadata(id)?;
    ensure_not_installed(id, &metadata, "unlinking it")?;
    let dir = get_catalog_plugin_dir(id);
    if !fs::symlink_metadata(&dir)?.file_type().is_symlink() {
        bail!("Catalog plugin {id} is a real directory; unlink only removes links");
    }
    fs::remove_file(dir)?;
    update_value(&metadata_path(), |value| {
        object_at(value, "plugins")?.remove(id);
        Ok(())
    })
}

pub fn plugin_repair(apply: bool) -> anyhow::Result<Value> {
    let mut reports = Vec::new();
    for id in catalog_plugin_ids()? {
        let metadata = load_plugin_metadata(&id)?;
        let Some(source) = metadata
            .source
            .source_path
            .as_ref()
            .and_then(Value::as_str)
            .map(expand_home)
            .filter(|p| p.is_dir())
        else {
            continue;
        };
        let mut pairs = vec![(source.clone(), get_catalog_plugin_dir(&id))];
        if let Some(skills) = metadata.source.skills.as_ref().and_then(Value::as_array) {
            for skill in skills.iter().filter_map(Value::as_str) {
                validate_id(skill)?;
                pairs.push((
                    source.join("skills").join(skill),
                    get_catalog_skill_dir(skill),
                ));
            }
        }
        for (source, destination) in pairs {
            if !source.is_dir()
                || fs::symlink_metadata(&destination).is_ok_and(|m| m.file_type().is_symlink())
            {
                continue;
            }
            for file in payload_files(&source)? {
                let to = destination.join(file.strip_prefix(&source)?);
                if fs::symlink_metadata(&to).is_ok() {
                    continue;
                }
                if apply {
                    atomic_write(&to, &fs::read(&file)?)?;
                }
                reports.push(json!({"plugin": id, "path": to, "applied": apply}));
            }
        }
    }
    Ok(json!(reports))
}

pub fn plugin_remove_from_catalog(id: &str) -> anyhow::Result<()> {
    let _lock = native_operation_lock(id)?;
    let metadata = load_plugin_metadata(id)?;
    ensure_not_installed(id, &metadata, "removing it from the catalog")?;
    let directory = get_catalog_plugin_dir(id);
    if fs::symlink_metadata(&directory).is_err() {
        bail!(ErrorCode::NotFound.says(format!("Catalog plugin {id} not found")));
    }
    if let Some(skills) = metadata.source.skills.as_ref().and_then(Value::as_array) {
        for skill in skills.iter().filter_map(Value::as_str) {
            validate_id(skill)?;
            let path = get_catalog_skill_dir(skill);
            let skill_metadata =
                crate::core::skill_source::skill_metadata(skill).unwrap_or_else(|_| json!({}));
            if skill_metadata["plugin"] == id
                && fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
            {
                fs::remove_file(&path)?;
                update_value(&crate::paths::get_skills_metadata_path(), |value| {
                    object_at(value, "skills")?.remove(skill);
                    Ok(())
                })?;
            }
        }
    }
    crate::core::placement::remove_path(&directory)?;
    update_value(&metadata_path(), |value| {
        object_at(value, "plugins")?.remove(id);
        Ok(())
    })
}
