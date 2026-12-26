use super::*;
use crate::catalog::metadata::update_skill_metadata;
use crate::catalog::store::*;
use crate::core::placement::SkillPlacementMode;
use crate::core::skill::plan::{Action, Change, Registration, TargetPlan};
use crate::core::skill::*;
use crate::core::skill_source::*;
use crate::error::ErrorCode;
use crate::storage::{object_at, update_value};
use crate::types::{IssueSeverity, ResourceSource};
use std::fs;
use std::path::Path;

const LINK_REQUIRES_SKILL: &str = concat!(
    "--link with --no-register requires a SKILL.md path; ",
    "use --copy for a standalone Markdown file"
);

fn mode(args: &PlacementArgs) -> Option<SkillPlacementMode> {
    if args.copy {
        Some(SkillPlacementMode::Copy)
    } else if args.link {
        Some(SkillPlacementMode::Link)
    } else {
        None
    }
}
fn deploy(ctx: &ContextOptions, id: &str, args: &PlacementArgs, force: bool) -> anyhow::Result<()> {
    if !ctx.scope.catalog() {
        let root = ctx.root()?;
        ctx.for_targets("skill.add", id, |target| {
            skill_add_with_options(&root, id, &[target], mode(args), force)
        })?;
    }
    Ok(())
}
fn descriptions(
    id: &str,
    display_name: Option<String>,
    description: Option<String>,
) -> anyhow::Result<()> {
    if display_name.is_some() || description.is_some() {
        update_skill_metadata(id, |meta| {
            meta.display_name = display_name.or(meta.display_name.take());
            meta.description = description.or(meta.description.take());
            Ok(())
        })?;
    }
    Ok(())
}

pub fn run(ctx: &ContextOptions, args: SkillArgs) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    if args.command.is_none()
        && !args.dry_run
        && !ctx.scope.catalog()
        && !ctx.json
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        return ctx.tui(crate::tui::app::ActiveTab::Skills);
    }
    let command = args.command.unwrap_or(SkillSubcommands::List {
        all: false,
        filter: Filters::default(),
    });
    if args.dry_run {
        return preview(ctx, &command);
    }
    match command {
        SkillSubcommands::List { all, filter } => run_list(ctx, all, filter),
        SkillSubcommands::Show { id } => run_show(ctx, id),
        SkillSubcommands::Add {
            id,
            file,
            display_name,
            description,
            no_register,
            register: _,
            force,
            placement,
        } => run_add(
            ctx,
            id,
            file,
            no_register,
            force,
            placement,
            Labels {
                display_name,
                description,
            },
        ),
        SkillSubcommands::Import {
            path,
            no_catalog,
            id,
            force,
            display_name,
            description,
            placement,
        } => run_import(
            ctx,
            path,
            no_catalog,
            id,
            force,
            placement,
            Labels {
                display_name,
                description,
            },
        ),
        SkillSubcommands::Install {
            source,
            no_catalog,
            name,
            force,
            placement,
        } => run_install(ctx, source, no_catalog, name, force, placement),
        SkillSubcommands::Search { query } => ctx.output(search_skills(&query)?),
        SkillSubcommands::Update {
            id,
            force,
            placement,
        } => run_update(ctx, id, force, placement),
        SkillSubcommands::Link {
            path,
            id,
            distribute,
            validate,
        } => run_link(ctx, path, id, distribute, validate),
        SkillSubcommands::Unlink { id } => run_unlink(ctx, id),
        SkillSubcommands::Rename {
            old_name,
            new_name,
            source,
        } => run_rename(ctx, old_name, new_name, source),
        SkillSubcommands::Remove { id } => run_remove(ctx, id),
        SkillSubcommands::Enable { id } => run_enable(ctx, id),
        SkillSubcommands::Disable { id } => run_disable(ctx, id),
        SkillSubcommands::Validate { path } => run_validate(ctx, path),
        SkillSubcommands::Meta(args) => run_meta(ctx, args),
        SkillSubcommands::Outdated { id, all } => ctx.output(skill_outdated(id.as_deref(), all)?),
        SkillSubcommands::Backups { id } => run_backups(ctx, id),
        SkillSubcommands::Restore {
            id,
            backup_id,
            force,
        } => run_restore(ctx, id, backup_id, force),
        SkillSubcommands::Init => ctx.tui(crate::tui::app::ActiveTab::Skills),
    }
}

