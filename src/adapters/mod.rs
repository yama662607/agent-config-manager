pub mod deepseek;
pub mod grok;

use crate::paths::{get_state_dir, home_dir};
use crate::storage::{object_at, read_value, update_value, write_value, FileLock};
use crate::types::{McpRecipe, TargetName, TransportType};
use anyhow::{bail, Context};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub enabled: bool,
    pub recipe: Option<McpRecipe>,
}

pub fn server_block(target: TargetName) -> &'static str {
    target.spec().mcp_server_block
}

pub fn sanitize_server_key(name: &str) -> String {
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return name.to_owned();
    }
    let base = name
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .trim_start_matches("server-")
        .trim_end_matches("-mcp");
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let clean = clean.trim_matches('_');
    if clean.is_empty() {
        "server".to_owned()
    } else {
        clean.to_owned()
    }
}

pub fn infer_package(recipe: &McpRecipe) -> Option<&str> {
    if !["npx", "npm", "pnpm", "yarn", "bunx"].contains(&recipe.command.as_deref()?) {
        return None;
    }
    recipe
        .args
        .as_ref()?
        .iter()
        .find(|a| !a.starts_with('-') && !["exec", "dlx", "run"].contains(&a.as_str()))
        .map(String::as_str)
}

pub fn recipe_from_native(value: &Value) -> anyhow::Result<McpRecipe> {
    if !value.is_object() {
        bail!("MCP server definition must be an object");
    }
    let mut raw = value.clone();
    if let Some(url) = value
        .get("url")
        .or_else(|| value.get("serverUrl"))
        .or_else(|| value.get("httpUrl"))
    {
        raw["url"] = url.clone();
    }
    if raw.get("transport").and_then(Value::as_str) == Some("streamable-http") {
        raw["transport"] = json!("http");
    }
    let mut recipe: McpRecipe =
        serde_json::from_value(raw).context("Invalid MCP server definition")?;
    recipe.transport = Some(if recipe.url.is_some() {
        if value.get("type").and_then(Value::as_str) == Some("sse") {
            TransportType::Sse
        } else {
            TransportType::Http
        }
    } else {
        TransportType::Stdio
    });
    Ok(recipe)
}

pub fn validate_recipe(recipe: &McpRecipe) -> anyhow::Result<()> {
    let command = recipe.command.as_deref().filter(|s| !s.trim().is_empty());
    let url = recipe.url.as_deref().filter(|s| !s.trim().is_empty());
    if command.is_some() == url.is_some() {
        bail!("Specify exactly one MCP command or URL");
    }
    if matches!(recipe.transport, Some(TransportType::Stdio)) && url.is_some()
        || matches!(
            recipe.transport,
            Some(TransportType::Http | TransportType::Sse)
        ) && command.is_some()
    {
        bail!("MCP transport conflicts with the selected command or URL");
    }
    if let Some(url) = url {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            bail!("MCP URL must use http or https");
        }
    }
    if command.is_some_and(|s| s.chars().any(char::is_control)) {
        bail!("MCP command contains control characters");
    }
    if let Some(env) = &recipe.env {
        for (key, value) in env {
            if key.is_empty()
                || !key
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                bail!("Invalid environment variable name: {key}");
            }
            if value.contains('\0') || value.len() > 5000 {
                bail!("Invalid environment value for {key}");
            }
        }
    }
    Ok(())
}

pub fn native_definition(
    target: TargetName,
    recipe: &McpRecipe,
    previous: Option<&Value>,
) -> anyhow::Result<Value> {
    validate_recipe(recipe)?;
    let mut server = previous.cloned().unwrap_or_else(|| json!({}));
    let object = server
        .as_object_mut()
        .context("Invalid existing MCP definition")?;
    for key in [
        "command",
        "args",
        "url",
        "httpUrl",
        "serverUrl",
        "cwd",
        "env",
        "type",
        "transport",
    ] {
        object.remove(key);
    }
    let spec = target.spec();
    let mut fields = serde_json::to_value(recipe)?.as_object().unwrap().clone();
    fields.remove("transport");
    if spec.mcp_url_field != "url" {
        if let Some(url) = fields.remove("url") {
            fields.insert(spec.mcp_url_field.into(), url);
        }
    }
    if spec.mcp_writes_type_field {
        fields.insert(
            "type".into(),
            json!(match recipe.transport {
                Some(TransportType::Sse) => "sse",
                _ if recipe.url.is_some() => "http",
                _ => "stdio",
            }),
        );
    }
    object.extend(fields);
    if spec.mcp_supports_inline_enabled {
        object.insert("enabled".into(), json!(true));
    }
    Ok(server)
}

