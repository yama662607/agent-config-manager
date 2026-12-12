//! Add-only distribution. Marks use catalog names, never filtered row offsets.
use super::app::App;
use crate::adapters::grok::is_skill_path_registered;
use crate::core::skill::skill_add;
use crate::paths::{get_agent_mcp_config_path, get_catalog_skills_dir, get_skill_path};
use crate::types::{SkillStatus, TargetName};
use std::collections::BTreeSet;

impl App {
    pub(super) fn mark_skills(&mut self, all_visible: bool) {
        let visible = self.filtered_skills();
        let names: Vec<_> = visible
            .iter()
            .enumerate()
            .filter(|(i, skill)| {
                (all_visible || *i == self.selected_skill_index) && skill.source == "catalog"
            })
            .map(|(_, skill)| skill.name.clone())
            .collect();
        if names.is_empty() {
            self.status_message = Some("一括配布できるカタログ内のスキルがありません。".into());
            return;
        }
        self.status_message = None;
        if names.iter().all(|name| self.marked.contains(name)) {
            for name in names {
                self.marked.remove(&name);
            }
        } else {
            self.marked.extend(names);
        }
    }

    pub(super) fn additions(&self, target: TargetName) -> impl Iterator<Item = &SkillStatus> {
        self.skills.iter().filter(move |skill| {
            self.marked.contains(&skill.name) && !skill.targets.contains(&target)
        })
    }

    // Initial Grok registration exposes the entire catalog, including unmarked skills.
    fn check_registry(&self, target: TargetName) -> anyhow::Result<()> {
        if !target.spec().uses_config_skill_registry {
            return Ok(());
        }
        let catalog = get_catalog_skills_dir();
        if !is_skill_path_registered(
            get_agent_mcp_config_path(&self.project_root, target),
            &catalog.display().to_string(),
        )? {
            // Grok scans the directory, even if a skill is absent from the catalog index.
            for entry in std::fs::read_dir(catalog)? {
                let entry = entry?;
                if entry.path().join("SKILL.md").try_exists()?
                    && !self
                        .marked
                        .contains(entry.file_name().to_string_lossy().as_ref())
                {
                    anyhow::bail!("初回登録でカタログ全体が有効になるため、部分配布できません。");
                }
            }
        }
        Ok(())
    }

    pub(super) fn mark_destinations(&mut self, targets: &[TargetName]) {
        let mut eligible = vec![];
        self.status_message = None;
        if let [t] = targets {
            if self.changes.contains(t) {
                self.changes.retain(|item| item != t);
                return;
            }
        }
        for &target in targets {
            if self.additions(target).next().is_none() {
                continue;
            }
            if let Err(error) = self.check_registry(target) {
                self.status_message = Some(format!("{}  {error}", self.target_label(target)));
            } else {
                eligible.push(target);
            }
        }
        if eligible.is_empty() {
            self.status_message
                .get_or_insert_with(|| "すべて配布済みです。".into());
        } else if eligible.iter().all(|t| self.changes.contains(t)) {
            self.changes.retain(|t| !eligible.contains(t));
        } else {
            for t in eligible {
                if !self.changes.contains(&t) {
                    self.changes.push(t);
                }
            }
        }
    }

    pub(super) fn distribute(&mut self, targets: &[TargetName]) {
        let mut retry = BTreeSet::new();
        let mut results = Vec::new();
        let mut added = 0;
        let mut failures = 0;
        for &target in targets {
            let label = self.target_label(target);
            let registry = self.check_registry(target);
            for skill in self.additions(target) {
                let name = &skill.name;
                let result = (|| {
                    if let Err(error) = &registry {
                        anyhow::bail!("{error}");
                    }
                    if !target.spec().uses_config_skill_registry {
                        // Never replace a broken link or a placement created during review.
                        match get_skill_path(&self.project_root, target, name).symlink_metadata() {
                            Ok(_) => anyhow::bail!(
                                "配布先に既存の項目があります。再読み込みしてください。"
                            ),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                            Err(e) => return Err(e.into()),
                        }
                    }
                    skill_add(&self.project_root, name, &[target], None)
                })();
                match result {
                    Ok(()) => {
                        added += 1;
                        results.push(format!("{label}  {name}  追加しました"));
                    }
                    Err(error) => {
                        failures += 1;
                        retry.insert(name.clone());
                        results.push(format!("{label}  {name}  失敗 ({error:#})"));
                    }
                }
            }
        }
        self.marked = retry;
        let summary = if failures == 0 {
            format!("一括配布  {added}件追加しました。")
        } else {
            format!("追加 {added}件  失敗 {failures}件。失敗したスキルの選択を残しました。")
        };
        self.status_message = Some(format!("{summary}; {}", results.join("; ")));
        self.refresh_after_action();
    }
}