struct Labels {
    display_name: Option<String>,
    description: Option<String>,
}

fn run_list(ctx: &ContextOptions, all: bool, filter: Filters) -> anyhow::Result<()> {
    let values = if ctx.scope.catalog() {
        list_skills()?
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?
    } else {
        get_skill_workspace_status(ctx.root()?, &ctx.targets)?
            .skills
            .into_iter()
            .filter(|s| all || s.enabled || s.source != ResourceSource::Catalog)
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?
    };
    let skills = filtered(
        values,
        &filter,
        &metadata_block(&get_skills_metadata_path(), "skills")?,
    );
    if ctx.scope.catalog() {
        ctx.output(skills)
    } else {
        ctx.output(json!({
            "projectRoot": ctx.root()?,
            "totalCount": skills.len(),
            "enabledCount": skills.iter().filter(|s| s["enabled"] == true).count(),
            "skills": skills,
        }))
    }
}

fn run_show(ctx: &ContextOptions, id: String) -> anyhow::Result<()> {
    if ctx.scope.catalog() {
        let (entry, content) = get_skill_with_content(&id)?
            .context(ErrorCode::NotFound.says("Skill not found in catalog"))?;
        ctx.output(json!({"skill": entry, "content": content, "metadata": skill_metadata(&id)?}))
    } else {
        let root = ctx.root()?;
        let status = get_skill_workspace_status(&root, &ctx.targets)?
            .skills
            .into_iter()
            .find(|s| s.name == id)
            .context(ErrorCode::NotFound.says("Skill not found"))?;
        let file = ctx
            .targets
            .iter()
            .map(|&t| get_skill_path(&root, t, &id).join("SKILL.md"))
            .find(|p| p.is_file())
            .unwrap_or_else(|| get_catalog_skill_dir(&id).join("SKILL.md"));
        ctx.output(json!({"skill": status, "content": fs::read_to_string(file)?}))
    }
}

fn run_add(
    ctx: &ContextOptions,
    id: String,
    file: Option<PathBuf>,
    no_register: bool,
    force: bool,
    placement: PlacementArgs,
    labels: Labels,
) -> anyhow::Result<()> {
    crate::core::validate::validate_skill_name(&id)?;
    if let Some(file) = file {
        if no_register && !ctx.scope.catalog() {
            if file.file_name().is_some_and(|name| name == "SKILL.md") {
                deploy_directory(
                    ctx,
                    &id,
                    file.canonicalize()?.parent().unwrap(),
                    mode(&placement).unwrap_or(SkillPlacementMode::Copy),
                    force,
                )?;
                return ctx.done(format!("Added skill {id} to providers"));
            }
            if placement.link {
                bail!(LINK_REQUIRES_SKILL);
            }
            let content = fs::read_to_string(&file)?;
            let temp = tempfile::tempdir()?;
            fs::write(temp.path().join("SKILL.md"), content)?;
            deploy_directory(ctx, &id, temp.path(), SkillPlacementMode::Copy, force)?;
            return ctx.done(format!("Added skill {id} to providers"));
        }
        if file.file_name().is_some_and(|n| n == "SKILL.md") {
            import_skill(file.parent().unwrap_or(Path::new(".")), Some(&id), false)?;
        } else {
            if get_skill(&id)?.is_some() {
                bail!("Skill {id} already exists; use import --force to replace it");
            }
            add_skill(&id, &fs::read_to_string(file)?)?;
        }
    }
    expect_catalog_skill(&id)?;
    descriptions(&id, labels.display_name, labels.description)?;
    deploy(ctx, &id, &placement, force)?;
    ctx.done(format!("Added skill {id}"))
}

