use super::navigation::{Focus, Movement};
use super::view::{Filter, Row};
use super::Outcome;
use crate::adapters::ServerInfo;
use crate::core::doctor::{run_doctor, CheckStatus, DiagnosticReport};
pub use crate::core::editor::run_external_editor;
use crate::core::mcp::{get_mcp_workspace_status, mcp_native_identity, toggle_mcp};
use crate::core::operations::Batch;
use crate::core::plugin::{get_plugin_workspace_status, plugin_install, plugin_remove};
use crate::core::skill::deployment::tracked::Action;
use crate::core::skill::get_skill_workspace_status;
use crate::paths::{
    get_agent_mcp_config_path, get_catalog_plugin_dir, get_catalog_skill_dir, get_skill_path,
    home_dir,
};
use crate::types::{McpStatus, PluginStatus, ResourceSource, SkillStatus, TargetName};
use anyhow::Context;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::widgets::ListState;
use ratatui::Terminal;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Skills,
    Mcp,
    Plugins,
    Doctor,
}

impl ActiveTab {
    pub const ALL: [Self; 4] = [Self::Skills, Self::Mcp, Self::Plugins, Self::Doctor];
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Help,
    Result,
    Apply,
    Update,
    Discard,
    Remove,
    Repair,
    Save,
    Sets,
    Overwrite,
    DeleteSet,
    History,
    Undo,
}
impl Overlay {
    pub fn is_review(self) -> bool {
        matches!(
            self,
            Self::Apply
                | Self::Update
                | Self::Discard
                | Self::Remove
                | Self::Repair
                | Self::Overwrite
                | Self::DeleteSet
                | Self::Undo
        )
    }
}
pub struct App {
    pub(super) work: super::workspace::Workspace,
    pub filter: Filter,
    pub overlay: Option<Overlay>,
    pub overlay_scroll: u16,
    pub target_index: usize,
    pub expanded: bool,
    pub editing: bool,
    pub changes: Vec<TargetName>,
    pub selected_check_index: usize,
    pub check_list_state: ListState,
    pub page_size: usize,
    pub cursor: usize,
    saved: [(String, Filter); 4],
    before_search: (String, usize),
    pub initial_project_root: PathBuf,
    pub project_root: PathBuf,
    pub is_home_scope: bool,
    pub targets: Vec<TargetName>,
    pub active_tab: ActiveTab,
    pub running: bool,

    // Skills state
    pub(super) marked: std::collections::BTreeSet<String>,
    pub skills: Vec<SkillStatus>,
    pub selected_skill_index: usize,
    pub skill_list_state: ListState,

    // MCP state
    pub mcps: Vec<McpStatus>,
    pub selected_mcp_index: usize,
    pub mcp_list_state: ListState,

    // Plugin state
    pub plugins: Vec<PluginStatus>,
    pub selected_plugin_index: usize,
    pub plugin_list_state: ListState,

    // Doctor state
    pub doctor_report: Option<DiagnosticReport>,

    // Search / Filter
    pub search_mode: bool,
    pub search_query: String,

    // Preview scroll
    pub preview_scroll: u16,

    // Status / Message
    pub outcome: Option<Outcome>,

    // Flag to trigger external editor
    pub pending_editor_file: Option<PathBuf>,
    pub pending_edit_targets: Vec<TargetName>,
    pending_mcp_editor: Option<McpEditor>,
}

impl App {
    pub fn new(project_root: PathBuf, targets: Vec<TargetName>) -> Self {
        let is_home = crate::paths::is_home_scope(&project_root);
        let mut skill_list_state = ListState::default();
        skill_list_state.select(Some(0));
        let mut mcp_list_state = ListState::default();
        mcp_list_state.select(Some(0));
        let mut plugin_list_state = ListState::default();
        plugin_list_state.select(Some(0));

        let mut app = Self {
            work: Default::default(),
            filter: Filter::All,
            overlay: None,
            overlay_scroll: 0,
            target_index: 0,
            expanded: false,
            editing: false,
            changes: Vec::new(),
            selected_check_index: 0,
            check_list_state: ListState::default(),
            page_size: 10,
            cursor: 0,
            saved: Default::default(),
            before_search: Default::default(),
            initial_project_root: project_root.clone(),
            project_root,
            is_home_scope: is_home,
            targets,
            active_tab: ActiveTab::Skills,
            running: true,
            marked: Default::default(),
            skills: Vec::new(),
            selected_skill_index: 0,
            skill_list_state,
            mcps: Vec::new(),
            selected_mcp_index: 0,
            mcp_list_state,
            plugins: Vec::new(),
            selected_plugin_index: 0,
            plugin_list_state,
            doctor_report: None,
            search_mode: false,
            search_query: String::new(),
            preview_scroll: 0,
            outcome: None,
            pending_editor_file: None,
            pending_edit_targets: Vec::new(),
            pending_mcp_editor: None,
        };
        app.reload();
        app
    }

    fn reload(&mut self) {
        if let Err(error) = self.refresh() {
            self.outcome = Some(Outcome::failure(error.to_string()));
        }
    }

