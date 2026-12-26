pub(crate) mod mutation;
use crate::adapters::{get_mcp_servers, infer_package, sanitize_server_key, validate_recipe};
use crate::catalog::store::{add_mcp, get_mcp, list_mcps};
use crate::error::ErrorCode;
use crate::paths::{get_agent_mcp_config_path, warn_unsupported_scope};
use crate::types::{
    McpCatalogEntry, McpRecipe, McpState, McpStatus, McpWorkspaceStatus, ResourceSource,
    TargetName, TransportType,
};
use anyhow::{bail, Context};
use mutation::Mutation;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub fn match_entry<'a>(
    entries: &'a [McpCatalogEntry],
    name: &str,
    recipe: &McpRecipe,
) -> Option<&'a McpCatalogEntry> {
    if let Some(entry) = entries.iter().find(|entry| entry.id == name) {
        return Some(entry);
    }
    let same: Vec<_> = entries
        .iter()
        .filter(|entry| {
            infer_package(&entry.recipe).is_some()
                && infer_package(&entry.recipe) == infer_package(recipe)
        })
        .collect();
    let exact: Vec<_> = same
        .iter()
        .filter(|entry| recipes_match(&entry.recipe, recipe))
        .collect();
    if exact.len() == 1 {
        return Some(exact[0]);
    }
    if same.len() == 1 {
        return Some(same[0]);
    }
    let exact: Vec<_> = entries
        .iter()
        .filter(|entry| recipes_match(&entry.recipe, recipe))
        .collect();
    if exact.len() == 1 {
        return Some(exact[0]);
    }
    let candidates: Vec<_> = entries
        .iter()
        .filter(|entry| sanitize_server_key(&entry.id) == sanitize_server_key(name))
        .filter(
            |entry| match (infer_package(&entry.recipe), infer_package(recipe)) {
                (Some(expected), Some(actual)) => expected == actual,
                _ => true,
            },
        )
        .collect();
    if candidates.len() == 1 {
        Some(candidates[0])
    } else {
        None
    }
}

pub fn recipes_match(left: &McpRecipe, right: &McpRecipe) -> bool {
    fn transport(recipe: &McpRecipe) -> TransportType {
        recipe.transport.unwrap_or(if recipe.url.is_some() {
            TransportType::Http
        } else {
            TransportType::Stdio
        })
    }
    left.command == right.command
        && transport(left) == transport(right)
        && left.url == right.url
        && left.cwd == right.cwd
        && left.args.clone().unwrap_or_default() == right.args.clone().unwrap_or_default()
        && left.env.clone().unwrap_or_default() == right.env.clone().unwrap_or_default()
}

pub fn resolve_native_server<'a>(
    servers: &'a HashMap<String, crate::adapters::ServerInfo>,
    catalog: &[McpCatalogEntry],
    id: &str,
) -> anyhow::Result<Option<(&'a String, &'a crate::adapters::ServerInfo)>> {
    if let Some(found) = servers.get_key_value(id) {
        return Ok(Some(found));
    }
    if let Some(found) = servers.get_key_value(&sanitize_server_key(id)) {
        if let Some(recipe) = found.1.recipe.as_ref() {
            let expected = catalog
                .iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| infer_package(&entry.recipe))
                .unwrap_or(id);
            let owner = match_entry(catalog, found.0, recipe);
            let ambiguous = owner.is_none()
                && catalog
                    .iter()
                    .filter(|entry| sanitize_server_key(&entry.id) == sanitize_server_key(id))
                    .count()
                    > 1;
            if infer_package(recipe).is_some_and(|actual| actual != expected)
                || owner.is_some_and(|entry| entry.id != id)
                || ambiguous
            {
                bail!(ErrorCode::Conflict.says(format!("MCP identity conflict: {id} would modify unrelated server {}; use its exact native key only when intended",found.0)));
            }
        }
        return Ok(Some(found));
    }
    let mut matches = servers.iter().filter(|(key, server)| {
        server.recipe.as_ref().is_some_and(|recipe| {
            match_entry(catalog, key, recipe).is_some_and(|entry| entry.id == id)
        })
    });
    let first = matches.next();
    if matches.next().is_some() {
        bail!("Ambiguous MCP identity {id}; use a native server key");
    }
    Ok(first)
}

