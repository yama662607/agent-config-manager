//! Plan each catalog item separately so failures remain per-resource on execution.
use super::*;

enum Update {
    Skip(&'static str),
    Local(PathBuf),
    Remote(String),
}

impl Update {
    fn plan(id: &str, force: bool) -> anyhow::Result<Self> {
        let meta = skill_metadata_entry(id)?;
        if meta.forked == Some(true) && !force {
            return Ok(Self::Skip("forked"));
        }
        Ok(match meta.source_url {
            None => Self::Skip("no-source"),
            Some(source) if source.starts_with("https://") => Self::Remote(source),
            Some(source) => Self::Local(expand_home(&source)),
        })
    }

    fn apply(self, id: &str) -> anyhow::Result<Value> {
        match self {
            Self::Skip(state) => return Ok(json!({"id":id,"state":state,"updated":false})),
            Self::Local(source) => import_skill(&source, Some(id), true)?,
            Self::Remote(source) => install_skill(&source, Some(id), true)?,
        };
        Ok(json!({"id":id,"updated":true}))
    }

    fn preview(self, ctx: &ContextOptions, id: &str) -> anyhow::Result<Value> {
        let show = |path: &Path| -> anyhow::Result<Value> {
            let placement = PlacementArgs {
                copy: true,
                link: false,
            };
            Ok(serde_json::to_value(preview_source(
                ctx, id, path, &placement, true, true,
            )?)?)
        };
        match self {
            Self::Skip(state) => Ok(json!({"id":id,"state":state,"skipped":true})),
            Self::Local(path) => show(&path),
            Self::Remote(source) => show(download_skill(&source, Some(id))?.directory.path()),
        }
    }
}

pub(super) fn update_catalog(
    ctx: &ContextOptions,
    id: Option<&str>,
    force: bool,
    preview: bool,
) -> anyhow::Result<()> {
    if let Some(id) = id {
        expect_catalog_skill(id)?;
    }
    let ids: Vec<_> = list_skills()?
        .into_iter()
        .map(|entry| entry.id)
        .filter(|key| id.is_none_or(|id| id == key))
        .collect();
    if preview {
        let results = ids
            .iter()
            .map(|id| Update::plan(id, force)?.preview(ctx, id))
            .collect::<anyhow::Result<Vec<_>>>()?;
        ctx.output(json!({"ok":true,"dryRun":true,"operation":"skill.update","results":results}))
    } else {
        ctx.output(crate::core::operations::collect_resources(
            "skill.update",
            &ids,
            |id| Update::plan(id, force)?.apply(id),
        )?)
    }
}

pub(super) enum Removal {
    Catalog,
    Provider { root: PathBuf, disable: bool },
}
impl Removal {
    pub fn plan(ctx: &ContextOptions, disable: bool) -> anyhow::Result<Self> {
        if disable {
            ctx.require_provider("Select a provider scope to disable skills")?;
        }
        if ctx.scope.catalog() {
            Ok(Self::Catalog)
        } else {
            Ok(Self::Provider {
                root: ctx.root()?,
                disable,
            })
        }
    }

    pub fn apply(self, ctx: &ContextOptions, id: &str) -> anyhow::Result<()> {
        match self {
            Self::Catalog => {
                if !remove_skill(id)? {
                    bail!(ErrorCode::NotFound.says(format!("Skill {id} not found in catalog")));
                }
                update_value(&get_skills_metadata_path(), |v| {
                    object_at(v, "skills")?.remove(id);
                    Ok(())
                })?;
            }
            Self::Provider { root, disable } => {
                let operation = if disable {
                    "skill.disable"
                } else {
                    "skill.remove"
                };
                ctx.for_targets(operation, id, |target| skill_remove(&root, id, &[target]))?;
                if disable {
                    return ctx.done(format!("Disabled skill {id}"));
                }
            }
        }
        ctx.done(format!("Removed skill {id}"))
    }

    pub fn preview(self, ctx: &ContextOptions, id: &str) -> anyhow::Result<()> {
        let changes=match self {
            Self::Catalog=>{
                expect_catalog_skill(id)?;
                vec![json!({
                    "target":"catalog", "path":get_catalog_skill_dir(id),
                    "action":"remove","metadataPath":get_skills_metadata_path(),
                })]
            }
            Self::Provider{root,..}=>ctx.targets.iter().map(|&target|{
                let destination=Destination::new(&root,target,id);
                let path=get_skill_path(&root,target,id);
                let action=if destination.registry() {"disable"}
                    else if fs::symlink_metadata(&path).is_ok_and(|m|m.file_type().is_symlink()) {"unlink"}
                    else {"remove"};
                json!({"target":target,"path":destination.path(),"action":action,"exists":path.exists()})
            }).collect(),
        };
        ctx.output(json!({
            "ok":true,"dryRun":true,"operation":"skill.remove","resource":id,"changes":changes,
        }))
    }
}