    pub fn refresh(&mut self) -> anyhow::Result<()> {
        let mut errors = Vec::new();
        match get_skill_workspace_status(&self.project_root, &self.targets) {
            Ok(status) => self.skills = status.skills,
            Err(error) => {
                self.skills.clear();
                errors.push(error.to_string());
            }
        }
        self.work.skill_content = None;
        self.work.descriptions = self
            .skills
            .iter()
            .filter_map(|s| {
                let data = std::fs::read_to_string(self.skill_editor_path(&s.name)?).ok()?;
                Some((
                    s.name.clone(),
                    crate::catalog::store::parse_skill_frontmatter(&data).description,
                ))
            })
            .collect();
        self.marked.retain(|name| {
            self.skills
                .iter()
                .any(|s| &s.name == name && s.source == ResourceSource::Catalog)
        });
        match get_mcp_workspace_status(&self.project_root, &self.targets) {
            Ok(status) => self.mcps = status.servers,
            Err(error) => {
                self.mcps.clear();
                errors.push(error.to_string());
            }
        }
        match get_plugin_workspace_status(&self.project_root, &self.targets) {
            Ok(status) => self.plugins = status.plugins,
            Err(error) => {
                self.plugins.clear();
                errors.push(error.to_string());
            }
        }
        if self.active_tab == ActiveTab::Doctor {
            match run_doctor(&self.project_root, false, &self.targets) {
                Ok(report) => self.doctor_report = Some(report),
                Err(error) => {
                    self.doctor_report = None;
                    errors.push(error.to_string());
                }
            }
        }
        self.select(self.index());
        if !errors.is_empty() {
            anyhow::bail!(crate::core::redact::redact_text(&format!(
                "Error: {}",
                errors.join("; ")
            )));
        }
        Ok(())
    }

    pub fn toggle_scope(&mut self) {
        if self.is_home_scope && crate::paths::is_home_scope(&self.initial_project_root) {
            self.outcome = Some(Outcome::notice(
                "ホームから起動しています。プロジェクト内で acm を起動してください。",
            ));
            return;
        }
        if let Err(e) = self.save_position() {
            self.outcome = Some(Outcome::failure(e.to_string()));
            return;
        }
        self.search_query.clear();
        self.filter = Filter::All;
        self.saved = Default::default();
        self.work.matrix = false;
        self.work.column = 0;
        self.marked.clear();
        self.is_home_scope = !self.is_home_scope;
        if self.is_home_scope {
            self.project_root = home_dir();
            self.outcome = Some(Outcome::notice("ホームの設定を表示中です。"));
        } else {
            self.project_root = self.initial_project_root.clone();
            self.outcome = Some(Outcome::notice(format!(
                "プロジェクトを表示中  {}",
                self.project_root.display()
            )));
        }
        self.selected_skill_index = 0;
        self.selected_mcp_index = 0;
        self.selected_plugin_index = 0;
        self.selected_check_index = 0;
        self.doctor_report = None;
        self.preview_scroll = 0;
        self.reload();
        if let Err(e) = self.restore_position() {
            self.outcome = Some(Outcome::failure(e.to_string()));
        }
    }

    pub fn filtered_skills(&self) -> Vec<&SkillStatus> {
        let q = self.search_query.to_lowercase();
        self.skills
            .iter()
            .filter(|s| {
                if !Row::Skill(s).matches(self.filter, "") {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let name = s.name.to_lowercase();
                let description = self
                    .work
                    .descriptions
                    .get(&s.name)
                    .map(|v| v.to_lowercase())
                    .unwrap_or_default();
                q.split_whitespace()
                    .all(|word| name.contains(word) || description.contains(word))
            })
            .collect()
    }
    pub fn filtered_mcps(&self) -> Vec<&McpStatus> {
        let q = self.search_query.to_lowercase();
        self.mcps
            .iter()
            .filter(|m| Row::Mcp(m).matches(self.filter, &q))
            .collect()
    }
    pub fn filtered_plugins(&self) -> Vec<&PluginStatus> {
        let q = self.search_query.to_lowercase();
        self.plugins
            .iter()
            .filter(|p| Row::Plugin(p).matches(self.filter, &q))
            .collect()
    }

    pub(super) fn selected_mcp(&self) -> Option<&McpStatus> {
        self.filtered_mcps().get(self.selected_mcp_index).copied()
    }

    pub(super) fn selected_skill(&self) -> Option<&SkillStatus> {
        self.filtered_skills()
            .get(self.selected_skill_index)
            .copied()
    }

    pub(super) fn selected_plugin(&self) -> Option<&PluginStatus> {
        self.filtered_plugins()
            .get(self.selected_plugin_index)
            .copied()
    }

    pub(super) fn select(&mut self, index: usize) {
        let count = self.rows().len();
        let index = index.min(count.saturating_sub(1));
        let (selected, state) = match self.active_tab {
            ActiveTab::Skills => (&mut self.selected_skill_index, &mut self.skill_list_state),
            ActiveTab::Mcp => (&mut self.selected_mcp_index, &mut self.mcp_list_state),
            ActiveTab::Plugins => (&mut self.selected_plugin_index, &mut self.plugin_list_state),
            ActiveTab::Doctor => (&mut self.selected_check_index, &mut self.check_list_state),
        };
        *selected = index;
        state.select((count > 0).then_some(index));
        if self.active_tab == ActiveTab::Skills {
            self.load_skill_content();
        }
        self.preview_scroll = 0;
    }

    fn load_skill_content(&mut self) {
        let Some(skill) = self.selected_skill() else {
            self.work.skill_content = None;
            return;
        };
        if self
            .work
            .skill_content
            .as_ref()
            .is_some_and(|(id, _)| id == &skill.name)
        {
            return;
        }
        self.work.skill_content = self.skill_editor_path(&skill.name).map(|path| {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| format!("読み込み失敗  {e}"));
            (skill.name.clone(), text)
        });
    }