pub fn get_mcp_workspace_status<P: AsRef<Path>>(
    project_root: P,
    targets: &[TargetName],
) -> anyhow::Result<McpWorkspaceStatus> {
    let root = project_root.as_ref();
    let native = native_servers(root, targets, &list_mcps()?)?;
    let inventory = super::plugin::Inventory::read()?;
    Ok(with_plugins(
        root,
        targets,
        native,
        &inventory,
        &inventory.status(root, targets),
    ))
}

pub(super) fn native_servers(
    root: &Path,
    targets: &[TargetName],
    catalog: &[McpCatalogEntry],
) -> anyhow::Result<HashMap<String, McpStatus>> {
    let mut server_map: HashMap<String, McpStatus> = HashMap::new();
    for &target in targets {
        for (name, info) in get_mcp_servers(target, get_agent_mcp_config_path(root, target))? {
            let recipe = info.recipe.unwrap_or_default();
            let found = match_entry(catalog, &name, &recipe);
            let state = if !info.enabled {
                McpState::Disabled
            } else if let Some(entry) = found {
                if recipes_match(&entry.recipe, &recipe) {
                    McpState::Synced
                } else {
                    McpState::Differs
                }
            } else {
                McpState::Inline
            };
            let name = found.map(|entry| entry.id.clone()).unwrap_or(name);
            let entry = server_map.entry(name.clone()).or_insert_with(|| McpStatus {
                name,
                enabled: false,
                targets: Vec::new(),
                recipe: recipe.clone(),
                source: if found.is_some() {
                    ResourceSource::Catalog
                } else {
                    ResourceSource::Inline
                },
                catalog: found.map(|entry| entry.recipe.clone()),
                state: HashMap::new(),
                deployed: HashMap::new(),
                plugin: None,
            });
            entry.enabled |= info.enabled;
            entry.targets.push(target);
            entry.state.insert(target, state);
            entry.deployed.insert(target, recipe);
        }
    }
    Ok(server_map)
}

pub(super) fn with_plugins(
    root: &Path,
    targets: &[TargetName],
    mut server_map: HashMap<String, McpStatus>,
    inventory: &super::plugin::Inventory,
    plugins: &crate::types::PluginWorkspaceStatus,
) -> McpWorkspaceStatus {
    for (plugin, servers) in inventory.servers(plugins) {
        for (name, recipe) in servers {
            if let Some(server) = server_map.get_mut(name) {
                if server.source == ResourceSource::Inline && recipes_match(&server.recipe, recipe)
                {
                    server.source = ResourceSource::Plugin;
                    server.plugin = Some(plugin.id.clone());
                    for state in server.state.values_mut() {
                        if *state == McpState::Inline {
                            *state = McpState::Plugin;
                        }
                    }
                }
            } else if plugin.enabled {
                let key = format!("{}:{name}", plugin.id);
                server_map.insert(
                    key.clone(),
                    McpStatus {
                        name: key,
                        enabled: true,
                        targets: plugin.targets.clone(),
                        recipe: recipe.clone(),
                        source: ResourceSource::Plugin,
                        catalog: None,
                        plugin: Some(plugin.id.clone()),
                        state: plugin
                            .targets
                            .iter()
                            .map(|target| (*target, McpState::Plugin))
                            .collect(),
                        deployed: plugin
                            .targets
                            .iter()
                            .map(|target| (*target, recipe.clone()))
                            .collect(),
                    },
                );
            }
        }
    }
    let mut servers: Vec<_> = server_map.into_values().collect();
    for server in &mut servers {
        for &target in targets {
            server.state.entry(target).or_insert(McpState::Missing);
        }
    }
    servers.sort_by(|a, b| a.name.cmp(&b.name));
    McpWorkspaceStatus {
        project_root: root.display().to_string(),
        total_count: servers.len(),
        enabled_count: servers.iter().filter(|s| s.enabled).count(),
        servers,
    }
}