fn run_import(
    ctx: &ContextOptions,
    path: PathBuf,
    no_catalog: bool,
    id: Option<String>,
    force: bool,
    placement: PlacementArgs,
    labels: Labels,
) -> anyhow::Result<()> {
    if no_catalog {
        ctx.require_provider("--no-catalog conflicts with catalog scope")?;
        let source = path.canonicalize()?;
        let source = if source.is_file() {
            source.parent().unwrap().to_path_buf()
        } else {
            source
        };
        let id = id.unwrap_or_else(|| source.file_name().unwrap().to_string_lossy().into_owned());
        deploy_directory(
            ctx,
            &id,
            &source,
            mode(&placement).unwrap_or(SkillPlacementMode::Copy),
            force,
        )?;
        return ctx.done(format!("Imported skill {id} into providers"));
    }
    let id = import_skill(&path, id.as_deref(), force)?;
    descriptions(&id, labels.display_name, labels.description)?;
    deploy(ctx, &id, &placement, force)?;
    ctx.done(format!("Imported skill {id}"))
}

fn run_install(
    ctx: &ContextOptions,
    source: String,
    no_catalog: bool,
    name: Option<String>,
    force: bool,
    placement: PlacementArgs,
) -> anyhow::Result<()> {
    if no_catalog {
        if ctx.scope.catalog() || placement.link {
            bail!("--no-catalog requires provider scope and copy placement");
        }
        let downloaded = download_skill(&source, name.as_deref())?;
        deploy_directory(
            ctx,
            &downloaded.id,
            downloaded.directory.path(),
            SkillPlacementMode::Copy,
            force,
        )?;
        return ctx.done(format!("Installed skill {} into providers", downloaded.id));
    }
    let id = install_skill(&source, name.as_deref(), force)?;
    deploy(ctx, &id, &placement, force)?;
    ctx.done(format!("Installed skill {id}"))
}

fn run_update(
    ctx: &ContextOptions,
    id: Option<String>,
    force: bool,
    placement: PlacementArgs,
) -> anyhow::Result<()> {
    if let Some(id) = &id {
        expect_catalog_skill(id)?;
    }
    if ctx.scope.catalog() {
        let ids: Vec<_> = list_skills()?
            .into_iter()
            .filter(|entry| id.as_ref().is_none_or(|id| *id == entry.id))
            .map(|entry| entry.id)
            .collect();
        ctx.output(crate::core::operations::collect_resources(
            "skill.update",
            &ids,
            |id| {
                let meta = skill_metadata_entry(id)?;
                if meta.forked == Some(true) && !force {
                    return Ok(json!({"id":id,"state":"forked","updated":false}));
                }
                let Some(source) = meta.source_url.as_deref() else {
                    return Ok(json!({"id":id,"state":"no-source","updated":false}));
                };
                if source.starts_with("https://") {
                    install_skill(source, Some(id), true)?;
                } else {
                    import_skill(&expand_home(source), Some(id), true)?;
                }
                Ok(json!({"id":id,"updated":true}))
            },
        )?)
    } else {
        let root = ctx.root()?;
        let results = ctx.for_targets("skill.update", id.as_deref().unwrap_or("*"), |target| {
            skill_update_with_placement(&root, id.as_deref(), &[target], force, mode(&placement))
        })?;
        ctx.output(results)
    }
}

fn run_link(
    ctx: &ContextOptions,
    path: PathBuf,
    id: Option<String>,
    distribute: bool,
    validate: bool,
) -> anyhow::Result<()> {
    if ctx.scope.catalog() && distribute {
        bail!("--distribute requires a provider scope; omit --catalog");
    }
    if validate {
        ensure_valid(&path)?;
    }
    crate::catalog::metadata::load_skills_metadata()?;
    let id = skill_link(&path, id.as_deref(), None, ctx.scope.home())?;
    update_skill_metadata(&id, |meta| {
        meta.source_url = Some(format_home_path(&path.canonicalize()?));
        meta.source_kind = Some("local".into());
        Ok(())
    })?;
    if distribute {
        let root = ctx.root()?;
        ctx.for_targets("skill.link", &id, |target| {
            skill_add(&root, &id, &[target], None)
        })?;
    }
    ctx.done(format!("Linked skill {id}"))
}

fn run_unlink(ctx: &ContextOptions, id: String) -> anyhow::Result<()> {
    skill_unlink(&id)?;
    ctx.done(format!("Unlinked skill {id}"))
}