    pub fn nav_down(&mut self) {
        self.select((self.index() + 1) % self.rows().len().max(1));
    }
    pub fn nav_up(&mut self) {
        self.select(
            self.index()
                .checked_sub(1)
                .unwrap_or_else(|| self.rows().len().saturating_sub(1)),
        );
    }

    fn switch(&mut self, tab: ActiveTab) {
        self.saved[self.active_tab as usize] =
            (std::mem::take(&mut self.search_query), self.filter);
        if tab != ActiveTab::Skills {
            self.marked.clear();
        }
        self.active_tab = tab;
        (self.search_query, self.filter) = std::mem::take(&mut self.saved[tab as usize]);
        self.expanded = false;
        if tab == ActiveTab::Doctor {
            self.reload();
        }
        self.select(self.index());
    }

    fn start_search(&mut self) {
        self.search_mode = true;
        self.expanded = false;
        self.before_search = (self.search_query.clone(), self.index());
        self.cursor = self.search_query.len();
    }

    // Cursor offsets are UTF-8 byte boundaries. Column widths are computed by the view.
    fn edit_query(&mut self, key: KeyEvent) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let pos = self.cursor;
        let text = &mut self.search_query;
        let prev = text[..pos].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = text[pos..]
            .chars()
            .next()
            .map_or(pos, |c| pos + c.len_utf8());
        let mut changed = false;
        match key.code {
            Esc | Char('g') if ctrl || key.code == Esc => {
                self.search_mode = false;
                self.search_query = std::mem::take(&mut self.before_search.0);
                self.select(self.before_search.1);
            }
            Enter => self.search_mode = false,
            Home | Char('a') if ctrl || key.code == Home => self.cursor = 0,
            End | Char('e') if ctrl || key.code == End => self.cursor = text.len(),
            Left | Char('b') if ctrl || key.code == Left => self.cursor = prev,
            Right | Char('f') if ctrl || key.code == Right => self.cursor = next,
            Char('b') if alt => {
                self.cursor = text[..pos]
                    .trim_end()
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + text[i..].chars().next().unwrap().len_utf8())
            }
            Char('f') if alt => {
                let rest = text[pos..].trim_start();
                self.cursor =
                    text.len() - rest.len() + rest.find(char::is_whitespace).unwrap_or(rest.len());
            }
            Backspace | Char('h') if ctrl || key.code == Backspace => {
                text.drain(prev..pos);
                self.cursor = prev;
                changed = prev != pos;
            }
            Delete | Char('d') if ctrl || key.code == Delete => {
                text.drain(pos..next);
                changed = pos != next;
            }
            Char('k') if ctrl => {
                text.truncate(pos);
                changed = true;
            }
            Char('u') if ctrl => {
                text.drain(..pos);
                self.cursor = 0;
                changed = true;
            }
            Char('w') if ctrl => {
                let start = text[..pos]
                    .trim_end()
                    .trim_end_matches(|c: char| !c.is_whitespace())
                    .len();
                text.drain(start..pos);
                self.cursor = start;
                changed = true;
            }
            Char(c) if !ctrl && !alt && !c.is_control() => {
                text.insert(pos, c);
                self.cursor += c.len_utf8();
                changed = true;
            }
            _ => {}
        }
        if changed {
            self.select(0);
        }
    }

    fn no_selection(&mut self) {
        self.outcome = Some(Outcome::notice("選択できる項目がありません。"));
    }

    fn perform_targets(
        &mut self,
        action: &str,
        targets: &[TargetName],
        mut operation: impl FnMut(TargetName) -> anyhow::Result<String>,
    ) {
        let mut batch = Batch::<String>::default();
        let shared = self.shares_project_files();
        let mut providers = std::collections::HashSet::new();
        for &target in targets {
            let result = if shared && !providers.insert(target.provider()) {
                Ok("プロジェクトで共有済み".to_owned())
            } else {
                operation(target)
            };
            batch.push(Some(target), action, result.map(Some));
        }
        let summary = if targets.is_empty() {
            format!("{action}  配布先がないため変更はありません。")
        } else if batch.has_failures() {
            format!("失敗した処理  {action}")
        } else {
            action.to_owned()
        };
        self.outcome = Some(Outcome::batch(
            summary,
            batch,
            |target| self.target_label(target),
            false,
        ));
        self.refresh_after_action();
    }

    pub(super) fn refresh_after_action(&mut self) {
        if let Err(error) = self.refresh() {
            if let Some(action) = self.outcome.as_mut() {
                action.append_error(format!("Refresh: {error}"));
            } else {
                self.outcome = Some(Outcome::failure(error.to_string()));
            }
        }
    }

    fn apply_changes(&mut self, targets: &[TargetName]) {
        let root = self.project_root.clone();
        match self.active_tab {
            ActiveTab::Skills => unreachable!(),
            ActiveTab::Mcp => {
                let Some(mcp) = self.selected_mcp().cloned() else {
                    return self.no_selection();
                };
                if mcp.plugin.is_some() {
                    self.outcome = Some(Outcome::notice("This MCP is managed by a plugin; use the Plugins tab to change its installation"));
                    return;
                }
                self.perform_targets(
                    &format!("MCPの設定を変更  {}", mcp.name),
                    targets,
                    |target| {
                        let enabled = toggle_mcp(&root, &mcp, target)?;
                        Ok(if !crate::paths::is_home_scope(&root) && !target.spec().supports_project_mcp {
                            "設定ファイルを更新しました。この CLI はプロジェクト設定を読みません。--home を使ってください。"
                        } else if enabled {
                            "有効にしました"
                        } else {
                            "無効にしました"
                        }
                        .into())
                    },
                );
            }
            ActiveTab::Plugins => {
                let Some(plugin) = self.selected_plugin().cloned() else {
                    return self.no_selection();
                };
                self.perform_targets(
                    &format!("プラグインの配布先を変更  {}", plugin.id),
                    targets,
                    |target| {
                        let disable = plugin.targets.contains(&target);
                        if disable {
                            plugin_remove(&root, &plugin.id, &[target])?;
                            Ok("解除しました".into())
                        } else {
                            plugin_install(&root, &plugin.id, &[target])?;
                            Ok("インストールしました".into())
                        }
                    },
                );
            }
            ActiveTab::Doctor => {}
        }
    }

    /// Catalog skills are edited at their source; inline skills use a configured provider.
    pub fn skill_editor_path(&self, name: &str) -> Option<PathBuf> {
        let catalog = get_catalog_skill_dir(name).join("SKILL.md");
        std::iter::once(catalog)
            .chain(
                self.targets.iter().map(|target| {
                    get_skill_path(&self.project_root, *target, name).join("SKILL.md")
                }),
            )
            .find(|path| path.is_file())
    }

    fn edit_selected(&mut self) {
        self.pending_editor_file = None;
        self.pending_mcp_editor = None;
        match self.active_tab {
            ActiveTab::Skills => {
                let Some(skill) = self.selected_skill() else {
                    return self.no_selection();
                };
                self.pending_editor_file = self.skill_editor_path(&skill.name);
                if self.pending_editor_file.is_none() {
                    self.outcome = Some(Outcome::failure(
                        "Error: no editable SKILL.md in the catalog or configured targets",
                    ));
                }
            }
            ActiveTab::Mcp => {
                let Some(mcp) = self.selected_mcp() else {
                    return self.no_selection();
                };
                if mcp.plugin.is_some() {
                    self.outcome = Some(Outcome::notice("This MCP is managed by a plugin; edit the plugin source and update it from the Plugins tab"));
                    return;
                }
                let targets: Vec<_> = self
                    .targets
                    .iter()
                    .filter(|target| mcp.targets.contains(target))
                    .copied()
                    .collect();
                match targets.as_slice() {
                    [] => {
                        self.outcome = Some(Outcome::failure(
                            "No configured target contains this MCP; no changes made",
                        ))
                    }
                    [target] => self.prepare_mcp_editor(*target),
                    _ => {
                        self.outcome = None;
                        self.target_index = 0;
                        self.pending_edit_targets = targets;
                    }
                }
            }
            ActiveTab::Plugins => {
                let Some(plugin) = self.selected_plugin() else {
                    return self.no_selection();
                };
                let dir = get_catalog_plugin_dir(&plugin.id);
                let mut manifests = Vec::new();
                for target in &self.targets {
                    manifests.extend_from_slice(target.spec().editor_manifest_candidates);
                }
                manifests.push("plugin.json");
                for target in TargetName::all() {
                    manifests.extend_from_slice(target.spec().editor_manifest_candidates);
                }
                manifests.push("package.json");
                self.pending_editor_file = manifests
                    .into_iter()
                    .map(|relative| dir.join(relative))
                    .find(|path| path.is_file());
                if self.pending_editor_file.is_none() {
                    self.outcome =
                        Some(Outcome::failure("Error: no editable plugin manifest found"));
                }
            }
            ActiveTab::Doctor => {}
        }
    }

    fn prepare_mcp_editor(&mut self, target: TargetName) {
        let result = (|| -> anyhow::Result<McpEditor> {
            let mcp = self.selected_mcp().context("No MCP selected")?;
            let (key, original) = mcp_native_identity(&self.project_root, mcp, target)?;
            let mut file = tempfile::Builder::new()
                .prefix("acm-mcp-")
                .suffix(".json")
                .tempfile()?;
            let recipe = original
                .recipe
                .as_ref()
                .context("MCP has no editable recipe")?;
            file.write_all(serde_json::to_string_pretty(recipe)?.as_bytes())?;
            file.flush()?;
            Ok(McpEditor {
                file,
                target,
                key,
                original,
            })
        })();
        match result {
            Ok(editor) => {
                self.pending_editor_file = Some(editor.file.path().to_path_buf());
                self.outcome = Some(Outcome::notice(format!("Editing MCP recipe for {target}; validated changes will be applied through the provider adapter")));
                self.pending_mcp_editor = Some(editor);
            }
            Err(error) => {
                self.outcome = Some(Outcome::failure(crate::core::redact::redact_text(
                    &format!("Error opening MCP editor: {error:#}"),
                )))
            }
        }
    }

    /// Complete an editor action only after the editor successfully exits.
    pub fn complete_editor(&mut self, file: &Path, editor_result: anyhow::Result<()>) {
        let pending = self.pending_mcp_editor.take();
        let result = editor_result.and_then(|()| {
            if let Some(pending) = pending {
                pending.apply(&self.project_root)
            } else {
                Ok(format!("Editor closed successfully: {}", file.display()))
            }
        });
        self.outcome = Some(match result {
            Ok(message) => Outcome::notice(message),
            Err(error) => Outcome::failure(format!("Error editing: {error:#}")),
        });
        self.refresh_after_action();
    }

    fn update_plugin(&mut self) {
        let root = self.project_root.clone();
        let targets = self.targets.clone();
        if self.active_tab == ActiveTab::Plugins {
            let Some(plugin) = self.selected_plugin().cloned() else {
                return self.no_selection();
            };
            self.outcome = Some(match crate::core::plugin::plugin_update(&root, &plugin.id, &targets) {
                    Ok(result) => Outcome::notice(format!("Plugin {}: {}", plugin.id, result.message)),
                    Err(error) => Outcome::failure(format!("プラグイン {} の更新に失敗しました。一部は反映済みの可能性があります。{error:#}", plugin.id)),
                });
            self.refresh_after_action();
        }
    }

    fn delete_plugin(&mut self) {
        let root = self.project_root.clone();
        let targets = self.targets.clone();
        if self.active_tab == ActiveTab::Plugins {
            let Some(plugin) = self.selected_plugin().cloned() else {
                return self.no_selection();
            };
            self.perform_targets(
                &format!("プラグインの一括解除  {}", plugin.id),
                &targets,
                |target| {
                    plugin_remove(&root, &plugin.id, &[target])?;
                    Ok("解除しました".into())
                },
            );
        }
    }

    fn repair(&mut self) {
        match run_doctor(&self.project_root, true, &self.targets) {
            Ok(report) => {
                let remaining = report
                    .checks
                    .iter()
                    .filter(|check| {
                        matches!(check.status, CheckStatus::Error | CheckStatus::Warning)
                    })
                    .count();
                let mut outcome = Outcome::notice(format!("修復済み {}件", report.fixed_count));
                outcome.add(format!("残っている警告・エラー {remaining}件"));
                self.outcome = Some(outcome);
                self.refresh_after_action();
                self.doctor_report = Some(report);
                self.select(self.index());
            }
            Err(error) => {
                self.outcome = Some(Outcome::failure(format!(
                    "修復に失敗しました。一部は反映済みの可能性があります。{error:#}"
                )));
                self.refresh_after_action();
            }
        }
    }

    /// Project skills and MCP settings are shared by profiles of the same provider.
    pub(super) fn shares_project_files(&self) -> bool {
        !self.is_home_scope && self.active_tab != ActiveTab::Plugins
    }

    pub fn destinations(&self) -> Vec<TargetName> {
        if self.shares_project_files() {
            crate::targets::one_per_provider(&self.targets)
        } else {
            self.targets.clone()
        }
    }

    pub(super) fn label_target(&self, t: TargetName) -> TargetName {
        if self.shares_project_files() {
            t.provider()
        } else {
            t
        }
    }

    pub fn target_label(&self, t: TargetName) -> String {
        self.label_target(t).display_name().into()
    }

    pub fn unavailable(&self, t: TargetName) -> bool {
        self.active_tab == ActiveTab::Plugins
            && !self.is_home_scope
            && !t.spec().supports_project_plugins
    }

    fn begin_targets(&mut self) {
        match self.rows().get(self.index()) {
            None if self.marked.is_empty() => return self.no_selection(),
            Some(Row::Mcp(m)) if m.plugin.is_some() => {
                self.outcome = Some(Outcome::notice(
                    "プラグインが管理しています。3 でプラグインを開いてください。",
                ));
                return;
            }
            _ => {}
        }
        self.target_index = 0;
        self.editing = true;
        self.preview_scroll = 0;
        self.outcome = None;
    }

    pub(super) fn leave_targets(&mut self) {
        self.work.action = Action::Add;
        self.editing = false;
        self.changes.clear();
        self.target_index = 0;
        self.preview_scroll = 0;
    }

    fn target_key(&mut self, key: KeyEvent) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let targets = self.destinations();
        if let Some(movement) = Movement::decode(key, Focus::Targets) {
            self.target_index =
                movement.bounded(self.target_index, 5, targets.len().saturating_sub(1));
            return;
        }
        match (ctrl, alt, key.code) {
            (false, false, Char('a')) if !self.marked.is_empty() => {
                self.mark_destinations(&targets)
            }
            (false, false, Char(' ')) => {
                let Some(&t) = targets.get(self.target_index) else {
                    return;
                };
                if !self.marked.is_empty() {
                    return self.mark_destinations(&[t]);
                }
                if self.unavailable(t) {
                    self.outcome = Some(Outcome::notice("この配布先はホームでのみ設定できます。"));
                    return;
                }
                self.outcome = None;
                if let Some(pos) = self.changes.iter().position(|&v| v == t) {
                    self.changes.remove(pos);
                } else {
                    self.changes.push(t);
                }
            }
            (_, _, Enter) if !self.changes.is_empty() => self.show(Overlay::Apply),
            (_, _, Enter) => {
                self.outcome = Some(Outcome::notice(
                    "変更はありません。Space でチェックを切り替えます。",
                ))
            }
            (_, _, Esc | Left) | (true, _, Char('b' | 'g')) | (false, false, Char('q')) => {
                if self.changes.is_empty() {
                    self.leave_targets();
                    self.outcome = None;
                } else {
                    self.show(Overlay::Discard);
                }
            }
            (false, false, Char('?')) => self.show(Overlay::Help),
            _ => {}
        }
    }

    pub(super) fn show(&mut self, panel: Overlay) {
        if self.active_tab == ActiveTab::Skills
            && matches!(panel, Overlay::Apply | Overlay::Remove | Overlay::Update)
        {
            self.prepare_skills(panel);
        }
        self.overlay_scroll = 0;
        self.overlay = Some(panel);
    }

    fn handle_overlay(&mut self, panel: Overlay, key: KeyEvent) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if panel == Overlay::History && key.code == Char('z') && !ctrl && !alt {
            self.local_menu(Overlay::Undo);
            return;
        }
        if matches!(panel, Overlay::Save | Overlay::Sets) {
            if let Err(e) = self.local_key(panel, key) {
                self.outcome = Some(Outcome::failure(format!("失敗  {e:#}")));
                self.show(Overlay::Result);
            }
            return;
        }
        if let Some(movement) = Movement::decode(key, Focus::Popup) {
            self.overlay_scroll =
                movement.bounded(self.overlay_scroll as usize, 5, u16::MAX as usize) as u16;
            return;
        }
        match (ctrl, alt, key.code) {
            (false, false, Char('y')) if panel.is_review() => {
                self.overlay = None;
                match panel {
                    Overlay::Apply | Overlay::Remove | Overlay::Update
                        if self.active_tab == ActiveTab::Skills =>
                    {
                        self.commit_skills()
                    }
                    Overlay::Overwrite | Overlay::DeleteSet | Overlay::Undo => {
                        let outcome = if panel == Overlay::Undo {
                            self.undo_latest()
                        } else {
                            self.write_set(panel == Overlay::DeleteSet)
                        };
                        if let Err(e) = outcome {
                            self.outcome = Some(Outcome::failure(format!("失敗  {e:#}")));
                        }
                    }
                    Overlay::Apply => {
                        let targets = std::mem::take(&mut self.changes);
                        self.leave_targets();
                        self.apply_changes(&targets);
                    }
                    Overlay::Discard => {
                        self.leave_targets();
                        self.outcome = Some(Outcome::notice(if self.marked.is_empty() {
                            "選択を取り消しました。設定は変わっていません。"
                        } else {
                            "配布先の選択だけを取り消しました。"
                        }));
                        return;
                    }
                    Overlay::Remove => self.delete_plugin(),
                    Overlay::Update => self.update_plugin(),
                    Overlay::Repair => self.repair(),
                    _ => unreachable!(),
                }
                self.show(Overlay::Result);
            }
            (_, _, Esc | Char('q' | '?' | 'n')) | (true, _, Char('g')) => self.overlay = None,
            (_, _, Enter) if !panel.is_review() => self.overlay = None,
            _ => {}
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        use KeyCode::*;
        if key.kind == KeyEventKind::Release {
            return;
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if ctrl && key.code == Char('c') {
            self.running = false;
            return;
        }
        if key.kind == KeyEventKind::Repeat
            && !(ctrl && matches!(key.code, Char('n' | 'p')))
            && !matches!(
                key.code,
                Up | Down | Left | Right | PageDown | PageUp | Char('j' | 'k' | 'J' | 'K')
            )
        {
            return;
        }
        if let Some(panel) = self.overlay {
            return self.handle_overlay(panel, key);
        }
        if self.editing {
            return self.target_key(key);
        }
        let cancel = key.code == Esc || (ctrl && key.code == Char('g'));
        if !self.pending_edit_targets.is_empty() {
            return self.editor_key(key, cancel);
        }
        if self.expanded && ctrl && matches!(key.code, Char('n' | 'p')) {
            self.preview_scroll = if key.code == Char('n') {
                self.preview_scroll.saturating_add(1)
            } else {
                self.preview_scroll.saturating_sub(1)
            };
            return;
        }
        let focus = if self.search_mode {
            Focus::Search
        } else {
            Focus::List
        };
        if let Some(movement) = Movement::decode(key, focus) {
            return match movement {
                Movement::Next => self.nav_down(),
                Movement::Previous => self.nav_up(),
                _ => self.select(movement.bounded(self.index(), self.page_size, usize::MAX)),
            };
        }
        if ctrl && matches!(key.code, Char('s' | 'r')) {
            if !self.search_mode {
                self.start_search();
            } else if key.code == Char('s') {
                self.nav_down();
            } else {
                self.nav_up();
            }
            return;
        }
        if self.search_mode {
            return self.edit_query(key);
        }
        if cancel || ctrl || alt {
            return self.shortcut(key, cancel);
        }
        self.list_key(key.code);
    }

    fn editor_key(&mut self, key: KeyEvent, cancel: bool) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if cancel {
            self.pending_edit_targets.clear();
            self.outcome = Some(Outcome::notice("編集を取り消しました。"));
        } else if matches!(key.code, Up | Down) || (ctrl && matches!(key.code, Char('n' | 'p'))) {
            let count = self.pending_edit_targets.len();
            let forward = matches!(key.code, Down | Char('n'));
            self.target_index = (self.target_index + if forward { 1 } else { count - 1 }) % count;
        } else {
            let target = match key.code {
                Enter => self.pending_edit_targets.get(self.target_index).copied(),
                Char(c) if !ctrl && !alt => TargetName::from_tui_key(c),
                _ => None,
            };
            if let Some(target) = target {
                if self.pending_edit_targets.contains(&target) {
                    self.pending_edit_targets.clear();
                    self.prepare_mcp_editor(target);
                } else {
                    self.outcome = Some(Outcome::failure(format!("{target} has no selected MCP in the configured targets; choose another target or Esc")));
                }
            }
        }
    }

    fn shortcut(&mut self, key: KeyEvent, cancel: bool) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        if cancel {
            if self.expanded {
                self.expanded = false;
                self.preview_scroll = 0;
            } else if self.outcome.is_some() {
                self.outcome = None;
            } else if !self.search_query.is_empty() || self.filter != Filter::All {
                self.search_query.clear();
                self.filter = Filter::All;
                self.select(0);
            } else if !self.marked.is_empty() {
                self.marked.clear();
            } else if key.code == Esc {
                self.running = false;
            }
        } else {
            match (ctrl, alt, key.code) {
                (true, _, Char('b')) => {
                    self.expanded = false;
                    self.preview_scroll = 0;
                }
                (true, _, Char('f')) if self.active_tab == ActiveTab::Doctor => {
                    self.expanded = true
                }
                (true, _, Char('f')) => {
                    self.expanded = false;
                    self.begin_targets();
                }
                (true, _, Char('l')) => {
                    self.outcome = None;
                    self.reload();
                }
                _ => {}
            }
        }
    }

    fn list_key(&mut self, code: KeyCode) {
        use KeyCode::*;
        let skills = self.active_tab == ActiveTab::Skills;
        let doctor = self.active_tab == ActiveTab::Doctor;
        let editable = matches!(self.active_tab, ActiveTab::Skills | ActiveTab::Plugins);
        match code {
            Char('q') => self.running = false,
            Char('?') => self.show(Overlay::Help),
            Char('!') if self.outcome.is_some() => self.show(Overlay::Result),
            Tab | BackTab | Char('1'..='4') => {
                let count = ActiveTab::ALL.len();
                let idx = match code {
                    Char(c) => c as usize - '1' as usize,
                    BackTab => (self.active_tab as usize + count - 1) % count,
                    _ => (self.active_tab as usize + 1) % count,
                };
                if let Err(e) = self.save_position() {
                    self.outcome = Some(Outcome::failure(e.to_string()));
                    return;
                }
                self.switch(ActiveTab::ALL[idx]);
                if let Err(e) = self.restore_position() {
                    self.outcome = Some(Outcome::failure(e.to_string()));
                }
            }
            Char('H' | 'S') => self.toggle_scope(),
            Char('/') => self.start_search(),
            Char('f') => {
                self.filter = self.filter.next(doctor);
                self.select(0);
            }
            Left => {
                self.expanded = false;
                self.preview_scroll = 0;
            }
            Right | Enter if doctor => {
                self.expanded = !self.expanded;
                self.preview_scroll = 0;
            }
            Char(' ' | 'a') if self.active_tab == ActiveTab::Skills && !self.expanded => {
                self.mark_skills(code == Char('a'))
            }
            Char('m') if skills => {
                self.expanded = false;
                self.work.matrix = !self.work.matrix;
            }
            Char('[') if skills && self.work.matrix => {
                self.work.column = self.work.column.saturating_sub(1)
            }
            Char(']') if skills && self.work.matrix => {
                self.work.column =
                    (self.work.column + 1).min(self.destinations().len().saturating_sub(1))
            }
            Char('s') if skills => self.local_menu(if self.marked.is_empty() {
                Overlay::Sets
            } else {
                Overlay::Save
            }),
            Char('l') if skills => self.local_menu(Overlay::Sets),
            Char('h') if skills => self.local_menu(Overlay::History),
            Char('z') if skills => self.local_menu(Overlay::Undo),
            Char('d' | 'u') if !self.marked.is_empty() => {
                self.expanded = false;
                self.work.action = if code == Char('d') {
                    Action::Remove
                } else {
                    Action::Update
                };
                self.begin_targets();
            }
            Char('e') if !self.marked.is_empty() => {
                self.outcome = Some(Outcome::notice(
                    "一括配布は → で配布先へ。個別編集は選択を外してください。",
                ));
            }
            Right | Enter | Char(' ') if !doctor => {
                self.expanded = false;
                self.begin_targets();
            }
            Char('i') => {
                self.expanded = !self.expanded;
                self.preview_scroll = 0;
            }
            PageDown | Char('J') => {
                self.expanded = true;
                self.preview_scroll = self.preview_scroll.saturating_add(5)
            }
            PageUp | Char('K') => self.preview_scroll = self.preview_scroll.saturating_sub(5),
            Char(' ') if doctor => self.show(Overlay::Repair),
            Char('d' | 'u') if editable => {
                if self.rows().get(self.index()).is_none() {
                    self.no_selection();
                } else {
                    self.show(if code == Char('d') {
                        Overlay::Remove
                    } else {
                        Overlay::Update
                    });
                }
            }
            Char('e') if !doctor => self.edit_selected(),
            _ => {}
        }
    }
}

