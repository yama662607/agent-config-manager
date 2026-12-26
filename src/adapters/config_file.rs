//! JSON and TOML server blocks, including disabled definitions held in a sidecar.
use super::{
    delete_server, disabled_path, put_server, recipe_from_native, resolve_key, server_block,
    ServerInfo, TargetName,
};
use crate::storage::{object_at, read_value, update_value, write_value};
use anyhow::{bail, Context};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;

pub(super) fn raw(target: TargetName, path: &Path) -> anyhow::Result<Map<String, Value>> {
    let value = read_value(path)?;
    match value.get(server_block(target)) {
        Some(value) => value
            .as_object()
            .cloned()
            .context("MCP server block must be an object"),
        None => Ok(Map::new()),
    }
}

pub(super) fn read(target: TargetName, path: &Path) -> anyhow::Result<HashMap<String, ServerInfo>> {
    let configured = raw(target, path)?;
    let mut result = HashMap::new();
    for (name, server) in &configured {
        result.insert(
            name.clone(),
            ServerInfo {
                enabled: server
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                recipe: Some(recipe_from_native(server)?),
            },
        );
    }
    if !target.spec().mcp_supports_inline_enabled {
        for (name, value) in read_value(&disabled_path(path))?.as_object().unwrap() {
            if !configured.contains_key(name) {
                result.insert(
                    name.clone(),
                    ServerInfo {
                        enabled: false,
                        recipe: Some(recipe_from_native(value)?),
                    },
                );
            }
        }
    }
    Ok(result)
}

pub(super) fn put(
    target: TargetName,
    path: &Path,
    key: &str,
    server: &Value,
) -> anyhow::Result<()> {
    update_value(path, |value| {
        object_at(value, server_block(target))?.insert(key.into(), server.clone());
        Ok(())
    })
}

pub(super) fn delete(target: TargetName, path: &Path, key: &str) -> anyhow::Result<()> {
    if path.exists() {
        update_value(path, |value| {
            object_at(value, server_block(target))?.remove(key);
            Ok(())
        })?;
    }
    Ok(())
}

pub(super) fn set_enabled(
    target: TargetName,
    path: &Path,
    name: &str,
    enabled: bool,
) -> anyhow::Result<()> {
    if target.spec().mcp_supports_inline_enabled {
        return update_value(path, |value| {
            let servers = object_at(value, server_block(target))?;
            let key = resolve_key(servers, name);
            let server = servers
                .get_mut(&key)
                .with_context(|| format!("MCP server not configured: {name}"))?;
            server["enabled"] = json!(enabled);
            Ok(())
        });
    }
    let saved_path = disabled_path(path);
    let configured = raw(target, path)?;
    let mut saved = read_value(&saved_path)?;
    let mut key = resolve_key(&configured, name);
    if !configured.contains_key(&key) {
        key = resolve_key(saved.as_object().unwrap(), name);
    }
    if enabled {
        if configured.contains_key(&key) {
            return Ok(());
        }
        let server = saved
            .get(&key)
            .with_context(|| {
                format!("No saved definition for {name}; add it from the catalog first")
            })?
            .clone();
        put_server(target, path, &key, &server)?;
        saved.as_object_mut().unwrap().remove(&key);
        write_value(&saved_path, &saved)?;
    } else if let Some(server) = configured.get(&key) {
        saved[&key] = server.clone();
        write_value(&saved_path, &saved)?;
        delete_server(target, path, &key)?;
    } else if saved.get(&key).is_none() {
        bail!("MCP server not configured: {name}");
    }
    Ok(())
}