fn run_rename(
    ctx: &ContextOptions,
    old_name: String,
    new_name: String,
    source: Option<PathBuf>,
) -> anyhow::Result<()> {
    let root = if ctx.scope.catalog() {
        home_dir()
    } else {
        ctx.root()?
    };
    skill_rename(
        &root,
        &old_name,
        &new_name,
        source.as_ref(),
        if ctx.scope.catalog() {
            &[]
        } else {
            &ctx.targets
        },
    )?;
    ctx.done(format!("Renamed {old_name} to {new_name}"))
}

fn run_remove(ctx: &ContextOptions, id: String) -> anyhow::Result<()> {
    if ctx.scope.catalog() {
        if !remove_skill(&id)? {
            bail!(ErrorCode::NotFound.says(format!("Skill {id} not found in catalog")));
        }
        update_value(&get_skills_metadata_path(), |v| {
            object_at(v, "skills")?.remove(&id);
            Ok(())
        })?;
    } else {
        let root = ctx.root()?;
        ctx.for_targets("skill.remove", &id, |target| {
            skill_remove(&root, &id, &[target])
        })?;
    }
    ctx.done(format!("Removed skill {id}"))
}

fn run_enable(ctx: &ContextOptions, id: String) -> anyhow::Result<()> {
    ctx.require_provider("Select a provider scope to enable skills")?;
    let root = ctx.root()?;
    ctx.for_targets("skill.enable", &id, |target| {
        skill_add(&root, &id, &[target], None)
    })?;
    ctx.done(format!("Enabled skill {id}"))
}

fn run_disable(ctx: &ContextOptions, id: String) -> anyhow::Result<()> {
    ctx.require_provider("Select a provider scope to disable skills")?;
    let root = ctx.root()?;
    ctx.for_targets("skill.disable", &id, |target| {
        skill_remove(&root, &id, &[target])
    })?;
    ctx.done(format!("Disabled skill {id}"))
}

fn run_validate(ctx: &ContextOptions, path: PathBuf) -> anyhow::Result<()> {
    let issues = crate::core::validate::validate_skill_directory(path)?;
    if issues.is_empty() && !ctx.json {
        ctx.done("SKILL.md is valid")?;
    } else {
        ctx.output(&issues)?;
    }
    if issues.iter().any(|i| i.severity == IssueSeverity::Error) {
        bail!("Skill validation failed");
    }
    Ok(())
}

fn run_meta(ctx: &ContextOptions, args: MetadataArgs) -> anyhow::Result<()> {
    expect_catalog_skill(&args.id)?;
    if !args.pin
        && !args.unpin
        && !args.deprecated
        && !args.no_deprecated
        && !args.forked
        && !args.no_forked
        && args.tags.is_none()
        && args.category.is_none()
        && args.source.is_none()
        && args.source_ref.is_none()
    {
        return ctx.output(skill_metadata(&args.id)?);
    }
    update_skill_metadata(&args.id, |meta| {
        for (field, on, off) in [
            (&mut meta.pinned, args.pin, args.unpin),
            (&mut meta.deprecated, args.deprecated, args.no_deprecated),
            (&mut meta.forked, args.forked, args.no_forked),
        ] {
            if on || off {
                *field = Some(on);
            }
        }
        if let Some(tags) = args.tags {
            let tags = tags.split(',').map(str::trim).filter(|s| !s.is_empty());
            meta.tags = Some(tags.map(str::to_owned).collect());
        }
        for (field, value) in [
            (&mut meta.category, args.category),
            (&mut meta.source_url, args.source),
            (&mut meta.source_ref, args.source_ref),
        ] {
            if value.is_some() {
                *field = value;
            }
        }
        Ok(())
    })?;
    ctx.output(skill_metadata(&args.id)?)
}

fn run_backups(ctx: &ContextOptions, id: String) -> anyhow::Result<()> {
    ctx.require_provider("Recovery copies belong to a provider scope")?;
    ctx.output(list_skill_backups(&ctx.root()?, &id, &ctx.targets)?)
}

fn run_restore(
    ctx: &ContextOptions,
    id: String,
    backup_id: String,
    force: bool,
) -> anyhow::Result<()> {
    if ctx.scope.catalog() || ctx.targets.len() != 1 {
        bail!("Restore requires a provider scope and exactly one --target");
    }
    let root = ctx.root()?;
    let result = ctx.for_targets("skill.restore", &id, |target| {
        restore_skill_backup(&root, &id, &backup_id, target, force, false)
    })?;
    ctx.output(result)
}