pub fn package_recipe(id: &str) -> McpRecipe {
    McpRecipe {
        command: Some("npx".into()),
        args: Some(vec!["-y".into(), id.into()]),
        transport: Some(TransportType::Stdio),
        ..Default::default()
    }
}

pub fn catalog_recipe(
    id: &str,
    recipe: &McpRecipe,
    display_name: Option<&str>,
    description: Option<&str>,
) -> anyhow::Result<()> {
    validate_recipe(recipe)?;
    let mut entry = get_mcp(id)?.unwrap_or_else(|| McpCatalogEntry {
        id: id.into(),
        display_name: id.into(),
        description: String::new(),
        recipe: recipe.clone(),
        added_at: chrono::Utc::now().to_rfc3339(),
        tags: Vec::new(),
    });
    entry.recipe = recipe.clone();
    if let Some(value) = display_name {
        entry.display_name = value.into();
    }
    if let Some(value) = description {
        entry.description = value.into();
    }
    add_mcp(entry)
}

pub fn mcp_add<P: AsRef<Path>>(
    project_root: P,
    id: &str,
    targets: &[TargetName],
    custom: Option<&McpRecipe>,
) -> anyhow::Result<()> {
    let recipe = custom
        .cloned()
        .or(get_mcp(id)?.map(|e| e.recipe))
        .unwrap_or_else(|| package_recipe(id));
    validate_recipe(&recipe)?;
    let root = project_root.as_ref();
    warn_unsupported_scope(root, targets, "MCP configuration");
    // Parse every destination before applying any changes.
    for &target in targets {
        get_mcp_servers(target, get_agent_mcp_config_path(root, target))?;
    }
    for &target in targets {
        Mutation::Add(&recipe).apply(target, &get_agent_mcp_config_path(root, target), id)?;
    }
    Ok(())
}

/// The native MCP file of a target and the key and definition that `name` refers to in it.
struct NativeServer {
    path: PathBuf,
    found: Option<(String, crate::adapters::ServerInfo)>,
}

fn find_native_server(
    root: &Path,
    target: TargetName,
    catalog: &[McpCatalogEntry],
    name: &str,
) -> anyhow::Result<NativeServer> {
    let path = get_agent_mcp_config_path(root, target);
    let servers = get_mcp_servers(target, &path)?;
    let found = resolve_native_server(&servers, catalog, name)?
        .map(|(key, server)| (key.clone(), server.clone()));
    Ok(NativeServer { path, found })
}

pub fn mcp_remove<P: AsRef<Path>>(
    root: P,
    name: &str,
    targets: &[TargetName],
) -> anyhow::Result<()> {
    let catalog = list_mcps()?;
    for &target in targets {
        let native = find_native_server(root.as_ref(), target, &catalog, name)?;
        if let Some((key, _)) = native.found {
            Mutation::Remove.apply(target, &native.path, &key)?;
        }
    }
    Ok(())
}

pub(crate) fn parse_edited_recipe(data: &[u8]) -> anyhow::Result<McpRecipe> {
    let value: serde_json::Value = serde_json::from_slice(data)
        .context("Edited MCP recipe must be valid JSON; provider settings were not changed")?;
    for field in value
        .as_object()
        .context("MCP recipe must be a JSON object")?
        .keys()
    {
        if !["command", "args", "url", "cwd", "env", "transport"].contains(&field.as_str()) {
            bail!("Unknown MCP recipe field: {field}; provider settings were not changed");
        }
    }
    let recipe: McpRecipe = serde_json::from_value(value)
        .context("Invalid MCP recipe; provider settings were not changed")?;
    crate::adapters::validate_recipe(&recipe)?;
    Ok(recipe)
}