struct McpEditor {
    file: tempfile::NamedTempFile,
    target: TargetName,
    key: String,
    original: ServerInfo,
}

impl McpEditor {
    fn apply(self, root: &Path) -> anyhow::Result<String> {
        let recipe = crate::core::mcp::parse_edited_recipe(&std::fs::read(self.file.path())?)?;
        if self.original.recipe.as_ref() == Some(&recipe) {
            return Ok(format!("MCP {} on {} unchanged", self.key, self.target));
        }
        let path = get_agent_mcp_config_path(root, self.target);
        crate::adapters::replace_mcp_recipe(
            self.target,
            &path,
            &self.key,
            &self.original,
            &recipe,
        )?;
        Ok(format!("Updated MCP {} on {}", self.key, self.target))
    }
}

pub fn run_tui(project_root: &Path, targets: &[TargetName]) -> anyhow::Result<()> {
    run_tui_tab(project_root, targets, ActiveTab::Skills)
}

struct TerminalCleanup(bool);

impl Drop for TerminalCleanup {
    fn drop(&mut self) {
        if self.0 {
            let _ = leave_screen(&mut io::stdout());
        }
    }
}

fn leave_screen(out: &mut impl Write) -> io::Result<()> {
    let raw = disable_raw_mode();
    execute!(
        out,
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        LeaveAlternateScreen
    )?;
    raw
}