fn disabled_path(path: &Path) -> PathBuf {
    let key = crate::storage::canonical_destination(path);
    let hash = format!("{:x}", Sha256::digest(key.to_string_lossy().as_bytes()));
    get_state_dir()
        .join("disabled-mcps")
        .join(format!("{hash}.json"))
}

fn operation_lock(path: &Path) -> PathBuf {
    PathBuf::from(format!(
        "{}.acm-operation.lock",
        crate::storage::canonical_destination(path).display()
    ))
}

fn servers(value: &Value, target: TargetName) -> anyhow::Result<Map<String, Value>> {
    match value.get(server_block(target)) {
        Some(value) => value
            .as_object()
            .cloned()
            .context("MCP server block must be an object"),
        None => Ok(Map::new()),
    }
}

pub fn raw_servers(target: TargetName, path: &Path) -> anyhow::Result<Map<String, Value>> {
    if target == TargetName::DeepSeek {
        return deepseek::raw_servers(path);
    }
    servers(&read_value(path)?, target)
}

pub fn resolve_key(servers: &Map<String, Value>, name: &str) -> String {
    if servers.contains_key(name) {
        return name.to_owned();
    }
    for (key, value) in servers {
        if recipe_from_native(value)
            .ok()
            .and_then(|r| infer_package(&r).map(str::to_owned))
            .as_deref()
            == Some(name)
        {
            return key.clone();
        }
    }
    sanitize_server_key(name)
}

