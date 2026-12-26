use super::app::{ActiveTab, App, Overlay};
use super::view::Filter;
use super::Outcome;
use crate::core::operations::Batch;
use crate::core::skill::{
    batch,
    deployment::tracked::{Action, Review},
    history,
};
use crate::paths::get_tui_state_path;
use crate::storage::{object_at, read_value, update_value};
use anyhow::{bail, Context};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub(super) struct Workspace {
    pub matrix: bool,
    pub column: usize,
    pub skill_content: Option<(String, String)>,
    pub descriptions: HashMap<String, String>,
    pub action: Action,
    pub plans: Vec<Review>,
    pub sets: history::Sets,
    pub name: String,
    pub menu_index: usize,
    pub log: Vec<history::Group>,
    pub hits: super::mouse::Hits,
}

#[derive(Serialize, Deserialize)]
struct Position {
    name: String,
    query: String,
    filter: Filter,
    matrix: bool,
    column: usize,
}

impl App {
    pub fn save_position(&self) -> anyhow::Result<()> {
        let key = format!(
            "{}|{:?}",
            history::scope(&self.project_root),
            self.active_tab
        );
        let name = self
            .rows()
            .get(self.index())
            .map(|r| r.name().to_owned())
            .unwrap_or_default();
        let pos = Position {
            name,
            query: self.search_query.clone(),
            filter: self.filter,
            matrix: self.work.matrix,
            column: self.work.column,
        };
        update_value(&get_tui_state_path(), |v| {
            object_at(v, "views")?.insert(key, serde_json::to_value(pos)?);
            Ok(())
        })
    }
    pub fn restore_position(&mut self) -> anyhow::Result<()> {
        let data = read_value(&get_tui_state_path())?;
        let key = format!(
            "{}|{:?}",
            history::scope(&self.project_root),
            self.active_tab
        );
        if let Some(v) = data["views"].get(&key) {
            let pos: Position = serde_json::from_value(v.clone())?;
            self.search_query = pos.query;
            self.filter = pos.filter;
            if self.active_tab == ActiveTab::Skills {
                self.work.matrix = pos.matrix;
                self.work.column = pos.column.min(self.destinations().len().saturating_sub(1));
            }
            let i = self
                .rows()
                .iter()
                .position(|r| r.name() == pos.name)
                .unwrap_or(0);
            self.select(i);
        }
        Ok(())
    }
    pub(super) fn local_menu(&mut self, panel: Overlay) {
        self.work.menu_index = 0;
        self.work.name.clear();
        let loaded = (|| -> anyhow::Result<()> {
            match panel {
                Overlay::Sets | Overlay::Save => {
                    self.work.sets = history::sets()?;
                    if panel == Overlay::Save && self.marked.is_empty() {
                        bail!("Space で保存するスキルを選択してください");
                    }
                }
                Overlay::History | Overlay::Undo => {
                    self.work.log = history::load(&self.project_root)?;
                    if panel == Overlay::Undo && !self.work.log.iter().any(|g| !g.undone) {
                        bail!("取り消せる操作がありません");
                    }
                }
                _ => unreachable!(),
            }
            Ok(())
        })();
        if let Err(e) = loaded {
            self.outcome = Some(Outcome::failure(e.to_string()));
            return;
        }
        self.show(panel);
    }
    pub(super) fn local_key(&mut self, panel: Overlay, key: KeyEvent) -> anyhow::Result<()> {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == Esc || (ctrl && key.code == Char('g')) {
            self.mode.resume();
            return Ok(());
        }
        match panel {
            Overlay::Save => match key.code {
                Enter => {
                    let name = self.work.name.trim();
                    if name.is_empty() {
                        return Ok(());
                    }
                    if self.work.sets.contains_key(name) {
                        self.show(Overlay::Overwrite);
                        return Ok(());
                    }
                    self.write_set(false)?;
                }
                Backspace => {
                    self.work.name.pop();
                }
                Char('u') if ctrl => self.work.name.clear(),
                Char(c) if !ctrl && !c.is_control() && self.work.name.chars().count() < 48 => {
                    self.work.name.push(c)
                }
                _ => {}
            },
            Overlay::Sets => {
                let index = &mut self.work.menu_index;
                match key.code {
                    Up | Char('k' | 'p') => *index = index.saturating_sub(1),
                    Down | Char('j' | 'n') => {
                        *index = (*index + 1).min(self.work.sets.len().saturating_sub(1))
                    }
                    Char('q') => self.mode.resume(),
                    Enter | Char('d') => {
                        let Some((name, names)) = self.work.sets.iter().nth(*index) else {
                            return Ok(());
                        };
                        if key.code == Char('d') {
                            self.work.name = name.clone();
                            self.show(Overlay::DeleteSet);
                            return Ok(());
                        }
                        let marks: BTreeSet<_> = self
                            .skills
                            .iter()
                            .filter(|s| {
                                s.source == crate::types::ResourceSource::Catalog
                                    && names.contains(&s.name)
                            })
                            .map(|s| s.name.clone())
                            .collect();
                        let missing = names.len() - marks.len();
                        if marks.is_empty() {
                            bail!("現在のカタログには対象スキルがありません");
                        }
                        self.mode.resume();
                        self.outcome = Some(Outcome::notice(format!(
                            "{name}  {}件選択  未登録{}件",
                            marks.len(),
                            missing
                        )));
                        self.marked = marks;
                        self.filter = Filter::All;
                        self.search_query.clear();
                        self.mode = super::mode::Mode::Browse(super::mode::Pane::List);
                        let i = self
                            .skills
                            .iter()
                            .position(|s| self.marked.contains(&s.name))
                            .unwrap_or(0);
                        self.select(i);
                    }
                    _ => {}
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    pub(super) fn write_set(&mut self, delete: bool) -> anyhow::Result<()> {
        let name = self.work.name.trim();
        history::write_set(
            name,
            self.work.sets.get(name),
            (!delete).then_some(&self.marked),
        )?;
        self.outcome = Some(Outcome::notice(format!(
            "セット「{name}」を{}しました",
            if delete { "削除" } else { "保存" }
        )));
        self.mode.resume();
        Ok(())
    }

    pub(super) fn undo_latest(&mut self) -> anyhow::Result<()> {
        let expected = self
            .work
            .log
            .iter()
            .find(|g| !g.undone)
            .context("履歴がありません")?;
        let results = history::undo_latest(&self.project_root, expected, &self.destinations())?;
        let failed = results.iter().any(|item| item.result.is_err());
        let mut results = results.into_iter().map(|item| {
            let info = match item.result {
                Ok(()) => "取り消しました".into(),
                Err(e) => format!("失敗  {e:#}"),
            };
            format!("{}  {}  {info}", item.name, item.target)
        });
        let mut outcome = Outcome::notice(results.next().unwrap_or_default());
        outcome.failed = failed;
        for line in results {
            outcome.add(line);
        }
        self.outcome = Some(outcome);
        self.refresh_after_action();
        Ok(())
    }
    pub(super) fn prepare_skills(&mut self, panel: Overlay) {
        let targets = if panel == Overlay::Apply {
            self.changes.clone()
        } else {
            self.destinations()
        };
        let requested = match panel {
            Overlay::Remove => Some(Action::Remove),
            Overlay::Update => Some(Action::Update),
            _ if !self.marked.is_empty() => Some(self.work.action),
            _ => None,
        };
        self.work.plans = batch::prepare(
            &self.project_root,
            &targets,
            &self.skills,
            self.selected_skill().map(|s| s.name.as_str()),
            &self.marked,
            requested,
        );
    }

    pub(super) fn commit_skills(&mut self) {
        let applied = batch::apply(&self.project_root, &self.work.plans, &self.marked);
        let mut retry = BTreeSet::new();
        let mut results = Batch::<String>::default();
        let batch = !self.marked.is_empty();
        let action = self
            .work
            .plans
            .first()
            .map(|p| p.action)
            .unwrap_or_default();
        let mut successes = 0;
        let mut failures = 0;
        for (plan, result) in self.work.plans.iter().zip(applied.results) {
            let detail = match result {
                Ok(true) => {
                    successes += 1;
                    Ok(Some(format!("{}しました", plan.action.label())))
                }
                Ok(false) => Ok(Some("変更なし".into())),
                Err(e) => {
                    failures += 1;
                    retry.insert(plan.name.clone());
                    Err(e)
                }
            };
            results.push(Some(plan.target), &plan.name, detail);
        }
        let summary = if results.results.is_empty() {
            "変更対象はありません".into()
        } else if results.has_failures() {
            format!(
                "失敗した処理  スキルの{}  {} {successes}件  失敗 {}件",
                action.label(),
                action.label(),
                failures
            )
        } else if batch {
            format!("一括操作  {successes}件{}しました。", action.label())
        } else {
            "スキルの変更結果".into()
        };
        let saved = history::record(&self.project_root, applied.receipts);
        self.leave_targets();
        self.marked = if batch { retry } else { BTreeSet::new() };
        self.work.plans.clear();
        let mut outcome =
            Outcome::batch(summary, results, |target| self.target_label(target), true);
        if let Err(e) = saved {
            outcome.prepend_error(format!("履歴保存に失敗  {e}。操作結果は反映済みです"));
        }
        self.outcome = Some(outcome);
        self.refresh_after_action();
    }
}
