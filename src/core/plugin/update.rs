//! Source identity, version policy and update projection.
use super::{
    catalog::register_source,
    digest_plugin, get_plugin_status, installation_key, load_plugin_metadata,
    native::{plugin_install_unlocked, validate_scope},
    native_operation_lock, parse_plugin_dir, plugin_import, validate_plugin_id,
};
use crate::paths::{expand_home, format_home_path, get_catalog_dir, get_catalog_plugin_dir};
use crate::types::{PluginUpdateResult, TargetName};
use anyhow::{bail, Context};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn resolve_plugin_source(id: &str) -> anyhow::Result<PathBuf> {
    let metadata = load_plugin_metadata(id)?;
    let recorded = match metadata.source.source_path.as_ref() {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) if !path.is_empty() => Some(expand_home(path)),
        _ => bail!("Invalid sourcePath provenance for plugin {id}"),
    };
    let app = match metadata.source.source_app.as_ref() {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) if !name.is_empty() => Some(name.as_str()),
        _ => bail!("Invalid sourceApp provenance for plugin {id}"),
    };
    let catalog = get_catalog_plugin_dir(id);
    // A shared manifest name is not evidence that two local sources have the same owner.
    // Only a recorded application origin permits relocation discovery. Catalog-only entries
    // continue to use their own payload; missing local origins require explicit re-import.
    if app.is_none() {
        return match recorded {
            Some(source) if source.is_dir() => Ok(source),
            Some(_) => bail!("Plugin source missing for {id}; use plugin import <new path> --as {id} --force to explicitly select its replacement"),
            None => catalog.canonicalize().with_context(|| format!("Plugin source missing for {id}; import its source before updating")),
        };
    }
    let original_name = metadata
        .source
        .source_name
        .as_ref()
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| parse_plugin_dir(&catalog).ok().map(|p| p.name))
        .unwrap_or_else(|| id.into());
    let mut roots = crate::core::discovery::provider_plugin_roots();
    roots.extend(crate::core::discovery::desktop_roots());
    if let Some(source) = &recorded {
        if let Some(parent) = source.ancestors().skip(1).take(3).find(|p| p.is_dir()) {
            roots.push((parent.to_path_buf(), TargetName::Claude));
        }
    }
    let catalog_root = get_catalog_dir()
        .canonicalize()
        .unwrap_or_else(|_| get_catalog_dir());
    let mut candidates: Vec<_> = crate::core::discovery::discover_plugins(&roots, 8)?
        .into_iter()
        .filter(|p| {
            p.name == original_name
                && !p.source_path.starts_with(&catalog_root)
                && app.is_none_or(|app| p.app.as_deref() == Some(app))
        })
        .collect();
    candidates.sort_by_key(|p| {
        numeric_version(p.app_version.as_deref().unwrap_or(&p.version)).unwrap_or_default()
    });
    if let Some(candidate) = candidates.pop() {
        return Ok(candidate.source_path);
    }
    recorded.filter(|p| p.is_dir()).or_else(|| if metadata.source.source_path.is_none() { catalog.canonicalize().ok() } else { None })
        .with_context(|| format!("Plugin source missing for {id}; use plugin discover or plugin import <new path> --as {id} --force"))
}

fn numeric_version(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|v| v.parse().ok()).collect()
}
fn older(candidate: &str, recorded: &str) -> bool {
    let (Some(mut candidate), Some(mut recorded)) =
        (numeric_version(candidate), numeric_version(recorded))
    else {
        return false;
    };
    let len = candidate.len().max(recorded.len());
    candidate.resize(len, 0);
    recorded.resize(len, 0);
    candidate < recorded
}

pub fn plugin_update(
    root: &Path,
    id: &str,
    targets: &[TargetName],
) -> anyhow::Result<PluginUpdateResult> {
    plugin_update_options(root, id, targets, false, false)
}

pub fn plugin_update_options(
    root: &Path,
    id: &str,
    targets: &[TargetName],
    force: bool,
    dry_run: bool,
) -> anyhow::Result<PluginUpdateResult> {
    validate_plugin_id(id)?;
    validate_scope(root, targets)?;
    for &target in targets {
        crate::core::provider_command::validate_provider_paths(target, "plugin")?;
    }
    // A dry-run must not create machine-state lock files.
    let _lock = if dry_run {
        None
    } else {
        Some(native_operation_lock(id)?)
    };
    let status = get_plugin_status(root, id, targets)?;
    let metadata = load_plugin_metadata(id)?;
    let catalog = get_catalog_plugin_dir(id);
    let source = resolve_plugin_source(id)?;
    if !dry_run {
        if let Some(git_root) = source.ancestors().find(|p| p.join(".git").exists()) {
            let output = Command::new("git")
                .arg("-C")
                .arg(git_root)
                .args(["pull", "--ff-only"])
                .output()?;
            if !output.status.success() {
                bail!(
                    "Plugin update failed: {}",
                    crate::core::redact::redact_text(
                        String::from_utf8_lossy(&output.stderr).trim()
                    )
                );
            }
        }
    }
    // Validate after pulling: an upstream checkout can change the candidate version.
    let (_, app_version) = crate::core::discovery::source_origin(&source);
    let info = parse_plugin_dir(&source)?;
    let candidate = app_version.as_deref().unwrap_or(&info.version);
    let recorded = metadata
        .source
        .source_app_version
        .as_ref()
        .or(metadata.source.version.as_ref())
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !force && older(candidate, recorded) {
        bail!("Source version {candidate} is older than recorded {recorded}; use --force to allow a downgrade");
    }
    let digest = digest_plugin(&source)?;
    let source_updated = metadata
        .source
        .source_digest
        .as_ref()
        .and_then(Value::as_str)
        != Some(&digest)
        || metadata.source.source_path.as_ref().and_then(Value::as_str)
            != Some(format_home_path(&source).as_str())
        || app_version.as_deref().is_some_and(|version| {
            metadata
                .source
                .source_app_version
                .as_ref()
                .and_then(Value::as_str)
                != Some(version)
        });
    if source_updated && !dry_run {
        if !fs::symlink_metadata(&catalog).is_ok_and(|m| m.file_type().is_symlink())
            && catalog.canonicalize().ok().as_ref() != Some(&source)
        {
            plugin_import(&source, Some(id), true)?;
        } else {
            register_source(id, &source, &info)?;
        }
    }
    let deployment_digest = if dry_run && source_updated {
        digest
    } else {
        digest_plugin(&catalog)?
    };
    let pending: Vec<_> = status
        .targets
        .into_iter()
        .filter(|&target| {
            let installation = metadata.installation(&installation_key(root, target));
            // Retry pending activation but do not activate an unknown or disabled installation.
            installation.is_none_or(|i| {
                (i.recorded_enabled() || i.activation_pending == Some(true))
                    && i.deployed_digest.as_ref().and_then(Value::as_str)
                        != Some(deployment_digest.as_str())
            })
        })
        .collect();
    if !dry_run && !pending.is_empty() {
        plugin_install_unlocked(root, id, &pending)?;
    }
    let changed = source_updated || !pending.is_empty();
    Ok(PluginUpdateResult {
        id: id.into(),
        updated: changed && !dry_run,
        message: if dry_run && changed {
            "Would update source or retry pending native deployments"
        } else if changed {
            "Updated source and pending native deployments"
        } else {
            "Up to date"
        }
        .into(),
        reprojected_targets: if dry_run { Vec::new() } else { pending },
    })
}
