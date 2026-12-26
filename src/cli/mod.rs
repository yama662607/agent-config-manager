mod args;
mod mcp;
mod plugin;
mod skill;
use crate::core::operations::{collect_targets, Envelope};
use crate::error::ErrorCode;
use crate::paths::*;
use crate::types::TargetName;
use anyhow::{bail, Context};
pub use args::*;
use serde::Serialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::IsTerminal;
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum ProviderScope {
    Default,
    Home,
    Project,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Scope {
    Provider(ProviderScope),
    Catalog(ProviderScope),
}

impl Scope {
    fn resolve(cli: &Cli) -> Self {
        // Global flags on different subcommand levels can coexist. Catalog
        // operations still need their original root for links and native state.
        let root = if cli.home {
            ProviderScope::Home
        } else if cli.project {
            ProviderScope::Project
        } else {
            ProviderScope::Default
        };
        if cli.catalog || matches!(cli.command, Some(Commands::Catalog(_))) {
            Self::Catalog(root)
        } else {
            Self::Provider(root)
        }
    }

    fn provider(self) -> ProviderScope {
        match self {
            Self::Provider(root) | Self::Catalog(root) => root,
        }
    }

    fn home(self) -> bool {
        self.provider() == ProviderScope::Home
    }

    fn catalog(self) -> bool {
        matches!(self, Self::Catalog(_))
    }
}

pub struct ContextOptions {
    scope: Scope,
    pub json: bool,
    pub targets: Vec<TargetName>,
    targets_explicit: bool,
    output_value: RefCell<Option<Value>>,
    outcomes: RefCell<Vec<Envelope>>,
}
impl ContextOptions {
    fn require_provider(&self, message: &'static str) -> anyhow::Result<()> {
        if self.scope.catalog() {
            bail!(message);
        }
        Ok(())
    }

    pub fn root(&self) -> anyhow::Result<PathBuf> {
        if self.scope.home() {
            Ok(home_dir())
        } else {
            discover_project(&std::env::current_dir()?)
        }
    }
    pub fn plugin_root(&self) -> anyhow::Result<PathBuf> {
        if self.scope.provider() == ProviderScope::Project {
            self.root()
        } else {
            Ok(home_dir())
        }
    }
    pub fn output(&self, value: impl Serialize) -> anyhow::Result<()> {
        let value = Envelope::output(serde_json::to_value(value)?, &self.outcomes.borrow())?;
        self.output_value.replace(Some(value));
        Ok(())
    }
    fn flush(&self) -> anyhow::Result<()> {
        let Some(value) = self.output_value.take() else {
            return Ok(());
        };
        if self.json {
            println!("{}", serde_json::to_string(&value)?);
        } else if let Some(message) = value.get("message").and_then(Value::as_str) {
            println!("{message}");
        } else {
            println!("{}", serde_json::to_string_pretty(&value)?);
        }
        Ok(())
    }
    pub fn for_targets<T: Serialize>(
        &self,
        operation: &str,
        resource: &str,
        action: impl FnMut(TargetName) -> anyhow::Result<T>,
    ) -> anyhow::Result<Vec<Value>> {
        let (report, values) = collect_targets(operation, resource, &self.targets, action)?;
        self.outcomes.borrow_mut().push(report);
        Ok(values)
    }
    pub fn completed_targets(&self, operation: &str, resource: &str) -> anyhow::Result<()> {
        self.for_targets(operation, resource, |_| Ok(json!({"completed":true})))?;
        Ok(())
    }
    pub fn done(&self, message: impl Into<String>) -> anyhow::Result<()> {
        self.output(Envelope::success(message))
    }
    pub fn tui(&self, tab: crate::tui::app::ActiveTab) -> anyhow::Result<()> {
        if self.json || !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
            bail!("Interactive setup requires a terminal. Use list, add, import, or install for automation.");
        }
        self.require_provider(
            "The TUI manages provider scopes; use --catalog list/add/import for catalog operations",
        )?;
        let config = read_acm_config()?;
        let targets = if !self.targets_explicit
            && crate::targets::configured_default_targets(&config)?.is_empty()
        {
            let registry = crate::targets::global_registry()?;
            registry
                .select(Some(&["all".into()]), &config)?
                .into_iter()
                .map(|instance| instance.target())
                .collect()
        } else {
            self.targets.clone()
        };
        crate::tui::app::run_tui_tab(&self.root()?, &targets, tab)
    }
}