pub(crate) fn mcp_native_identity(
    root: &Path,
    mcp: &McpStatus,
    target: TargetName,
) -> anyhow::Result<(String, crate::adapters::ServerInfo)> {
    let entries = crate::catalog::store::list_mcps()?;
    let servers = get_mcp_servers(target, get_agent_mcp_config_path(root, target))?;
    let mut matches = servers.into_iter().filter(|(name, info)| {
        let canonical = info
            .recipe
            .as_ref()
            .and_then(|recipe| match_entry(&entries, name, recipe))
            .map(|entry| entry.id.as_str())
            .unwrap_or(name.as_str());
        canonical == mcp.name
    });
    let selected = matches
        .next()
        .context("MCP definition no longer exists on this target; refresh and try again")?;
    if matches.next().is_some() {
        bail!("Multiple native MCP definitions match this item; resolve the ambiguity using the CLI first");
    }
    Ok(selected)
}

/// Use the same saved or catalog definition as CLI enable. Never copy
/// another target's local recipe into a missing target.
pub(crate) fn toggle_mcp(root: &Path, mcp: &McpStatus, target: TargetName) -> anyhow::Result<bool> {
    let state = mcp.state.get(&target).copied().unwrap_or(McpState::Missing);
    if state == McpState::Missing {
        enable(root, &mcp.name, &[target], Lookup::Selected)?;
    } else {
        let (key, _) = mcp_native_identity(root, mcp, target)?;
        if state.is_active() {
            mcp_disable(root, &key, &[target])?;
        } else {
            mcp_enable(root, &key, &[target])?;
        }
    }
    Ok(!state.is_active())
}

pub fn mcp_enable<P: AsRef<Path>>(
    root: P,
    name: &str,
    targets: &[TargetName],
) -> anyhow::Result<()> {
    enable(root.as_ref(), name, targets, Lookup::Cli)
}

enum Lookup {
    // Keep CLI alias resolution. A selected row already has a canonical ID
    // and must never pick a different package with the same short name.
    Cli,
    Selected,
}

fn enable(root: &Path, name: &str, targets: &[TargetName], lookup: Lookup) -> anyhow::Result<()> {
    let entries = list_mcps()?;
    let mut changed = false;
    for &target in targets {
        let native = find_native_server(root, target, &entries, name)?;
        let (key, server) = native
            .found
            .as_ref()
            .map_or((name, None), |(key, info)| (key.as_str(), Some(info)));
        let fallback = if server.is_some() {
            None
        } else {
            entries
                .iter()
                .find(|e| {
                    e.id == name
                        || (matches!(lookup, Lookup::Cli) && sanitize_server_key(&e.id) == name)
                })
                .map(|e| &e.recipe)
        };
        if let Some(change) = Mutation::enable(server, fallback) {
            change.apply(target, &native.path, key)?;
            changed = true;
        }
    }
    if !changed {
        bail!("No saved or catalog definition for {name}");
    }
    Ok(())
}

pub fn mcp_disable<P: AsRef<Path>>(
    root: P,
    name: &str,
    targets: &[TargetName],
) -> anyhow::Result<()> {
    let entries = list_mcps()?;
    let mut found = false;
    for &target in targets {
        let native = find_native_server(root.as_ref(), target, &entries, name)?;
        if let Some((key, server)) = native.found {
            Mutation::Toggle(&server, false).apply(target, &native.path, &key)?;
            found = true;
        }
    }
    if !found {
        bail!("MCP server not configured: {name}");
    }
    Ok(())
}

