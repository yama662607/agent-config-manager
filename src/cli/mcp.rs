mod preview;
use super::*;
use crate::catalog::store::{get_mcp, list_mcps, remove_mcp};
use crate::core::mcp::mutation::Mutation;
use crate::core::mcp::*;
use crate::error::ErrorCode;
use crate::types::{McpRecipe, TransportType};
use preview::preview;

fn recipe(id: &str, args: &RecipeArgs, base: Option<McpRecipe>) -> anyhow::Result<McpRecipe> {
    let mut recipe = if let Some(local) = &args.local {
        local_recipe(local)?
    } else if let Some(package) = &args.from_package {
        package_recipe(package)
    } else {
        base.unwrap_or_else(|| package_recipe(id))
    };
    if let Some(command) = &args.command {
        recipe.command = Some(command.clone());
        recipe.url = None;
        recipe.transport = Some(TransportType::Stdio);
    }
    if let Some(url) = &args.url {
        recipe.url = Some(url.clone());
        recipe.command = None;
        recipe.args = None;
        recipe.transport = Some(TransportType::Http);
    }
    if !args.args.is_empty() {
        recipe.args = Some(args.args.clone());
    }
    if let Some(json) = &args.args_json {
        recipe.args =
            Some(serde_json::from_str(json).context("--args must be a JSON array of strings")?);
    }
    if let Some(cwd) = &args.cwd {
        recipe.cwd = Some(cwd.clone());
    }
    if !args.env.is_empty() {
        let mut env = recipe.env.take().unwrap_or_default();
        for value in &args.env {
            if value.trim().starts_with('{') {
                let supplied: std::collections::HashMap<String, String> =
                    serde_json::from_str(value)
                        .context("--env JSON must map variable names to strings")?;
                env.extend(supplied);
                continue;
            }
            let (key, value) = value.split_once('=').context("--env requires KEY=VALUE")?;
            if key.is_empty() {
                bail!("Environment variable name cannot be empty");
            }
            env.insert(key.into(), value.into());
        }
        recipe.env = Some(env);
    }
    crate::adapters::validate_recipe(&recipe)?;
    Ok(recipe)
}

struct RecipeChange {
    before: Option<McpRecipe>,
    after: McpRecipe,
}

impl RecipeChange {
    fn add(args: &McpAddArgs) -> anyhow::Result<Self> {
        let before = get_mcp(&args.id)?.map(|e| e.recipe);
        let after = recipe(&args.id, &args.recipe, before.clone())?;
        Ok(Self { before, after })
    }
    fn edit_catalog(id: &str, args: &RecipeArgs) -> anyhow::Result<Self> {
        let old = get_mcp(id)?.context(ErrorCode::NotFound.says("MCP not found in catalog"))?;
        let after = recipe(id, args, Some(old.recipe.clone()))?;
        Ok(Self {
            before: Some(old.recipe),
            after,
        })
    }
}

