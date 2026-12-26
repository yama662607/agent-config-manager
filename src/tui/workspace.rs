use super::app::{ActiveTab, App, Overlay};
use super::view::Filter;
use super::Outcome;
use crate::core::operations::Batch;
use crate::core::skill::deployment::tracked::{Action, Receipt, Review};
use crate::paths::{get_tui_history_path, get_tui_state_path};
use crate::storage::{object_at, read_value, update_value};
use crate::types::TargetName;
use anyhow::{bail, Context};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Default)]
pub(super) struct Workspace {
    pub matrix: bool,
    pub column: usize,
    pub skill_content: Option<(String, String)>,
    pub descriptions: HashMap<String, String>,
    pub action: Action,
    pub plans: Vec<Review>,
    pub sets: BTreeMap<String, BTreeSet<String>>,
    pub name: String,
    pub menu_index: usize,
    pub log: Vec<Group>,
    pub hits: super::mouse::Hits,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Group {
    pub time: String,
    pub items: Vec<Receipt>,
    #[serde(default)]
    pub undone: bool,
    #[serde(default)]
    pub restored: Vec<usize>,
}

#[derive(Serialize, Deserialize)]
struct Position {
    name: String,
    query: String,
    filter: Filter,
    matrix: bool,
    column: usize,
}

fn scope(app: &App) -> String {
    app.project_root
        .canonicalize()
        .unwrap_or_else(|_| app.project_root.clone())
        .display()
        .to_string()
}
fn groups(v: &Value, key: &str) -> anyhow::Result<Vec<Group>> {
    match v.get(key) {
        None => Ok(vec![]),
        Some(data) => Ok(serde_json::from_value(data.clone())?),
    }
}

impl App {
    pub fn save_position(&self) -> anyhow::Result<()> {
        let key = format!("{}|{:?}", scope(self), self.active_tab);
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
        let key = format!("{}|{:?}", scope(self), self.active_tab);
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
                    self.work.sets = serde_json::from_value(
                        read_value(&get_tui_state_path())?
                            .get("sets")
                            .cloned()
                            .unwrap_or(json!({})),
                    )?;
                    if panel == Overlay::Save && self.marked.is_empty() {
                        bail!("Space で保存するスキルを選択してください");
                    }
                }
                Overlay::History | Overlay::Undo => {
                    self.work.log = groups(&read_value(&get_tui_history_path())?, &scope(self))?;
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
        let expected = self.work.sets.get(name).map(|s| json!(s));
        update_value(&get_tui_state_path(), |v| {
            let sets = object_at(v, "sets")?;
            if sets.get(name) != expected.as_ref() {
                bail!("セットが変更されました。再度開いてください");
            }
            if delete {
                sets.remove(name);
            } else {
                sets.insert(name.to_string(), json!(self.marked));
            }
            Ok(())
        })?;
        self.outcome = Some(Outcome::notice(format!(
            "セット「{name}」を{}しました",
            if delete { "削除" } else { "保存" }
        )));
        self.mode.resume();
        Ok(())
    }

    pub(super) fn record(&self, items: Vec<Receipt>) -> anyhow::Result<()> {
        if items.is_empty() {
            return Ok(());
        }
        let key = scope(self);
        update_value(&get_tui_history_path(), |v| {
            let mut log = groups(v, &key)?;
            log.insert(
                0,
                Group {
                    time: chrono::Local::now().to_rfc3339(),
                    items,
                    undone: false,
                    restored: vec![],
                },
            );
            log.truncate(100);
            v[key] = serde_json::to_value(log)?;
            Ok(())
        })
    }
    pub(super) fn undo_latest(&mut self) -> anyhow::Result<()> {
        let key = scope(self);
        let expected = self
            .work
            .log
            .iter()
            .find(|g| !g.undone)
            .context("履歴がありません")?;
        let targets = self.destinations();
        let mut results = vec![];
        let mut failed = false;
        update_value(&get_tui_history_path(), |v| {
            let mut log = groups(v, &key)?;
            let group = log
                .iter_mut()
                .find(|g| !g.undone)
                .context("履歴が変更されました")?;
            if json!(group) != json!(expected) {
                bail!("履歴が変更されました。再確認してください");
            }
            for (i, item) in group.items.iter().enumerate().rev() {
                if group.restored.contains(&i) {
                    continue;
                }
                let target = targets.iter().find(|t| t.to_string() == item.target);
                let result = target
                    .context("現在の配布先にありません")
                    .and_then(|&t| item.undo(&self.project_root, t));
                let info = match result {
                    Ok(()) => {
                        group.restored.push(i);
                        "取り消しました".into()
                    }
                    Err(e) => {
                        failed = true;
                        format!("失敗  {e:#}")
                    }
                };
                results.push(format!("{}  {}  {info}", item.name, item.target));
            }
            group.undone = group.restored.len() == group.items.len();
            v[key] = serde_json::to_value(log)?;
            Ok(())
        })?;
        let mut results = results.into_iter();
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
        let batch = !self.marked.is_empty();
        let selected = self
            .filtered_skills()
            .get(self.index())
            .map(|s| s.name.clone());
        let mut plans = vec![];
        for target in targets {
            for skill in &self.skills {
                let included = if batch {
                    self.marked.contains(&skill.name)
                } else {
                    Some(&skill.name) == selected.as_ref()
                };
                if !included {
                    continue;
                }
                let installed = skill.targets.contains(&target);
                let action = match panel {
                    Overlay::Remove => Action::Remove,
                    Overlay::Update => Action::Update,
                    _ if batch => self.work.action,
                    _ if installed => Action::Remove,
                    _ => Action::Add,
                };
                if !Self::eligible(skill, target, action) {
                    if !batch
                        && action == Action::Update
                        && target.spec().uses_config_skill_registry
                    {
                        let check = Review::new(&self.project_root, target, &skill.name, action);
                        if check.error.is_some() {
                            plans.push(check);
                        }
                    }
                    continue;
                }
                plans.push(Review::new(&self.project_root, target, &skill.name, action));
            }
        }
        self.work.plans = plans;
    }

    pub(super) fn commit_skills(&mut self) {
        let mut receipts = vec![];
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
        for plan in &self.work.plans {
            let result = if plan.action == Action::Add && batch {
                self.check_registry(plan.target)
            } else {
                Ok(())
            }
            .and_then(|_| plan.apply(&self.project_root, receipts.last()));
            let detail = match result {
                Ok(Some(r)) => {
                    receipts.push(r);
                    successes += 1;
                    Ok(Some(format!("{}しました", plan.action.label())))
                }
                Ok(None) => Ok(Some("変更なし".into())),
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
        let saved = self.record(receipts);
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

    pub(super) fn eligible(
        skill: &crate::types::SkillStatus,
        t: TargetName,
        action: Action,
    ) -> bool {
        match action {
            Action::Add => !skill.targets.contains(&t),
            Action::Remove => skill.targets.contains(&t),
            Action::Update => matches!(
                skill.placement.get(&t),
                Some(crate::types::SkillPlacementState::CopyStale)
            ),
        }
    }
}
