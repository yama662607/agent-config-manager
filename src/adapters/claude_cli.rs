//! User-scope writes must go through the native Claude CLI.
use super::{config_file, TargetName};
use crate::paths::home_dir;
use anyhow::bail;
use serde_json::Value;
use std::path::Path;

pub(super) fn applies(target: TargetName, path: &Path) -> bool {
    let spec = target.spec();
    if !spec.mcp_delegates_user_scope_to_cli {
        return false;
    }
    let home_config = crate::paths::get_agent_mcp_config_path(home_dir(), target);
    path == home_config
        || path
            .canonicalize()
            .ok()
            .zip(home_config.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

fn claude_command(target: TargetName, args: &[String]) -> anyhow::Result<()> {
    crate::core::provider_command::bounded_provider_command(target, &home_dir(), args)
        .map(|_| ())
        .map_err(|error| {
            anyhow::anyhow!(
                "claude mcp failed: {}",
                crate::core::redact::redact_command_output(&format!("{error:#}"), args)
            )
        })
}

fn claude_remove(target: TargetName, key: &str) -> anyhow::Result<()> {
    claude_command(
        target,
        &["mcp", "remove", key, "-s", "user"].map(String::from),
    )
}

fn claude_add(target: TargetName, key: &str, server: &Value) -> anyhow::Result<()> {
    let definition = serde_json::to_string(server)?;
    claude_command(
        target,
        &["mcp", "add-json", key, &definition, "-s", "user"].map(String::from),
    )
}

pub(super) fn put(
    target: TargetName,
    path: &Path,
    key: &str,
    server: &Value,
) -> anyhow::Result<()> {
    let previous = config_file::raw(target, path)?.get(key).cloned();
    if previous.as_ref() == Some(server) {
        return Ok(());
    }
    if previous.is_some() {
        claude_remove(target, key)?;
    }
    if let Err(error) = claude_add(target, key, server) {
        if let Some(previous) = previous {
            if let Err(rollback) = claude_add(target, key, &previous) {
                return Err(error.context(format!(
                    "Restoring the previous server also failed: {rollback}"
                )));
            }
        }
        return Err(error);
    }
    let actual = config_file::raw(target, path)?;
    if !actual.get(key).is_some_and(|actual| {
        server
            .as_object()
            .unwrap()
            .iter()
            .all(|(k, v)| actual.get(k) == Some(v))
    }) {
        bail!("Claude reported success but the requested server was not persisted: {key}");
    }
    Ok(())
}

pub(super) fn delete(target: TargetName, path: &Path, key: &str) -> anyhow::Result<()> {
    if config_file::raw(target, path)?.contains_key(key) {
        claude_remove(target, key)?;
        if config_file::raw(target, path)?.contains_key(key) {
            bail!("Claude did not remove {key}");
        }
    }
    Ok(())
}