pub fn mcp_update(
    root: &Path,
    name: Option<&str>,
    targets: &[TargetName],
) -> anyhow::Result<Vec<String>> {
    let entries = list_mcps()?;
    let status = get_mcp_workspace_status(root, targets)?;
    let mut candidates = Vec::new();
    let mut found = name.is_none();
    for server in status.servers {
        if server.source == ResourceSource::Plugin {
            continue;
        }
        let entry = match_entry(&entries, &server.name, &server.recipe);
        if name.is_some_and(|n| n != server.name && entry.map(|e| e.id.as_str()) != Some(n)) {
            continue;
        }
        found = true;
        let Some(entry) = entry else {
            if name.is_some() {
                bail!("Not in the catalog: {}", server.name);
            }
            continue;
        };
        // Known invalid recipes and stale snapshots must fail before the first write.
        validate_recipe(&entry.recipe)
            .with_context(|| format!("Invalid catalog MCP: {}", entry.id))?;
        for &target in targets {
            if server
                .deployed
                .get(&target)
                .is_some_and(|recipe| !recipes_match(recipe, &entry.recipe))
            {
                let native = find_native_server(root, target, &entries, &server.name)?;
                let (key, observed) = native.found.context("MCP changed during update")?;
                if observed.recipe.as_ref() != server.deployed.get(&target) {
                    bail!(ErrorCode::Conflict.says(format!(
                        "MCP conflict: {} changed during update",
                        server.name
                    )));
                }
                candidates.push((
                    target,
                    native.path,
                    key,
                    observed,
                    entry.recipe.clone(),
                    server.name.clone(),
                ));
            }
        }
    }
    if !found {
        bail!("MCP server not configured: {}", name.unwrap());
    }
    let mut updates = crate::core::operations::McpUpdates::default();
    for (target, path, key, observed, recipe, name) in candidates {
        let result = Mutation::Replace(&observed, &recipe).apply(target, &path, &key);
        updates.push(target, &name, result);
    }
    updates.finish()
}

pub fn mcp_adopt(
    root: &Path,
    name: Option<&str>,
    target: TargetName,
) -> anyhow::Result<Vec<String>> {
    let entries = list_mcps()?;
    let mut adopted = Vec::new();
    let mut found = name.is_none();
    for (key, info) in get_mcp_servers(target, get_agent_mcp_config_path(root, target))? {
        let recipe = info.recipe.context("No recipe to adopt")?;
        let entry = match_entry(&entries, &key, &recipe);
        if name.is_some_and(|n| n != key && entry.map(|e| e.id.as_str()) != Some(n)) {
            continue;
        }
        found = true;
        if entry.is_some_and(|e| recipes_match(&e.recipe, &recipe)) {
            continue;
        }
        let id = entry.map(|e| e.id.as_str()).unwrap_or(&key);
        catalog_recipe(id, &recipe, None, None)?;
        adopted.push(id.to_owned());
    }
    if !found {
        bail!("MCP server not configured: {}", name.unwrap());
    }
    Ok(adopted)
}

