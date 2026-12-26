use super::*;
use crate::adapters::{get_mcp_servers, preview_mcp_add, validate_mcp_mutation_target, ServerInfo};
use crate::core::redact::redact_value;
use crate::types::McpCatalogEntry;
use std::collections::BTreeSet;
use std::path::Path;

struct Preview {
    action: &'static str,
    changes: Vec<Value>,
}

impl Preview {
    fn push(&mut self, target: Value, path: &Path, id: &str, before: Value, after: Value) {
        let fields: BTreeSet<_> = before
            .as_object()
            .into_iter()
            .chain(after.as_object())
            .flat_map(|obj| obj.keys())
            .filter(|key| before.get(*key) != after.get(*key))
            .collect();
        self.changes.push(json!({
            "target":target,"path":path,"resource":id,"action":self.action,
            "changed":before!=after,"changedFields":fields,
            "before":redact_value(&before),"after":redact_value(&after)
        }));
    }

    fn catalog(&mut self, id: &str, before: Option<&McpRecipe>, after: Option<&McpRecipe>) {
        self.push(
            json!("catalog"),
            &get_catalog_path(),
            id,
            json!(before),
            json!(after),
        );
    }

    fn catalog_command(&mut self, command: &McpSubcommands) -> anyhow::Result<()> {
        match command {
            McpSubcommands::Add(args) => {
                let change = RecipeChange::add(args)?;
                self.catalog(&args.id, change.before.as_ref(), Some(&change.after));
            }
            McpSubcommands::Edit { id, recipe: args } => {
                let change = RecipeChange::edit_catalog(id, args)?;
                self.catalog(id, change.before.as_ref(), Some(&change.after));
            }
            McpSubcommands::Remove { id } => {
                let old =
                    get_mcp(id)?.context(ErrorCode::NotFound.says("MCP not found in catalog"))?;
                self.catalog(id, Some(&old.recipe), None);
            }
            _ => bail!("This operation requires a provider scope"),
        }
        Ok(())
    }

    fn provider(
        &mut self,
        root: &Path,
        target: TargetName,
        catalog: &[McpCatalogEntry],
        command: &McpSubcommands,
    ) -> anyhow::Result<()> {
        let path = get_agent_mcp_config_path(root, target);
        if !matches!(command, McpSubcommands::Adopt { .. }) {
            validate_mcp_mutation_target(target, &path)?;
        }
        let servers = get_mcp_servers(target, &path)?;
        if let McpSubcommands::Add(args) = command {
            let change = RecipeChange::add(args)?;
            let key = preview_mcp_add(target, &path, &args.id, &change.after)?;
            self.push(
                json!(target),
                &path,
                &args.id,
                snapshot(servers.get(&key)),
                Mutation::Add(&change.after).after(),
            );
            return Ok(());
        }
        let specific = match command {
            McpSubcommands::Edit { id, .. }
            | McpSubcommands::Remove { id }
            | McpSubcommands::Enable { id }
            | McpSubcommands::Disable { id } => Some(id.as_str()),
            McpSubcommands::Update { id } | McpSubcommands::Adopt { id } => id.as_deref(),
            _ => unreachable!(),
        };
        let mut ids: Vec<_> = match specific {
            Some(id) => vec![id],
            None => servers.keys().map(String::as_str).collect(),
        };
        ids.sort();
        for id in ids {
            let current = resolve_native_server(&servers, catalog, id)?.map(|(_, info)| info);
            let old = current.and_then(|info| info.recipe.as_ref());
            let entry = old
                .and_then(|recipe| match_entry(catalog, id, recipe))
                .or_else(|| catalog.iter().find(|e| e.id == id));
            if matches!(command, McpSubcommands::Adopt { .. }) {
                if let Some(old) = old {
                    self.catalog(
                        entry.map_or(id, |e| &e.id),
                        entry.map(|e| &e.recipe),
                        Some(old),
                    );
                }
                continue;
            }
            if let Some(after) = project(command, target, id, current, entry)? {
                self.push(json!(target), &path, id, snapshot(current), after);
            }
        }
        Ok(())
    }
}

fn snapshot(server: Option<&ServerInfo>) -> Value {
    server.map_or(
        Value::Null,
        |s| json!({"enabled":s.enabled,"recipe":s.recipe}),
    )
}

fn project(
    command: &McpSubcommands,
    target: TargetName,
    id: &str,
    current: Option<&ServerInfo>,
    entry: Option<&McpCatalogEntry>,
) -> anyhow::Result<Option<Value>> {
    let edited;
    let plan = match command {
        McpSubcommands::Edit { recipe: args, .. } => {
            let Some(before) = current else {
                return Ok(None);
            };
            edited = recipe(id, args, before.recipe.clone())?;
            Mutation::Replace(before, &edited)
        }
        McpSubcommands::Remove { .. } => Mutation::Remove,
        McpSubcommands::Enable { .. } => {
            // A listing can report an enabled flag without exposing its recipe.
            // Keep the documented preview based on definitions we can show.
            Mutation::enable(
                current.filter(|s| s.recipe.is_some()),
                entry.map(|e| &e.recipe),
            )
            .context("No saved or catalog MCP definition")?
        }
        McpSubcommands::Disable { .. } => {
            let before =
                current.with_context(|| format!("MCP server not configured: {id} for {target}"))?;
            Mutation::Toggle(before, false)
        }
        McpSubcommands::Update { id: specific } => {
            let Some(before) = current else {
                return Ok(None);
            };
            let Some(entry) = entry else {
                if specific.is_some() {
                    bail!("MCP {id} is not in the catalog");
                }
                return Ok(None);
            };
            crate::adapters::validate_recipe(&entry.recipe)
                .with_context(|| format!("Invalid catalog MCP: {}", entry.id))?;
            Mutation::Replace(before, &entry.recipe)
        }
        _ => unreachable!(),
    };
    Ok(Some(plan.after()))
}

pub(super) fn preview(ctx: &ContextOptions, command: &McpSubcommands) -> anyhow::Result<()> {
    let action = match command {
        McpSubcommands::Add(_) => "add",
        McpSubcommands::Edit { .. } => "edit",
        McpSubcommands::Remove { .. } => "remove",
        McpSubcommands::Enable { .. } => "enable",
        McpSubcommands::Disable { .. } => "disable",
        McpSubcommands::Update { .. } => "update",
        McpSubcommands::Adopt { .. } => "adopt",
        _ => bail!("--dry-run requires an MCP mutation command"),
    };
    let mut plan = Preview {
        action,
        changes: Vec::new(),
    };
    if ctx.scope.catalog() {
        plan.catalog_command(command)?;
    } else {
        let root = ctx.root()?;
        if matches!(command, McpSubcommands::Adopt { .. }) && ctx.targets.len() != 1 {
            bail!("Choose one source provider with --target for mcp adopt");
        }
        let catalog = list_mcps()?;
        for &target in &ctx.targets {
            plan.provider(&root, target, &catalog, command)?;
        }
        if plan.changes.is_empty()
            && matches!(
                command,
                McpSubcommands::Edit { .. }
                    | McpSubcommands::Update { id: Some(_) }
                    | McpSubcommands::Adopt { id: Some(_) }
            )
        {
            bail!("MCP is not configured in this scope");
        }
        if matches!(command,McpSubcommands::Add(args) if !args.no_register) {
            plan.catalog_command(command)?;
        }
    }
    ctx.output(
        json!({"ok":true,"dryRun":true,"operation":format!("mcp.{action}"),"changes":plan.changes}),
    )
}
