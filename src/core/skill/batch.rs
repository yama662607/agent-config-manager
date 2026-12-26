//! Skill review and execution shared by single and multi-skill operations.
use super::deployment::tracked::{Action, Receipt, Review};
use super::destination::{registry_path, Strategy};
use crate::adapters::grok::is_skill_path_registered;
use crate::paths::get_catalog_skills_dir;
use crate::types::{SkillStatus, TargetName};
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) fn eligible(skill: &crate::types::SkillStatus, t: TargetName, action: Action) -> bool {
    match action {
        Action::Add => !skill.targets.contains(&t),
        Action::Remove => skill.targets.contains(&t),
        Action::Update => matches!(
            skill.placement.get(&t),
            Some(crate::types::SkillPlacementState::CopyStale)
        ),
    }
}
// Initial Grok registration exposes the entire catalog, including unmarked skills.
pub(crate) fn check_registry(
    root: &Path,
    marked: &BTreeSet<String>,
    target: TargetName,
) -> anyhow::Result<()> {
    let Some(config) = registry_path(root, target) else {
        return Ok(());
    };
    let catalog = get_catalog_skills_dir();
    if !is_skill_path_registered(config, &catalog.display().to_string())? {
        // Grok scans the directory, even if a skill is absent from the catalog index.
        for entry in std::fs::read_dir(catalog)? {
            let entry = entry?;
            if entry.path().join("SKILL.md").try_exists()?
                && !marked.contains(entry.file_name().to_string_lossy().as_ref())
            {
                anyhow::bail!("初回登録でカタログ全体が有効になるため、部分配布できません。");
            }
        }
    }
    Ok(())
}

pub(crate) fn prepare(
    root: &Path,
    targets: &[TargetName],
    skills: &[SkillStatus],
    selected: Option<&str>,
    marked: &BTreeSet<String>,
    requested: Option<Action>,
) -> Vec<Review> {
    let batch = !marked.is_empty();
    let mut plans = vec![];
    for &target in targets {
        for skill in skills {
            let included = if batch {
                marked.contains(&skill.name)
            } else {
                Some(skill.name.as_str()) == selected
            };
            if !included {
                continue;
            }
            let installed = skill.targets.contains(&target);
            let action = requested.unwrap_or(if installed {
                Action::Remove
            } else {
                Action::Add
            });
            if !eligible(skill, target, action) {
                if !batch
                    && action == Action::Update
                    && Strategy::for_target(target) == Strategy::Registry
                {
                    let check = Review::new(root, target, &skill.name, action);
                    if check.error.is_some() {
                        plans.push(check);
                    }
                }
                continue;
            }
            plans.push(Review::new(root, target, &skill.name, action));
        }
    }
    plans
}

pub(crate) struct Applied {
    pub receipts: Vec<Receipt>,
    pub results: Vec<anyhow::Result<bool>>,
}

pub(crate) fn apply(root: &Path, plans: &[Review], marked: &BTreeSet<String>) -> Applied {
    let mut receipts = vec![];
    let mut results = vec![];
    for plan in plans {
        let ready = if plan.action == Action::Add && !marked.is_empty() {
            check_registry(root, marked, plan.target)
        } else {
            Ok(())
        };
        let result = ready.and_then(|_| plan.apply(root, receipts.last()));
        results.push(result.map(|receipt| {
            if let Some(receipt) = receipt {
                receipts.push(receipt);
                true
            } else {
                false
            }
        }));
    }
    Applied { receipts, results }
}