pub fn get_mcp_servers<P: AsRef<Path>>(
    target: TargetName,
    config_path: P,
) -> anyhow::Result<HashMap<String, ServerInfo>> {
    let path = config_path.as_ref();
    validate_mcp_mutation_target(target, path)?;
    if target == TargetName::DeepSeek {
        return deepseek::get_mcp_servers(path);
    }
    let configured = raw_servers(target, path)?;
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

fn delegates_user_mcp_to_cli(target: TargetName, path: &Path) -> bool {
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

/// Check whether the native CLI can mutate the resolved user MCP file.
pub fn validate_mcp_mutation_target(target: TargetName, path: &Path) -> anyhow::Result<()> {
    if delegates_user_mcp_to_cli(target, path) {
        if let TargetName::Profile(instance) = target {
            if instance.mcp_config != instance.home_dir.join(".claude.json") {
                anyhow::bail!(
                    "profile {} has an MCP path that Claude CLI cannot select",
                    instance.id
                );
            }
        }
    }
    Ok(())
}

fn claude_command(target: TargetName, args: &[String]) -> anyhow::Result<()> {
    crate::core::plugin::provider_command(target, &home_dir(), args)
        .map(|_| ())
        .map_err(|error| {
            anyhow::anyhow!(
                "claude mcp failed: {}",
                crate::core::operations::redact_command_output(&format!("{error:#}"), args)
            )
        })
}

fn put_server(target: TargetName, path: &Path, key: &str, server: &Value) -> anyhow::Result<()> {
    if target == TargetName::DeepSeek {
        return deepseek::put_server(path, key, server);
    }
    if delegates_user_mcp_to_cli(target, path) {
        let previous = raw_servers(target, path)?.get(key).cloned();
        if previous.as_ref() == Some(server) {
            return Ok(());
        }
        if previous.is_some() {
            claude_command(
                target,
                &[
                    "mcp".into(),
                    "remove".into(),
                    key.into(),
                    "-s".into(),
                    "user".into(),
                ],
            )?;
        }
        if let Err(error) = claude_command(
            target,
            &[
                "mcp".into(),
                "add-json".into(),
                key.into(),
                serde_json::to_string(server)?,
                "-s".into(),
                "user".into(),
            ],
        ) {
            if let Some(previous) = previous {
                if let Err(rollback) = claude_command(
                    target,
                    &[
                        "mcp".into(),
                        "add-json".into(),
                        key.into(),
                        serde_json::to_string(&previous)?,
                        "-s".into(),
                        "user".into(),
                    ],
                ) {
                    return Err(error.context(format!(
                        "Restoring the previous server also failed: {rollback}"
                    )));
                }
            }
            return Err(error);
        }
        let actual = raw_servers(target, path)?;
        if !actual.get(key).is_some_and(|actual| {
            server
                .as_object()
                .unwrap()
                .iter()
                .all(|(k, v)| actual.get(k) == Some(v))
        }) {
            bail!("Claude reported success but the requested server was not persisted: {key}");
        }
    } else {
        update_value(path, |value| {
            object_at(value, server_block(target))?.insert(key.into(), server.clone());
            Ok(())
        })?;
    }
    Ok(())
}

fn delete_server(target: TargetName, path: &Path, key: &str) -> anyhow::Result<()> {
    if target == TargetName::DeepSeek {
        return deepseek::delete_server(path, key);
    }
    if delegates_user_mcp_to_cli(target, path) {
        if raw_servers(target, path)?.contains_key(key) {
            claude_command(
                target,
                &[
                    "mcp".into(),
                    "remove".into(),
                    key.into(),
                    "-s".into(),
                    "user".into(),
                ],
            )?;
            if raw_servers(target, path)?.contains_key(key) {
                bail!("Claude did not remove {key}");
            }
        }
    } else if path.exists() {
        update_value(path, |value| {
            object_at(value, server_block(target))?.remove(key);
            Ok(())
        })?;
    }
    Ok(())
}

/// Read-only validation shared by previews and locked writes.
pub fn preview_mcp_add(
    target: TargetName,
    path: &Path,
    server_name: &str,
    recipe: &McpRecipe,
) -> anyhow::Result<String> {
    validate_mcp_mutation_target(target, path)?;
    validate_recipe(recipe)?;
    let configured = raw_servers(target, path)?;
    let key = resolve_key(&configured, server_name);
    if key != server_name && configured.contains_key(&key) {
        let prior = recipe_from_native(&configured[&key])?;
        if infer_package(&prior).is_some_and(|package| package != server_name) {
            bail!("Server name collision: {server_name} would replace {key}");
        }
    }
    let saved = read_value(&disabled_path(path))?;
    if !saved.is_object() {
        bail!("Invalid saved MCP definitions");
    }
    native_definition(
        target,
        recipe,
        configured.get(&key).or_else(|| saved.get(&key)),
    )?;
    Ok(key)
}

pub fn add_mcp_to_config<P: AsRef<Path>>(
    target: TargetName,
    config_path: P,
    server_name: &str,
    recipe: &McpRecipe,
) -> anyhow::Result<String> {
    let path = config_path.as_ref();
    let _operation = FileLock::acquire(&operation_lock(path))?;
    let key = preview_mcp_add(target, path, server_name, recipe)?;
    let configured = raw_servers(target, path)?;
    let saved_path = disabled_path(path);
    let saved = read_value(&saved_path)?;
    put_server(
        target,
        path,
        &key,
        &native_definition(
            target,
            recipe,
            configured.get(&key).or_else(|| saved.get(&key)),
        )?,
    )?;
    if saved_path.exists() {
        let mut saved = read_value(&saved_path)?;
        saved.as_object_mut().unwrap().remove(&key);
        write_value(&saved_path, &saved)?;
    }
    Ok(key)
}

/// Replace an observed recipe without changing its enabled state or losing concurrent edits.
pub fn replace_mcp_recipe(
    target: TargetName,
    path: &Path,
    key: &str,
    expected: &ServerInfo,
    recipe: &McpRecipe,
) -> anyhow::Result<()> {
    validate_mcp_mutation_target(target, path)?;
    validate_recipe(recipe)?;
    let _operation = FileLock::acquire(&operation_lock(path))?;
    let current = get_mcp_servers(target, path)?;
    if current.get(key) != Some(expected) {
        bail!("MCP conflict: {key} changed since it was inspected; refresh before editing");
    }
    let configured = raw_servers(target, path)?;
    let saved_path = disabled_path(path);
    if !expected.enabled
        && !target.spec().mcp_supports_inline_enabled
        && !configured.contains_key(key)
    {
        let mut saved = read_value(&saved_path)?;
        let previous = saved
            .get(key)
            .context("Saved disabled MCP definition disappeared")?;
        saved[key] = native_definition(target, recipe, Some(previous))?;
        return write_value(&saved_path, &saved);
    }
    let previous = configured.get(key).context("MCP definition disappeared")?;
    let mut value = native_definition(target, recipe, Some(previous))?;
    if !expected.enabled {
        value["enabled"] = json!(false);
    }
    put_server(target, path, key, &value)
}

pub fn remove_mcp_from_config<P: AsRef<Path>>(
    target: TargetName,
    config_path: P,
    name: &str,
) -> anyhow::Result<()> {
    let path = config_path.as_ref();
    validate_mcp_mutation_target(target, path)?;
    let saved_path = disabled_path(path);
    let _operation = FileLock::acquire(&operation_lock(path))?;
    let mut saved = read_value(&saved_path)?;
    let configured = raw_servers(target, path)?;
    let key = resolve_key(&configured, name);
    delete_server(target, path, &key)?;
    if saved.as_object_mut().unwrap().remove(&key).is_some() {
        write_value(&saved_path, &saved)?;
    }
    Ok(())
}

pub fn set_mcp_enabled<P: AsRef<Path>>(
    target: TargetName,
    config_path: P,
    name: &str,
    enabled: bool,
) -> anyhow::Result<()> {
    let path = config_path.as_ref();
    validate_mcp_mutation_target(target, path)?;
    let _operation = FileLock::acquire(&operation_lock(path))?;
    if target == TargetName::DeepSeek {
        return deepseek::set_server_enabled(path, name, enabled);
    }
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
    let configured = raw_servers(target, path)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(value: Value) -> McpRecipe {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn server_keys_keep_safe_names_and_reduce_package_names() {
        for (name, key) in [
            ("already_safe-1", "already_safe-1"),
            ("@scope/server-files", "files"),
            ("@scope/notes-mcp", "notes"),
            ("bad name!", "bad_name"),
            ("日本", "server"),
            ("", "server"),
        ] {
            assert_eq!(sanitize_server_key(name), key, "{name:?}");
        }
    }

    #[test]
    fn packages_are_inferred_only_from_package_runners() {
        let package = |command: &str, args: &[&str]| {
            infer_package(&recipe(json!({"command":command,"args":args}))).map(str::to_owned)
        };
        assert_eq!(package("npx", &["-y", "pkg", "arg"]).unwrap(), "pkg");
        assert_eq!(package("pnpm", &["dlx", "pkg"]).unwrap(), "pkg");
        assert_eq!(package("npx", &["-y"]), None);
        assert_eq!(package("node", &["pkg"]), None);
        assert_eq!(infer_package(&recipe(json!({"command":"npx"}))), None);
    }

    #[test]
    fn native_recipes_normalize_url_aliases_and_transports() {
        for field in ["url", "serverUrl", "httpUrl"] {
            let parsed = recipe_from_native(&json!({field:"https://example.com"})).unwrap();
            assert_eq!(parsed.url.as_deref(), Some("https://example.com"));
            assert_eq!(parsed.transport, Some(TransportType::Http));
        }
        let transport = |value| recipe_from_native(&value).unwrap().transport.unwrap();
        assert_eq!(
            transport(json!({"url":"https://example.com","type":"sse"})),
            TransportType::Sse
        );
        assert_eq!(
            transport(json!({"url":"https://example.com","transport":"streamable-http"})),
            TransportType::Http
        );
        assert_eq!(transport(json!({"command":"echo"})), TransportType::Stdio);
        assert!(recipe_from_native(&json!("echo")).is_err());
        assert!(recipe_from_native(&json!({"command":1})).is_err());
    }

    #[test]
    fn recipes_require_one_endpoint_and_safe_values() {
        for valid in [
            json!({"command":"echo","env":{"_A1":"x"}}),
            json!({"url":"http://localhost","transport":"sse"}),
        ] {
            validate_recipe(&recipe(valid)).unwrap();
        }
        for invalid in [
            json!({}),
            json!({"command":"  "}),
            json!({"command":"echo","url":"https://example.com"}),
            json!({"command":"echo","transport":"http"}),
            json!({"url":"https://example.com","transport":"stdio"}),
            json!({"url":"file:///etc/passwd"}),
            json!({"command":"echo\n"}),
            json!({"command":"echo","env":{"1A":"x"}}),
            json!({"command":"echo","env":{"A-B":"x"}}),
            json!({"command":"echo","env":{"A":"\0"}}),
        ] {
            assert!(
                validate_recipe(&recipe(invalid.clone())).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn deepseek_toggle_waits_for_the_lock_and_keeps_concurrent_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cordis.patch.yml");
        let entry = |name: &str| {
            format!("- id: mcp-{name}\n  name: '@deepseek-ai/dsh-mcp-client'\n  config: {{serverName: {name}, transport: stdio, command: echo}}\n")
        };
        std::fs::write(&path, entry("first")).unwrap();
        let lock = FileLock::acquire(&operation_lock(&path)).unwrap();
        let toggle = std::thread::spawn({
            let path = path.clone();
            move || set_mcp_enabled(TargetName::DeepSeek, &path, "first", false)
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        std::fs::write(&path, entry("first") + &entry("second")).unwrap();
        drop(lock);
        toggle.join().unwrap().unwrap();

        let servers = get_mcp_servers(TargetName::DeepSeek, &path).unwrap();
        assert!(!servers["first"].enabled);
        assert!(servers["second"].enabled);
    }
}