pub fn run(ctx: &ContextOptions, args: McpArgs) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    if args.command.is_none()
        && !args.dry_run
        && !ctx.scope.catalog()
        && !ctx.json
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        return ctx.tui(crate::tui::app::ActiveTab::Mcp);
    }
    let command = args
        .command
        .unwrap_or(McpSubcommands::List(Filters::default()));
    if args.dry_run {
        return preview(ctx, &command);
    }
    match command {
        McpSubcommands::List(filter) => {
            let metadata = metadata_block(&get_mcps_metadata_path(), "mcps")?;
            if ctx.scope.catalog() {
                let items = list_mcps()?
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<Vec<_>, _>>()?;
                ctx.output(filtered(items, &filter, &metadata))
            } else {
                let root = ctx.root()?;
                let items = get_mcp_workspace_status(&root, &ctx.targets)?
                    .servers
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<Vec<_>, _>>()?;
                let servers = filtered(items, &filter, &metadata);
                ctx.output(json!({"projectRoot": root, "totalCount": servers.len(), "enabledCount": servers.iter().filter(|s| s["enabled"] == true).count(), "servers": servers}))
            }
        }
        McpSubcommands::Show { id } => {
            if ctx.scope.catalog() {
                ctx.output(
                    get_mcp(&id)?.context(ErrorCode::NotFound.says("MCP not found in catalog"))?,
                )
            } else {
                ctx.output(
                    get_mcp_workspace_status(ctx.root()?, &ctx.targets)?
                        .servers
                        .into_iter()
                        .find(|s| {
                            s.name == id || s.name == crate::adapters::sanitize_server_key(&id)
                        })
                        .context("MCP not configured in this scope")?,
                )
            }
        }
        McpSubcommands::Add(args) => {
            let value = RecipeChange::add(&args)?.after;
            if !ctx.scope.catalog() {
                let root = ctx.root()?;
                ctx.for_targets("mcp.add", &args.id, |target| {
                    mcp_add(&root, &args.id, &[target], Some(&value))
                })?;
            }
            if ctx.scope.catalog() || !args.no_register {
                catalog_recipe(
                    &args.id,
                    &value,
                    args.display_name.as_deref(),
                    args.description.as_deref(),
                )?;
            }
            ctx.done(format!("Added MCP {}", args.id))
        }
        McpSubcommands::Edit { id, recipe: args } => {
            if ctx.scope.catalog() {
                let change = RecipeChange::edit_catalog(&id, &args)?;
                catalog_recipe(&id, &change.after, None, None)?;
            } else {
                let root = ctx.root()?;
                let mut planned = Vec::new();
                let catalog = list_mcps()?;
                for &target in &ctx.targets {
                    let path = get_agent_mcp_config_path(&root, target);
                    let servers = crate::adapters::get_mcp_servers(target, &path)?;
                    if let Some((key, server)) = resolve_native_server(&servers, &catalog, &id)? {
                        planned.push((
                            target,
                            path,
                            key.clone(),
                            recipe(&id, &args, server.recipe.clone())?,
                            server.clone(),
                        ));
                    }
                }
                if planned.is_empty() {
                    bail!("MCP {id} is not configured in this scope");
                }
                ctx.for_targets("mcp.edit", &id, |target| {
                    if let Some((_, path, key, value, expected)) =
                        planned.iter().find(|(t, ..)| *t == target)
                    {
                        Mutation::Replace(expected, value).apply(target, path, key)?;
                        return Ok(json!({"changed":true}));
                    }
                    Ok(json!({"changed":false,"reason":"not configured"}))
                })?;
            }
            ctx.done(format!("Edited MCP {id}"))
        }
        McpSubcommands::Remove { id } => {
            if ctx.scope.catalog() {
                if !remove_mcp(&id)? {
                    bail!(ErrorCode::NotFound.says(format!("MCP {id} not found in catalog")));
                }
            } else {
                let root = ctx.root()?;
                ctx.for_targets("mcp.remove", &id, |target| {
                    mcp_remove(&root, &id, &[target])
                })?;
            }
            ctx.done(format!("Removed MCP {id}"))
        }
        McpSubcommands::Enable { id } => {
            provider_scope(ctx)?;
            let root = ctx.root()?;
            ctx.for_targets("mcp.enable", &id, |target| {
                mcp_enable(&root, &id, &[target])
            })?;
            ctx.done(format!("Enabled MCP {id}"))
        }
        McpSubcommands::Disable { id } => {
            provider_scope(ctx)?;
            let root = ctx.root()?;
            ctx.for_targets("mcp.disable", &id, |target| {
                mcp_disable(&root, &id, &[target])
            })?;
            ctx.done(format!("Disabled MCP {id}"))
        }
        McpSubcommands::Update { id } => {
            provider_scope(ctx)?;
            let root = ctx.root()?;
            if let Some(id) = &id {
                if !get_mcp_workspace_status(&root, &ctx.targets)?
                    .servers
                    .iter()
                    .any(|s| s.name == *id)
                {
                    bail!("MCP server not configured: {id}");
                }
            }
            let results =
                ctx.for_targets("mcp.update", id.as_deref().unwrap_or("*"), |target| {
                    if id.as_ref().is_some_and(|id| {
                        get_mcp_workspace_status(&root, &[target])
                            .is_ok_and(|s| !s.servers.iter().any(|s| &s.name == id))
                    }) {
                        return Ok(Vec::new());
                    }
                    mcp_update(&root, id.as_deref(), &[target])
                })?;
            ctx.output(results)
        }
        McpSubcommands::Adopt { id } => {
            provider_scope(ctx)?;
            if ctx.targets.len() != 1 {
                bail!("Choose one source provider with --target for mcp adopt");
            }
            ctx.output(mcp_adopt(&ctx.root()?, id.as_deref(), ctx.targets[0])?)
        }
        McpSubcommands::Init => ctx.tui(crate::tui::app::ActiveTab::Mcp),
    }
}
fn provider_scope(ctx: &ContextOptions) -> anyhow::Result<()> {
    ctx.require_provider("This operation requires a provider scope (--home or --project)")?;
    Ok(())
}