fn enter_screen(out: &mut impl Write) -> io::Result<()> {
    enable_raw_mode()?;
    execute!(
        out,
        EnterAlternateScreen,
        event::EnableMouseCapture,
        event::EnableBracketedPaste
    )
}

pub fn run_tui_tab(
    project_root: &Path,
    targets: &[TargetName],
    tab: ActiveTab,
) -> anyhow::Result<()> {
    let default_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = leave_screen(&mut io::stdout());
        default_panic(info);
    }));

    let mut stdout = io::stdout();
    let mut cleanup = TerminalCleanup(true);
    enter_screen(&mut stdout)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(project_root.to_path_buf(), targets.to_vec());
    app.switch(tab);
    if let Err(error) = app.restore_position() {
        app.outcome = Some(Outcome::failure(format!("表示の復元に失敗  {error}")));
    }

    while app.running {
        terminal.draw(|f| crate::tui::ui::render(f, &mut app))?;

        if let Some(file_to_edit) = app.pending_editor_file.take() {
            leave_screen(terminal.backend_mut())?;
            terminal.show_cursor()?;

            let editor_env = std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .unwrap_or_else(|_| "nano".to_string());

            let editor_result = run_external_editor(&editor_env, &file_to_edit);

            enter_screen(terminal.backend_mut())?;
            terminal.hide_cursor()?;
            terminal.clear()?;

            app.complete_editor(&file_to_edit, editor_result);
            continue;
        }

        match event::read()? {
            Event::Key(key) => {
                let size = terminal.size()?;
                if super::fits_terminal(size.width, size.height) {
                    app.handle_key(key);
                } else if key.code == KeyCode::Char('q')
                    || (key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c'))
                {
                    app.running = false;
                }
            }
            Event::Mouse(mouse) => app.handle_mouse(mouse),
            Event::Paste(text) if app.overlay == Some(Overlay::Save) => {
                app.work.name.extend(
                    text.chars()
                        .filter(|c| !c.is_control())
                        .take(48usize.saturating_sub(app.work.name.chars().count())),
                );
            }
            Event::Paste(text) if app.search_mode => {
                let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                app.search_query.insert_str(app.cursor, &clean);
                app.cursor += clean.len();
                app.select(0);
            }
            _ => {}
        }
    }

    leave_screen(terminal.backend_mut())?;
    terminal.show_cursor()?;
    cleanup.0 = false;
    app.save_position()
}
