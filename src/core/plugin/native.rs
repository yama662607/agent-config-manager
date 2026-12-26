//! Native lifecycle and explicit activation.
use super::{
    assemble_plugin, build_marketplace, digest_plugin, get_plugin_status, installation_key,
    load_plugin_metadata, native_operation_lock, protocol::Protocol, provider_command,
    update_metadata, validate_plugin_id,
};
use crate::paths::{get_catalog_plugin_dir, get_catalog_skill_dir, is_home_scope};
use crate::types::{PluginStatus, TargetName};
use anyhow::{bail, Context};
use serde_json::json;
use std::path::Path;

pub(super) fn validate_scope(root: &Path, targets: &[TargetName]) -> anyhow::Result<()> {
    if !is_home_scope(root) && targets.iter().any(|t| !t.spec().supports_project_plugins) {
        bail!("Native plugins for Codex, Antigravity, Grok and DeepSeek use home scope; use --home, or distribute individual skills/MCPs to a project");
    }
    Ok(())
}

pub fn register_marketplace(
    root: &Path,
    targets: &[TargetName],
    marketplace: &Path,
) -> anyhow::Result<()> {
    for &target in targets {
        if target.spec().uses_plugin_marketplace {
            let args = vec![
                "plugin".into(),
                "marketplace".into(),
                "add".into(),
                marketplace.display().to_string(),
            ];
            if let Err(error) = provider_command(target, root, &args) {
                let message = error.to_string().to_lowercase();
                if ![
                    "already configured",
                    "already added",
                    "already exists",
                    "already registered",
                    "duplicate marketplace",
                ]
                .iter()
                .any(|text| message.contains(text))
                {
                    return Err(error);
                }
                if !super::observation::marketplace_source_matches(root, target, marketplace)? {
                    bail!("Existing {target} marketplace refers to a different or unverified source; explicitly remove or reconfigure that marketplace before retrying. No plugin was installed from the old source");
                }
            }
        }
    }
    Ok(())
}

pub fn plugin_install(
    root: &Path,
    id: &str,
    targets: &[TargetName],
) -> anyhow::Result<PluginStatus> {
    for &target in targets {
        crate::core::provider_command::validate_provider_paths(target, "plugin")?;
    }
    let _lock = native_operation_lock(id)?;
    plugin_install_unlocked(root, id, targets)
}

pub(super) fn plugin_install_unlocked(
    root: &Path,
    id: &str,
    targets: &[TargetName],
) -> anyhow::Result<PluginStatus> {
    validate_scope(root, targets)?;
    let marketplace = build_marketplace(&[id.to_owned()])?;
    let digest = digest_plugin(&get_catalog_plugin_dir(id))?;
    let mut report = crate::core::operations::OperationReport::new("plugin.install", id);
    for &target in targets {
        let result = (|| {
            register_marketplace(root, &[target], &marketplace)?;
            let args = Protocol::for_target(target).install(root, &marketplace, id);
            if let Err(error) = provider_command(target, root, &args) {
                if target.provider() == TargetName::Grok
                    && error.to_string().contains("already installed")
                {
                    let observed = super::observation::observe_provider_plugin(root, id, target)?;
                    if observed.installed != Some(true) {
                        bail!("Grok reports an existing plugin, but its source could not be matched to this ACM deployment; existing installation was retained");
                    }
                    provider_command(target, root, &["plugin".into(), "update".into(), id.into()])?;
                } else {
                    return Err(error);
                }
            }
            update_metadata(id, |entry| {
                entry
                    .installations_mut()
                    .entry(installation_key(root, target))
                    .or_default()
                    .begin_install(target, root);
                Ok(())
            })
            .context("Provider installed the plugin but ACM could not record the installation")?;
            if target.spec().requires_explicit_plugin_enable {
                let args = vec!["plugin".into(), "enable".into(), id.into()];
                provider_command(target, root, &args).context(
                    "Plugin was installed, but native activation failed; retry installation",
                )?;
            }
            update_metadata(id, |entry| {
                let installation = entry
                    .installations_mut()
                    .get_mut(&installation_key(root, target))
                    .context("Installation record disappeared during activation")?;
                installation.deployed_digest = Some(json!(digest));
                installation.enabled = Some(true);
                installation.activation_pending = None;
                Ok(())
            })?;
            Ok(json!({"id":id,"installed":true}))
        })();
        report.push(target, result);
    }
    report.finish()?;
    get_plugin_status(root, id, targets)
}

pub(crate) fn plugin_remove_with_options(
    root: &Path,
    id: &str,
    targets: &[TargetName],
    keep_skills: bool,
    completed: &mut Vec<crate::core::operations::Envelope>,
) -> anyhow::Result<()> {
    if keep_skills {
        let plugin = get_plugin_status(root, id, targets)?;
        for &target in &plugin.targets {
            crate::core::provider_command::validate_provider_paths(target, "plugin")?;
        }
        let temp = tempfile::tempdir()?;
        assemble_plugin(id, &temp.path().join("plugin"))?;
        for skill in plugin.skills {
            let source = temp.path().join("plugin/skills").join(&skill);
            if !get_catalog_skill_dir(&skill).is_dir()
                || std::fs::symlink_metadata(get_catalog_skill_dir(&skill))?
                    .file_type()
                    .is_symlink()
            {
                crate::core::skill_source::import_skill(&source, Some(&skill), true)?;
            }
            let (report, _) = crate::core::operations::collect_targets(
                "plugin.keep-skills",
                &skill,
                targets,
                |target| crate::core::skill::skill_add(root, &skill, &[target], None),
            )?;
            completed.push(report);
        }
    }

    plugin_remove(root, id, targets)
}

pub fn plugin_remove(root: &Path, id: &str, targets: &[TargetName]) -> anyhow::Result<()> {
    validate_plugin_id(id)?;
    validate_scope(root, targets)?;
    let _lock = native_operation_lock(id)?;
    let metadata = load_plugin_metadata(id)?;
    let mut report = crate::core::operations::OperationReport::new("plugin.remove", id);
    for &target in targets {
        let result = (|| {
            let key = installation_key(root, target);
            if !metadata.recorded(root, target, &key) {
                return Ok(json!({"id":id,"installed":false,"skipped":true}));
            }
            let args = Protocol::for_target(target).remove(root, id);
            provider_command(target, root, &args)?;
            update_metadata(id, |entry| {
                // Explicit removal historically writes an empty installation table for legacy records.
                entry.installations_mut();
                entry.forget(root, target, &key);
                Ok(())
            })
            .context(
                "Provider removed the plugin but ACM could not update its installation record",
            )?;
            Ok(json!({"id":id,"installed":false}))
        })();
        report.push(target, result);
    }
    report.finish()?;
    Ok(())
}