/// Search values, not schema keys. Environment variable names are user data stored as keys.
fn contains_text(value: &Value, needle: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(needle);
    match value {
        Value::Null => false,
        Value::String(text) => has(text),
        Value::Array(values) => values.iter().any(|value| contains_text(value, needle)),
        Value::Object(fields) => fields.iter().any(|(key, value)| {
            contains_text(value, needle)
                || key == "env"
                    && value
                        .as_object()
                        .is_some_and(|variables| variables.keys().any(|name| has(name)))
        }),
        scalar => has(&scalar.to_string()),
    }
}

pub fn filtered(items: Vec<Value>, filters: &Filters, metadata: &Value) -> Vec<Value> {
    items
        .into_iter()
        .filter_map(|mut item| {
            let id = item
                .get("id")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let meta = metadata.get(&id).cloned().unwrap_or_else(|| json!({}));
            for (field, expected) in [
                ("category", &filters.category),
                ("agent", &filters.agent),
                ("plugin", &filters.plugin),
                ("sourceType", &filters.source_type),
                ("language", &filters.language),
                ("popularity", &filters.popularity),
            ] {
                if expected.as_ref().is_some_and(|expected| {
                    meta.get(field)
                        .or_else(|| item.get(field))
                        .and_then(Value::as_str)
                        != Some(expected)
                }) {
                    return None;
                }
            }
            if filters.pinned && meta.get("pinned").and_then(Value::as_bool) != Some(true) {
                return None;
            }
            if filters.deprecated && meta.get("deprecated").and_then(Value::as_bool) != Some(true) {
                return None;
            }
            if filters.search.as_ref().is_some_and(|search| {
                let needle = search.to_lowercase();
                !contains_text(&item, &needle) && !contains_text(&meta, &needle)
            }) {
                return None;
            }
            item["metadata"] = meta;
            Some(item)
        })
        .collect()
}

pub fn run_cli(cli: Cli) -> anyhow::Result<()> {
    let config = read_acm_config()?;
    let registry = crate::targets::global_registry()?;
    let auto_doctor_targets = cli.targets.is_none()
        && matches!(
            cli.command,
            Some(Commands::Doctor(_)) | Some(Commands::Validate(_))
        );
    let selected = if auto_doctor_targets {
        registry.all().iter().collect()
    } else {
        registry.select(cli.targets.as_deref(), &config)?
    };
    let mut targets: Vec<TargetName> = selected
        .into_iter()
        .map(|instance| instance.target())
        .collect();
    let scope = Scope::resolve(&cli);
    if matches!(
        scope,
        Scope::Provider(ProviderScope::Default | ProviderScope::Project)
    ) && matches!(
        cli.command,
        Some(Commands::Mcp(_)) | Some(Commands::Skill(_))
    ) {
        targets = crate::targets::one_per_provider(&targets);
    }
    let ctx = ContextOptions {
        scope,
        json: cli.json,
        targets,
        targets_explicit: cli.targets.is_some(),
        output_value: RefCell::new(None),
        outcomes: RefCell::new(Vec::new()),
    };
    if cli.verbose {
        let scope = if ctx.scope.catalog() {
            "catalog"
        } else if ctx.scope.home() {
            "home"
        } else if matches!(cli.command, Some(Commands::Plugin(_)))
            && ctx.scope.provider() != ProviderScope::Project
        {
            "home (native plugins)"
        } else {
            "project"
        };
        eprintln!(
            "ACM {} | scope={scope} | targets={} | catalog={}",
            env!("CARGO_PKG_VERSION"),
            ctx.targets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(","),
            get_catalog_dir().display()
        );
    }
    let result = match cli.command {
        None if ctx.json || !std::io::stdin().is_terminal() => status(&ctx, false),
        None | Some(Commands::Init) => ctx.tui(crate::tui::app::ActiveTab::Skills),
        Some(Commands::Status { verify }) => status(&ctx, verify),
        Some(Commands::Mcp(args)) => mcp::run(&ctx, args),
        Some(Commands::Skill(args)) => skill::run(&ctx, args),
        Some(Commands::Plugin(args)) => plugin::run(&ctx, args),
        Some(Commands::Catalog(args)) => match args.command {
            Some(CatalogCommands::Mcp(args)) => mcp::run(&ctx, args),
            Some(CatalogCommands::Skill(args)) => skill::run(&ctx, args),
            Some(CatalogCommands::Publish(args)) => ctx.output(crate::core::publish::publish(
                args.allowlist.as_deref(),
                args.to.as_deref(),
                args.commit,
                args.dry_run,
            )?),
            None => status(&ctx, false),
        },
        Some(Commands::Scan(args)) => ctx.output(crate::core::discovery::scan_import(
            &ctx.root()?,
            &ctx.targets,
            args.dry_run,
        )?),
        Some(Commands::Doctor(args)) => diagnostics(&ctx, args.fix, args.strict),
        Some(Commands::Validate(args)) => diagnostics(&ctx, false, args.strict),
    };
    match result {
        Ok(()) => ctx.flush(),
        Err(error) => {
            Err(
                Envelope::error_response(&error, ctx.output_value.take(), ctx.outcomes.take())
                    .into(),
            )
        }
    }
}