pub fn local_recipe(source: &Path) -> anyhow::Result<McpRecipe> {
    let dir = source
        .canonicalize()
        .context(ErrorCode::NotFound.says("Local MCP source directory not found"))?;
    let python = dir.join("pyproject.toml");
    if python.is_file() {
        let raw: toml::Value = toml::from_str(&std::fs::read_to_string(python)?)?;
        let project = raw
            .get("project")
            .context("Missing project table in pyproject.toml")?;
        let name = project
            .get("scripts")
            .and_then(toml::Value::as_table)
            .and_then(|t| t.keys().next())
            .map(String::as_str)
            .or_else(|| project.get("name").and_then(toml::Value::as_str))
            .context("No Python entry point found")?;
        return Ok(McpRecipe {
            command: Some("uv".into()),
            args: Some(vec![
                "run".into(),
                "--directory".into(),
                dir.display().to_string(),
                name.into(),
            ]),
            transport: Some(TransportType::Stdio),
            ..Default::default()
        });
    }
    let package = dir.join("package.json");
    if package.is_file() {
        let raw = crate::storage::read_value(&package)?;
        let bin = raw
            .get("bin")
            .and_then(|v| {
                v.as_str().or_else(|| {
                    v.as_object()
                        .and_then(|o| o.values().next())
                        .and_then(serde_json::Value::as_str)
                })
            })
            .or_else(|| raw.get("main").and_then(serde_json::Value::as_str))
            .unwrap_or("index.js");
        let bun =
            bin.ends_with(".ts") || dir.join("bun.lock").exists() || dir.join("bun.lockb").exists();
        let mut args = if bun { vec!["run".into()] } else { Vec::new() };
        args.push(dir.join(bin).display().to_string());
        return Ok(McpRecipe {
            command: Some(if bun { "bun" } else { "node" }.into()),
            args: Some(args),
            transport: Some(TransportType::Stdio),
            ..Default::default()
        });
    }
    bail!(
        "No pyproject.toml or package.json in {}; use --command and --args",
        dir.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::ServerInfo;

    fn entry(id: &str, recipe: McpRecipe) -> McpCatalogEntry {
        McpCatalogEntry {
            id: id.into(),
            display_name: id.into(),
            description: String::new(),
            recipe,
            added_at: String::new(),
            tags: Vec::new(),
        }
    }
    fn command(name: &str) -> McpRecipe {
        McpRecipe {
            command: Some(name.into()),
            ..Default::default()
        }
    }
    fn servers(items: &[(&str, McpRecipe)]) -> HashMap<String, ServerInfo> {
        items
            .iter()
            .map(|(key, recipe)| {
                (
                    key.to_string(),
                    ServerInfo {
                        enabled: true,
                        recipe: Some(recipe.clone()),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn catalog_entries_match_by_id_then_package_then_unique_recipe() {
        let id = |entries: &[McpCatalogEntry], name: &str, recipe: &McpRecipe| {
            match_entry(entries, name, recipe).map(|entry| entry.id.clone())
        };
        let entries = [
            entry("one", package_recipe("pkg-one")),
            entry("two", command("two-bin")),
        ];
        assert_eq!(
            id(&entries, "two", &package_recipe("pkg-one")).unwrap(),
            "two"
        );
        assert_eq!(
            id(&entries, "other", &package_recipe("pkg-one")).unwrap(),
            "one"
        );
        assert_eq!(id(&entries, "other", &command("two-bin")).unwrap(), "two");
        assert_eq!(id(&entries, "other", &command("unknown")), None);

        let duplicates = [entry("a", command("same")), entry("b", command("same"))];
        assert_eq!(id(&duplicates, "other", &command("same")), None);
    }

    #[test]
    fn recipes_compare_with_implicit_transport_and_empty_collections() {
        let explicit = McpRecipe {
            args: Some(Vec::new()),
            env: Some(HashMap::new()),
            transport: Some(TransportType::Stdio),
            ..command("echo")
        };
        assert!(recipes_match(&command("echo"), &explicit));
        assert!(!recipes_match(&command("echo"), &command("cat")));
    }

    #[test]
    fn native_servers_resolve_by_key_or_identity_and_reject_other_owners() {
        let catalog = [entry(
            "@scope/server-files",
            package_recipe("@scope/server-files"),
        )];
        let key = |servers: &HashMap<String, ServerInfo>, id: &str| {
            resolve_native_server(servers, &catalog, id)
                .map(|found| found.map(|(key, _)| key.clone()))
        };
        let exact = servers(&[("custom", command("anything"))]);
        assert_eq!(key(&exact, "custom").unwrap().unwrap(), "custom");
        assert_eq!(key(&exact, "missing").unwrap(), None);

        let owned = servers(&[("files", package_recipe("@scope/server-files"))]);
        assert_eq!(
            key(&owned, "@scope/server-files").unwrap().unwrap(),
            "files"
        );
        let renamed = servers(&[("mine", package_recipe("@scope/server-files"))]);
        assert_eq!(
            key(&renamed, "@scope/server-files").unwrap().unwrap(),
            "mine"
        );

        let foreign = servers(&[("files", package_recipe("@other/server-files"))]);
        assert!(key(&foreign, "@scope/server-files")
            .unwrap_err()
            .to_string()
            .contains("identity conflict"));
        let twice = servers(&[
            ("first", package_recipe("@scope/server-files")),
            ("second", package_recipe("@scope/server-files")),
        ]);
        assert!(key(&twice, "@scope/server-files")
            .unwrap_err()
            .to_string()
            .contains("Ambiguous"));
    }
}