fn ensure_valid(path: &Path) -> anyhow::Result<()> {
    let errors: Vec<_> = crate::core::validate::validate_skill_directory(path)?
        .into_iter()
        .filter(|i| i.severity == IssueSeverity::Error)
        .map(|i| i.message)
        .collect();
    if !errors.is_empty() {
        bail!("{}", errors.join("; "));
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(untagged)]
enum ImportTarget {
    Provider(TargetPlan),
    Catalog {
        target: &'static str,
        skill: String,
        path: PathBuf,
        action: Action,
        blocked: bool,
        changes: Value,
        #[serde(skip_serializing_if = "Option::is_none")]
        conflict: Option<&'static str>,
    },
}
impl ImportTarget {
    // The existing dry-run contract treats the literal target "catalog" as the
    // catalog row, even when that name is also used as a profile ID.
    fn is_catalog_row(&self) -> bool {
        match self {
            Self::Provider(plan) => plan.target.as_str() == "catalog",
            Self::Catalog { .. } => true,
        }
    }

    fn block_catalog_replacement(&mut self) {
        if !self.is_catalog_row() {
            return;
        }
        let (blocked, conflict) = match self {
            Self::Catalog {
                blocked, conflict, ..
            } => (blocked, conflict),
            Self::Provider(TargetPlan {
                change: Change::Directory(d),
                ..
            }) => (&mut d.blocked, &mut d.conflict),
            _ => return,
        };
        *blocked = true;
        *conflict = Some("Catalog skill exists; use skill import --force to replace it");
    }

    fn blocked(&self) -> bool {
        match self {
            Self::Provider(p) => p.blocked(),
            Self::Catalog { blocked, .. } => *blocked,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ImportPlan {
    ok: bool,
    dry_run: bool,
    operation: &'static str,
    blocked: bool,
    targets: Vec<ImportTarget>,
}

fn preview_source(
    ctx: &ContextOptions,
    id: &str,
    source: &Path,
    placement: &PlacementArgs,
    force: bool,
    register: bool,
) -> anyhow::Result<ImportPlan> {
    crate::core::validate::validate_skill_name(id)?;
    if !source.join("SKILL.md").is_file() {
        bail!("No SKILL.md in {}", source.display());
    }
    let mut targets = Vec::new();
    if !ctx.scope.catalog() {
        let root = ctx.root()?;
        let placement_mode = mode(placement).unwrap_or_else(|| {
            if register {
                crate::core::placement::default_placement_mode(&root)
            } else {
                SkillPlacementMode::Copy
            }
        });
        for &target in &ctx.targets {
            let change = if target.spec().uses_config_skill_registry && register {
                Change::Register(Registration::preview(
                    &root,
                    target,
                    id,
                    Some(get_catalog_skills_dir()),
                )?)
            } else {
                let registration = target
                    .spec()
                    .uses_config_skill_registry
                    .then(|| {
                        Registration::preview(
                            &root,
                            target,
                            id,
                            Some(get_agent_skills_dir(&root, target)),
                        )
                    })
                    .transpose()?;
                let mut plan = crate::core::skill::deployment::plan_placement(
                    &root,
                    target,
                    id,
                    source,
                    placement_mode,
                    force,
                )?;
                if placement_mode == SkillPlacementMode::Link {
                    let link_source = if register {
                        get_catalog_skill_dir(id)
                    } else {
                        source.to_path_buf()
                    };
                    plan.link_target =
                        Some(crate::core::placement::stable_link_target(&link_source, id));
                }
                if !register
                    && !force
                    && fs::symlink_metadata(get_skill_path(&root, target, id)).is_ok()
                {
                    plan.blocked = true;
                    plan.conflict =
                        Some("Skill already exists for this provider; use --force to replace it");
                }
                plan.registration = registration;
                Change::Directory(plan)
            };
            targets.push(ImportTarget::Provider(TargetPlan {
                skill: id.into(),
                target,
                mode: None,
                change,
            }));
        }
    }
    if register {
        let destination = get_catalog_skill_dir(id);
        let same = destination.canonicalize().ok() == source.canonicalize().ok();
        targets.push(ImportTarget::Catalog {
            target: "catalog",
            skill: id.into(),
            action: if same {
                Action::Unchanged
            } else {
                Action::Import
            },
            blocked: fs::symlink_metadata(&destination).is_ok() && !same && !force,
            changes: crate::core::payload::directory_changes(Some(&destination), Some(source))?,
            path: destination,
            conflict: None,
        });
    }
    let blocked = targets.iter().any(ImportTarget::blocked);
    Ok(ImportPlan {
        ok: true,
        dry_run: true,
        operation: "skill.import",
        blocked,
        targets,
    })
}

const DRY_RUN_HELP: &str = concat!(
    "--dry-run supports skill add/import/install/update/enable/disable/",
    "remove/link/unlink/rename/restore"
);

fn preview(ctx: &ContextOptions, command: &SkillSubcommands) -> anyhow::Result<()> {
    match command {
        SkillSubcommands::Update {
            id,
            force,
            placement,
        } if !ctx.scope.catalog() => ctx.output(plan_skill_update(
            &ctx.root()?,
            id.as_deref(),
            &ctx.targets,
            *force,
            mode(placement),
        )?),
        SkillSubcommands::Add {
            id,
            file: None,
            force,
            placement,
            ..
        } if !ctx.scope.catalog() => ctx.output(plan_skill_add(
            &ctx.root()?,
            id,
            &ctx.targets,
            mode(placement),
            *force,
        )?),
        SkillSubcommands::Enable { id } if !ctx.scope.catalog() => {
            ctx.output(plan_skill_add(&ctx.root()?, id, &ctx.targets, None, false)?)
        }
        SkillSubcommands::Add {
            id,
            file: Some(file),
            no_register,
            force,
            placement,
            ..
        } => preview_add(ctx, id, file, *no_register, *force, placement),
        SkillSubcommands::Import {
            path,
            id,
            force,
            no_catalog,
            placement,
            ..
        } => preview_import(ctx, path, id, *force, *no_catalog, placement),
        SkillSubcommands::Install {
            source,
            name,
            force,
            no_catalog,
            placement,
        } => {
            if *no_catalog && (ctx.scope.catalog() || placement.link) {
                bail!("--no-catalog requires provider scope and copy placement");
            }
            let skill = download_skill(source, name.as_deref())?;
            ctx.output(preview_source(
                ctx,
                &skill.id,
                skill.directory.path(),
                placement,
                *force,
                !no_catalog,
            )?)
        }
        SkillSubcommands::Update { id, force, .. } => preview_update(ctx, id, *force),
        SkillSubcommands::Restore {
            id,
            backup_id,
            force,
        } => {
            if ctx.scope.catalog() || ctx.targets.len() != 1 {
                bail!("Restore requires a provider scope and exactly one --target");
            }
            ctx.output(restore_skill_backup(
                &ctx.root()?,
                id,
                backup_id,
                ctx.targets[0],
                *force,
                true,
            )?)
        }
        SkillSubcommands::Remove { id } | SkillSubcommands::Disable { id } => {
            preview_remove(ctx, id, matches!(command, SkillSubcommands::Disable { .. }))
        }
        SkillSubcommands::Link {
            path,
            id,
            distribute,
            validate,
        } => preview_link(ctx, path, id, *distribute, *validate),
        SkillSubcommands::Unlink { id } => {
            let path = get_catalog_skill_dir(id);
            if !fs::symlink_metadata(&path)?.file_type().is_symlink() {
                bail!("Skill is not a development link");
            }
            ctx.output(json!({"ok":true,"dryRun":true,"operation":"skill.unlink","path":path}))
        }
        SkillSubcommands::Rename {
            old_name,
            new_name,
            source,
        } => preview_rename(ctx, old_name, new_name, source),
        SkillSubcommands::Add { id, .. } => {
            expect_catalog_skill(id)?;
            ctx.output(json!({
                "ok": true,
                "dryRun": true,
                "operation": "skill.add",
                "resource": id,
                "path": get_skills_metadata_path(),
            }))
        }
        _ => bail!(DRY_RUN_HELP),
    }
}

fn preview_add(
    ctx: &ContextOptions,
    id: &str,
    file: &Path,
    no_register: bool,
    force: bool,
    placement: &PlacementArgs,
) -> anyhow::Result<()> {
    if no_register
        && !ctx.scope.catalog()
        && placement.link
        && file.file_name().is_none_or(|name| name != "SKILL.md")
    {
        bail!(LINK_REQUIRES_SKILL);
    }
    let temporary = tempfile::tempdir()?;
    let source = if file.file_name().is_some_and(|name| name == "SKILL.md") {
        file.canonicalize()?
            .parent()
            .context("Missing skill parent")?
            .to_path_buf()
    } else {
        fs::write(temporary.path().join("SKILL.md"), fs::read(file)?)?;
        temporary.path().to_path_buf()
    };
    let register = ctx.scope.catalog() || !no_register;
    let mut plan = preview_source(ctx, id, &source, placement, force, register)?;
    // Add's force flag protects provider replacements; existing catalog entries are
    // replaced with the dedicated import --force operation.
    if register
        && fs::symlink_metadata(get_catalog_skill_dir(id)).is_ok()
        && get_catalog_skill_dir(id).canonicalize().ok() != source.canonicalize().ok()
    {
        for item in &mut plan.targets {
            item.block_catalog_replacement();
        }
        plan.blocked = true;
    }
    ctx.output(plan)
}

fn preview_import(
    ctx: &ContextOptions,
    path: &Path,
    id: &Option<String>,
    force: bool,
    no_catalog: bool,
    placement: &PlacementArgs,
) -> anyhow::Result<()> {
    if ctx.scope.catalog() && no_catalog {
        bail!("--no-catalog conflicts with catalog scope");
    }
    let source = path.canonicalize()?;
    let source = if source.is_file() {
        source
            .parent()
            .context("Missing skill parent")?
            .to_path_buf()
    } else {
        source
    };
    let id = id
        .clone()
        .unwrap_or_else(|| source.file_name().unwrap().to_string_lossy().into_owned());
    ctx.output(preview_source(
        ctx,
        &id,
        &source,
        placement,
        force,
        !no_catalog,
    )?)
}

fn preview_update(ctx: &ContextOptions, id: &Option<String>, force: bool) -> anyhow::Result<()> {
    let mut results = Vec::new();
    if let Some(id) = id {
        expect_catalog_skill(id)?;
    }
    for entry in list_skills()? {
        if id.as_ref().is_some_and(|id| *id != entry.id) {
            continue;
        }
        let meta = skill_metadata_entry(&entry.id)?;
        if meta.forked == Some(true) && !force {
            results.push(json!({"id":entry.id,"state":"forked","skipped":true}));
            continue;
        }
        let Some(source) = meta.source_url.as_deref() else {
            results.push(json!({"id":entry.id,"state":"no-source","skipped":true}));
            continue;
        };
        if source.starts_with("https://") {
            let downloaded = download_skill(source, Some(&entry.id))?;
            results.push(serde_json::to_value(preview_source(
                ctx,
                &entry.id,
                downloaded.directory.path(),
                &PlacementArgs {
                    copy: true,
                    link: false,
                },
                true,
                true,
            )?)?);
        } else {
            results.push(serde_json::to_value(preview_source(
                ctx,
                &entry.id,
                &expand_home(source),
                &PlacementArgs {
                    copy: true,
                    link: false,
                },
                true,
                true,
            )?)?);
        }
    }
    ctx.output(json!({"ok":true,"dryRun":true,"operation":"skill.update","results":results}))
}

fn preview_remove(ctx: &ContextOptions, id: &str, disable: bool) -> anyhow::Result<()> {
    if ctx.scope.catalog() && disable {
        bail!("Select a provider scope to disable skills");
    }
    let mut changes = Vec::new();
    if ctx.scope.catalog() {
        expect_catalog_skill(id)?;
        changes.push(json!({
            "target": "catalog",
            "path": get_catalog_skill_dir(id),
            "action": "remove",
            "metadataPath": get_skills_metadata_path(),
        }));
    } else {
        let root = ctx.root()?;
        for &target in &ctx.targets {
            let path = get_skill_path(&root, target, id);
            let uses_registry = target.spec().uses_config_skill_registry;
            let action = if uses_registry {
                "disable"
            } else if fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
                "unlink"
            } else {
                "remove"
            };
            let destination = if uses_registry {
                get_agent_mcp_config_path(&root, target)
            } else {
                path.clone()
            };
            changes.push(json!({
                "target": target,
                "path": destination,
                "action": action,
                "exists": path.exists(),
            }));
        }
    }
    ctx.output(json!({
        "ok": true,
        "dryRun": true,
        "operation": "skill.remove",
        "resource": id,
        "changes": changes,
    }))
}

fn preview_link(
    ctx: &ContextOptions,
    path: &Path,
    id: &Option<String>,
    distribute: bool,
    validate: bool,
) -> anyhow::Result<()> {
    if ctx.scope.catalog() && distribute {
        bail!("--distribute requires a provider scope");
    }
    if validate {
        ensure_valid(path)?;
    }
    let source = path.canonicalize()?;
    let id = id
        .clone()
        .unwrap_or_else(|| source.file_name().unwrap().to_string_lossy().into_owned());
    crate::core::validate::validate_skill_name(&id)?;
    if !source.join("SKILL.md").is_file() {
        bail!("No SKILL.md in source");
    }
    let destination = get_catalog_skill_dir(&id);
    let same = destination.canonicalize().ok() == Some(source.clone());
    let existing_real =
        fs::symlink_metadata(&destination).is_ok_and(|m| !m.file_type().is_symlink());
    let blocked = (!same && existing_real) || source.starts_with(&destination);
    let mut value = json!({
        "ok": true,
        "dryRun": true,
        "operation": "skill.link",
        "source": source,
        "linkTarget": source,
        "path": destination,
        "blocked": blocked,
    });
    if distribute {
        let mut distribution = preview_source(
            ctx,
            &id,
            &source,
            &PlacementArgs {
                copy: false,
                link: false,
            },
            false,
            true,
        )?;
        distribution.targets.retain(|plan| !plan.is_catalog_row());
        distribution.operation = "skill.add";
        distribution.blocked = distribution.targets.iter().any(ImportTarget::blocked);
        value["blocked"] = json!(blocked || distribution.blocked);
        value["distribution"] = serde_json::to_value(distribution)?;
    }
    ctx.output(value)
}

fn preview_rename(
    ctx: &ContextOptions,
    old_name: &str,
    new_name: &str,
    source: &Option<PathBuf>,
) -> anyhow::Result<()> {
    crate::core::validate::validate_skill_name(new_name)?;
    expect_catalog_skill(old_name)?;
    let mut changes = vec![json!({
        "target": "catalog",
        "from": get_catalog_skill_dir(old_name),
        "to": get_catalog_skill_dir(new_name),
        "blocked": fs::symlink_metadata(get_catalog_skill_dir(new_name)).is_ok(),
        "newSource": source,
    })];
    if !ctx.scope.catalog() {
        let root = ctx.root()?;
        for &target in &ctx.targets {
            let destination = get_skill_path(&root, target, new_name);
            changes.push(json!({
                "target": target,
                "from": get_skill_path(&root,target,old_name),
                "to": destination,
                "blocked": fs::symlink_metadata(destination).is_ok(),
            }));
        }
    }
    ctx.output(json!({
        "ok": true,
        "dryRun": true,
        "operation": "skill.rename",
        "blocked": changes.iter().any(|value|value["blocked"]==true),
        "changes": changes,
    }))
}

fn deploy_directory(
    ctx: &ContextOptions,
    id: &str,
    source: &Path,
    mode: SkillPlacementMode,
    force: bool,
) -> anyhow::Result<()> {
    crate::core::validate::validate_skill_name(id)?;
    let root = ctx.root()?;
    for &target in &ctx.targets {
        if !force && fs::symlink_metadata(get_skill_path(&root, target, id)).is_ok() {
            bail!("Skill {id} already exists for {target}; use --force to replace it");
        }
    }
    ctx.for_targets("skill.deploy", id, |target| {
        crate::core::placement::copy_skill_dir_to_config_with_options(
            &root, target, id, source, mode, force,
        )?;
        if target.spec().uses_config_skill_registry {
            let config = get_agent_mcp_config_path(&root, target);
            crate::adapters::grok::register_skill_path(
                &config,
                &get_agent_skills_dir(&root, target).display().to_string(),
            )?;
            crate::adapters::grok::set_skill_disabled(&config, id, false)?;
        }
        Ok(())
    })?;
    Ok(())
}