fn status(ctx: &ContextOptions, verify: bool) -> anyhow::Result<()> {
    if ctx.scope.catalog() {
        if verify {
            bail!("Native verification requires a provider scope");
        }
        return ctx.output(json!({"catalog": get_catalog_dir(), "mcps": crate::catalog::store::list_mcps()?, "skills": crate::catalog::store::list_skills()?, "plugins": crate::core::plugin::catalog_plugin_ids()?}));
    }
    let root = ctx.root()?;
    let mut value = json!({"projectRoot": root, "mcps": crate::core::mcp::get_mcp_workspace_status(&root, &ctx.targets)?, "skills": crate::core::skill::get_skill_workspace_status(&root, &ctx.targets)?, "plugins": crate::core::plugin::get_plugin_workspace_status(&ctx.plugin_root()?, &ctx.targets)?});
    if verify {
        value["verification"] = crate::core::plugin_verification::verify_plugins(
            &ctx.plugin_root()?,
            &[],
            &ctx.targets,
            false,
        )?;
    }
    ctx.output(value)
}
fn diagnostics(ctx: &ContextOptions, fix: bool, strict: bool) -> anyhow::Result<()> {
    let root = if ctx.scope.catalog() {
        get_catalog_dir()
    } else {
        ctx.root()?
    };
    let report = crate::core::doctor::run_doctor(
        root,
        fix,
        if ctx.scope.catalog() {
            &[]
        } else {
            &ctx.targets
        },
    )?;
    ctx.output(&report)?;
    if report.has_errors || (strict && report.has_warnings) {
        bail!(
            "Diagnostics found {}",
            if report.has_errors {
                "errors"
            } else {
                "warnings (--strict)"
            }
        );
    }
    Ok(())
}

pub fn metadata_block(path: &std::path::Path, key: &str) -> anyhow::Result<Value> {
    Ok(crate::storage::read_value(path)?
        .get(key)
        .cloned()
        .unwrap_or_else(|| json!({})))
}
pub fn expect_catalog_skill(id: &str) -> anyhow::Result<crate::types::SkillCatalogEntry> {
    crate::catalog::store::get_skill(id)?
        .with_context(|| ErrorCode::NotFound.says(format!("Skill {id} not found in catalog")))
}

#[cfg(test)]
mod scope_tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn scope_keeps_implicit_project_separate_from_explicit_project() {
        for (args, expected) in [
            (
                vec!["acm", "plugin", "list"],
                Scope::Provider(ProviderScope::Default),
            ),
            (
                vec!["acm", "--project", "plugin", "list"],
                Scope::Provider(ProviderScope::Project),
            ),
            (
                vec!["acm", "skill", "list", "--home"],
                Scope::Provider(ProviderScope::Home),
            ),
            (
                vec!["acm", "--catalog", "skill", "list"],
                Scope::Catalog(ProviderScope::Default),
            ),
            (
                vec!["acm", "--home", "catalog", "skill", "list"],
                Scope::Catalog(ProviderScope::Home),
            ),
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            assert_eq!(Scope::resolve(&cli), expected);
        }
    }
}
