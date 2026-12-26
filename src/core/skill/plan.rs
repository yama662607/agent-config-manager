use super::deployment::Changes;
use crate::core::placement::SkillPlacementMode;
use crate::paths::get_catalog_skills_dir;
use crate::types::TargetName;
use serde::Serialize;
use std::path::PathBuf;

#[derive(Serialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Action {
    Skip,
    Register,
    Copy,
    Link,
    Unchanged,
    Import,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectoryPlan {
    pub path: PathBuf,
    pub action: Action,
    pub changes: Changes,
    pub conflict: Option<&'static str>,
    pub blocked: bool,
    pub forced: bool,
    pub backup_required: bool,
    pub baseline_known: bool,
    pub baseline_will_be_recorded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_target: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registration: Option<Registration>,
}

#[derive(Serialize)]
pub(crate) struct Registration {
    path: PathBuf,
    action: Action,
    blocked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    directory: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'static str>,
}

impl Registration {
    pub fn preview(path: PathBuf, id: &str, directory: Option<PathBuf>) -> anyhow::Result<Self> {
        let dir = directory.clone().unwrap_or_else(get_catalog_skills_dir);
        let registered =
            crate::adapters::grok::is_skill_path_registered(&path, &dir.display().to_string())?;
        let disabled = crate::adapters::grok::is_skill_disabled(&path, id)?;
        Ok(Self {
            path,
            action: if registered && !disabled {
                Action::Unchanged
            } else {
                Action::Register
            },
            blocked: false,
            scope: directory.as_ref().map(|_| "directory-wide"),
            directory,
        })
    }
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Change {
    Directory(DirectoryPlan),
    Register(Registration),
    Skip {
        action: Action,
        reason: &'static str,
        blocked: bool,
    },
}

#[derive(Serialize)]
pub(crate) struct TargetPlan {
    pub skill: String,
    pub target: TargetName,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<SkillPlacementMode>,
    #[serde(flatten)]
    pub change: Change,
}

impl TargetPlan {
    pub fn blocked(&self) -> bool {
        matches!(&self.change,Change::Directory(d) if d.blocked)
    }
    pub fn action(&self) -> Action {
        match &self.change {
            Change::Directory(d) => d.action,
            Change::Register(r) => r.action,
            Change::Skip { .. } => Action::Skip,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SkillPlan {
    resource: &'static str,
    operation: &'static str,
    dry_run: bool,
    blocked: bool,
    pub targets: Vec<TargetPlan>,
}
impl SkillPlan {
    pub fn new(operation: &'static str, targets: Vec<TargetPlan>) -> Self {
        Self {
            resource: "skill",
            operation,
            dry_run: true,
            blocked: targets.iter().any(TargetPlan::blocked),
            targets,
        }
    }
}

/// Compute the same move again under the rename lock before changing files.
pub(crate) struct Rename {
    pub from: PathBuf,
    pub to: PathBuf,
    pub blocked: bool,
}

impl Rename {
    fn new(from: PathBuf, to: PathBuf) -> Self {
        let blocked = std::fs::symlink_metadata(&to).is_ok();
        Self { from, to, blocked }
    }

    pub fn catalog(old: &str, new: &str) -> Self {
        use crate::paths::get_catalog_skill_dir;
        Self::new(get_catalog_skill_dir(old), get_catalog_skill_dir(new))
    }

    pub fn provider(root: &std::path::Path, target: TargetName, old: &str, new: &str) -> Self {
        use crate::paths::get_skill_path;
        Self::new(
            get_skill_path(root, target, old),
            get_skill_path(root, target, new),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn skip_and_registration_have_distinct_preview_shapes() {
        let target = TargetName::Grok;
        let skip = TargetPlan {
            skill: "a".into(),
            target,
            mode: None,
            change: Change::Skip {
                action: Action::Skip,
                reason: "already current",
                blocked: false,
            },
        };
        let register = TargetPlan {
            skill: "b".into(),
            target,
            mode: Some(SkillPlacementMode::Copy),
            change: Change::Register(Registration {
                path: "config.toml".into(),
                action: Action::Register,
                blocked: false,
                directory: None,
                scope: None,
            }),
        };
        let plan = SkillPlan::new("update", vec![skip, register]);
        assert_eq!(
            serde_json::to_value(plan).unwrap(),
            json!({"resource":"skill","operation":"update","dryRun":true,"blocked":false,"targets":[
                {"skill":"a","target":"grok","action":"skip","reason":"already current","blocked":false},
                {"skill":"b","target":"grok","action":"register","path":"config.toml","mode":"copy","blocked":false}
            ]})
        );
    }
}
