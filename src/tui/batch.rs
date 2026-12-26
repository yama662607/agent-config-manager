//! Bulk selection. Marks use catalog names, never filtered row offsets.
use super::app::App;
use super::Outcome;
use crate::core::skill::batch::{check_registry, eligible};
use crate::core::skill::deployment::tracked::Action;
use crate::types::{SkillStatus, TargetName};

impl App {
    pub(super) fn mark_skills(&mut self, all_visible: bool) {
        let visible = self.filtered_skills();
        let names: Vec<_> = visible
            .iter()
            .enumerate()
            .filter(|(i, skill)| {
                (all_visible || *i == self.index())
                    && skill.source == crate::types::ResourceSource::Catalog
            })
            .map(|(_, skill)| skill.name.clone())
            .collect();
        if names.is_empty() {
            self.outcome = Some(Outcome::notice(
                "一括配布できるカタログ内のスキルがありません。",
            ));
            return;
        }
        self.outcome = None;
        if names.iter().all(|name| self.marked.contains(name)) {
            for name in names {
                self.marked.remove(&name);
            }
        } else {
            self.marked.extend(names);
        }
    }

    pub(super) fn candidates(&self, target: TargetName) -> impl Iterator<Item = &SkillStatus> {
        self.skills.iter().filter(move |skill| {
            self.marked.contains(&skill.name) && eligible(skill, target, self.work.action)
        })
    }

    pub(super) fn mark_destinations(&mut self, targets: &[TargetName]) {
        let mut eligible = vec![];
        self.outcome = None;
        if let [t] = targets {
            if self.changes.contains(t) {
                self.changes.retain(|item| item != t);
                return;
            }
        }
        for &target in targets {
            if self.candidates(target).next().is_none() {
                continue;
            }
            if let Err(error) = if self.work.action == Action::Add {
                check_registry(&self.project_root, &self.marked, target)
            } else {
                Ok(())
            } {
                self.outcome = Some(Outcome::failure(format!(
                    "{}  {error}",
                    self.target_label(target)
                )));
            } else {
                eligible.push(target);
            }
        }
        if eligible.is_empty() {
            self.outcome
                .get_or_insert_with(|| "この操作の対象はありません。".into());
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
}
