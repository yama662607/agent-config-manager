use super::view::{Filter, Row};
use crate::adapters::{get_mcp_servers, ServerInfo};
use crate::core::doctor::{run_doctor, CheckStatus, DiagnosticReport};
use crate::core::mcp::{get_mcp_workspace_status, mcp_disable, mcp_enable};
use crate::core::plugin::{get_plugin_workspace_status, plugin_install, plugin_remove};
use crate::core::skill::get_skill_workspace_status;
use crate::core::skill_history::tracked::Action;
use crate::paths::{
    get_agent_mcp_config_path, get_catalog_plugin_dir, get_catalog_skill_dir, get_skill_path,
    home_dir,
};
use crate::types::{McpRecipe, McpStatus, PluginStatus, SkillStatus, TargetName};
use anyhow::{bail, Context};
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
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Skills,
    Mcp,
    Plugins,
    Doctor,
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
    pub status_message: Option<String>,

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
            status_message: None,
            pending_editor_file: None,
            pending_edit_targets: Vec::new(),
            pending_mcp_editor: None,
        };
        app.refresh();
        app
    }

    pub fn refresh(&mut self) {
        let mut errors = Vec::new();
        match get_skill_workspace_status(&self.project_root, &self.targets) {
            Ok(status) => self.skills = status.skills,
            Err(error) => {
                self.skills.clear();
                errors.push(error.to_string());
            }
        }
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
                .any(|s| &s.name == name && s.source == "catalog")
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
        if !errors.is_empty() {
            self.status_message = Some(crate::core::operations::redact_text(&format!(
                "Error: {}",
                errors.join("; ")
            )));
        }
        self.select(self.index());
    }

    pub fn toggle_scope(&mut self) {
        if self.is_home_scope && crate::paths::is_home_scope(&self.initial_project_root) {
            self.status_message =
                Some("ホームから起動しています。プロジェクト内で acm を起動してください。".into());
            return;
        }
        if let Err(e) = self.save_position() {
            self.status_message = Some(e.to_string());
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
            self.status_message = Some("ホームの設定を表示中です。".to_string());
        } else {
            self.project_root = self.initial_project_root.clone();
            self.status_message = Some(format!(
                "プロジェクトを表示中  {}",
                self.project_root.display()
            ));
        }
        self.selected_skill_index = 0;
        self.selected_mcp_index = 0;
        self.selected_plugin_index = 0;
        self.selected_check_index = 0;
        self.doctor_report = None;
        self.preview_scroll = 0;
        self.refresh();
        if let Err(e) = self.restore_position() {
            self.status_message = Some(e.to_string());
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
        self.preview_scroll = 0;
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
            self.refresh();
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
        self.status_message = Some("選択できる項目がありません。".into());
    }

    fn perform_targets(
        &mut self,
        action: &str,
        targets: &[TargetName],
        mut operation: impl FnMut(TargetName) -> anyhow::Result<String>,
    ) {
        let mut results = Vec::new();
        let mut failed = Vec::new();
        let mut providers = std::collections::HashSet::new();
        for &target in targets {
            if !crate::paths::is_home_scope(&self.project_root)
                && matches!(self.active_tab, ActiveTab::Skills | ActiveTab::Mcp)
                && !providers.insert(target.provider())
            {
                results.push(format!("{target}: プロジェクトで共有済み"));
                continue;
            }
            let label = self.target_label(target);
            match operation(target) {
                Ok(detail) => results.push(format!("{label}  {detail}")),
                Err(error) => {
                    results.push(format!("{label}  失敗 ({error:#})"));
                    failed.push(label);
                }
            }
        }
        self.status_message = Some(if results.is_empty() {
            format!("{action}  配布先がないため変更はありません。")
        } else if failed.is_empty() {
            format!("{action}; {}", results.join("; "))
        } else {
            format!(
                "失敗した処理  {action}; {}; 再試行の対象  {}",
                results.join("; "),
                failed.join(",")
            )
        });
        self.refresh_after_action();
    }

    pub(super) fn refresh_after_action(&mut self) {
        // A refresh failure must not hide the action's failure or partial completion.
        let action_message = self.status_message.take();
        self.refresh();
        self.status_message = match (action_message, self.status_message.take()) {
            (Some(action), Some(refresh)) => Some(format!("{action}. Refresh: {refresh}")),
            (action, refresh) => action.or(refresh),
        }
        .map(|message| crate::core::operations::redact_text(&message));
    }

    fn apply_changes(&mut self, targets: &[TargetName]) {
        let root = self.project_root.clone();
        match self.active_tab {
            ActiveTab::Skills => unreachable!(),
            ActiveTab::Mcp => {
                let Some(mcp) = self
                    .filtered_mcps()
                    .get(self.selected_mcp_index)
                    .cloned()
                    .cloned()
                else {
                    return self.no_selection();
                };
                if mcp.plugin.is_some() {
                    self.status_message = Some("This MCP is managed by a plugin; use the Plugins tab to change its installation".into());
                    return;
                }
                self.perform_targets(
                    &format!("MCPの設定を変更  {}", mcp.name),
                    targets,
                    |target| {
                        let state = mcp
                            .state
                            .get(&target)
                            .map(String::as_str)
                            .unwrap_or("missing");
                        let disable = !matches!(state, "missing" | "disabled");
                        if state == "missing" {
                            crate::core::mcp::mcp_add(
                                &root,
                                &mcp.name,
                                &[target],
                                Some(&mcp.recipe),
                            )?;
                        } else {
                            let (key, _) = mcp_native_identity(&root, &mcp, target)?;
                            if disable {
                                mcp_disable(&root, &key, &[target])?;
                            } else {
                                mcp_enable(&root, &key, &[target])?;
                            }
                        }
                        Ok(if disable {
                            "無効にしました"
                        } else {
                            "有効にしました"
                        }
                        .into())
                    },
                );
            }
            ActiveTab::Plugins => {
                let Some(plugin) = self
                    .filtered_plugins()
                    .get(self.selected_plugin_index)
                    .cloned()
                    .cloned()
                else {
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
                let Some(skill) = self
                    .filtered_skills()
                    .get(self.selected_skill_index)
                    .cloned()
                else {
                    return self.no_selection();
                };
                self.pending_editor_file = self.skill_editor_path(&skill.name);
                if self.pending_editor_file.is_none() {
                    self.status_message = Some(
                        "Error: no editable SKILL.md in the catalog or configured targets".into(),
                    );
                }
            }
            ActiveTab::Mcp => {
                let Some(mcp) = self.filtered_mcps().get(self.selected_mcp_index).cloned() else {
                    return self.no_selection();
                };
                if mcp.plugin.is_some() {
                    self.status_message = Some("This MCP is managed by a plugin; edit the plugin source and update it from the Plugins tab".into());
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
                        self.status_message =
                            Some("No configured target contains this MCP; no changes made".into())
                    }
                    [target] => self.prepare_mcp_editor(*target),
                    _ => {
                        self.status_message = None;
                        self.target_index = 0;
                        self.pending_edit_targets = targets;
                    }
                }
            }
            ActiveTab::Plugins => {
                let Some(plugin) = self
                    .filtered_plugins()
                    .get(self.selected_plugin_index)
                    .cloned()
                else {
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
                    self.status_message = Some("Error: no editable plugin manifest found".into());
                }
            }
            ActiveTab::Doctor => {}
        }
    }

    fn prepare_mcp_editor(&mut self, target: TargetName) {
        let result = (|| -> anyhow::Result<McpEditor> {
            let mcp = self
                .filtered_mcps()
                .get(self.selected_mcp_index)
                .cloned()
                .context("No MCP selected")?;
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
                self.status_message = Some(format!("Editing MCP recipe for {target}; validated changes will be applied through the provider adapter"));
                self.pending_mcp_editor = Some(editor);
            }
            Err(error) => {
                self.status_message = Some(crate::core::operations::redact_text(&format!(
                    "Error opening MCP editor: {error:#}"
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
        self.status_message = Some(match result {
            Ok(message) => message,
            Err(error) => format!("Error editing: {error:#}"),
        });
        self.refresh_after_action();
    }

    fn update_plugin(&mut self) {
        let root = self.project_root.clone();
        let targets = self.targets.clone();
        if self.active_tab == ActiveTab::Plugins {
            let Some(plugin) = self
                .filtered_plugins()
                .get(self.selected_plugin_index)
                .cloned()
                .cloned()
            else {
                return self.no_selection();
            };
            self.status_message = Some(match crate::core::plugin::plugin_update(&root, &plugin.id, &targets) {
                    Ok(result) => format!("Plugin {}: {}", plugin.id, result.message),
                    Err(error) => format!("プラグイン {} の更新に失敗しました。一部は反映済みの可能性があります。{error:#}", plugin.id),
                });
            self.refresh_after_action();
        }
    }

    fn delete_plugin(&mut self) {
        let root = self.project_root.clone();
        let targets = self.targets.clone();
        if self.active_tab == ActiveTab::Plugins {
            let Some(plugin) = self
                .filtered_plugins()
                .get(self.selected_plugin_index)
                .cloned()
                .cloned()
            else {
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
                self.status_message = Some(format!(
                    "修復済み {}件; 残っている警告・エラー {}件",
                    report.fixed_count, remaining
                ));
                self.refresh_after_action();
                self.doctor_report = Some(report);
            }
            Err(error) => {
                self.status_message = Some(format!(
                    "修復に失敗しました。一部は反映済みの可能性があります。{error:#}"
                ));
                self.refresh_after_action();
            }
        }
    }

    // Project skills and MCP settings are shared by profiles of the same provider.
    pub fn destinations(&self) -> Vec<TargetName> {
        let mut seen = std::collections::HashSet::new();
        self.targets
            .iter()
            .copied()
            .filter(|t| {
                self.is_home_scope
                    || self.active_tab == ActiveTab::Plugins
                    || seen.insert(t.provider())
            })
            .collect()
    }

    pub fn target_label(&self, t: TargetName) -> String {
        if !self.is_home_scope && self.active_tab != ActiveTab::Plugins {
            t.provider().display_name().into()
        } else {
            t.display_name().into()
        }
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
                self.status_message =
                    Some("プラグインが管理しています。3 でプラグインを開いてください。".into());
                return;
            }
            _ => {}
        }
        self.target_index = 0;
        self.editing = true;
        self.preview_scroll = 0;
        self.status_message = None;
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
        let last = targets.len().saturating_sub(1);
        match (ctrl, alt, key.code) {
            (_, _, Up) | (false, false, Char('k')) | (true, _, Char('p')) => {
                self.target_index = self.target_index.saturating_sub(1)
            }
            (_, _, Down) | (false, false, Char('j')) | (true, _, Char('n')) => {
                self.target_index = (self.target_index + 1).min(last)
            }
            (_, _, Home) | (true, _, Char('a')) | (_, true, Char('<')) => self.target_index = 0,
            (_, _, End) | (true, _, Char('e')) | (_, true, Char('>')) => self.target_index = last,
            (true, _, Char('v')) | (_, _, PageDown) => {
                self.target_index = (self.target_index + 5).min(last)
            }
            (_, true, Char('v')) | (_, _, PageUp) => {
                self.target_index = self.target_index.saturating_sub(5)
            }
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
                    self.status_message = Some("この配布先はホームでのみ設定できます。".into());
                    return;
                }
                self.status_message = None;
                if let Some(pos) = self.changes.iter().position(|&v| v == t) {
                    self.changes.remove(pos);
                } else {
                    self.changes.push(t);
                }
            }
            (_, _, Enter) if !self.changes.is_empty() => self.show(Overlay::Apply),
            (_, _, Enter) => {
                self.status_message =
                    Some("変更はありません。Space でチェックを切り替えます。".into())
            }
            (_, _, Esc | Left) | (true, _, Char('b' | 'g')) | (false, false, Char('q')) => {
                if self.changes.is_empty() {
                    self.leave_targets();
                    self.status_message = None;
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
                self.status_message = Some(format!("失敗  {e:#}"));
                self.show(Overlay::Result);
            }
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
                            self.status_message = Some(format!("失敗  {e:#}"));
                        }
                    }
                    Overlay::Apply => {
                        let targets = std::mem::take(&mut self.changes);
                        self.leave_targets();
                        self.apply_changes(&targets);
                    }
                    Overlay::Discard => {
                        self.leave_targets();
                        self.status_message = Some(
                            if self.marked.is_empty() {
                                "選択を取り消しました。設定は変わっていません。"
                            } else {
                                "配布先の選択だけを取り消しました。"
                            }
                            .into(),
                        );
                        return;
                    }
                    Overlay::Remove => self.delete_plugin(),
                    Overlay::Update => self.update_plugin(),
                    Overlay::Repair => self.repair(),
                    _ => unreachable!(),
                }
                self.show(Overlay::Result);
            }
            (_, _, Down | Char('j' | 'J')) | (true, _, Char('n')) => {
                self.overlay_scroll = self.overlay_scroll.saturating_add(1)
            }
            (_, _, Up | Char('k' | 'K')) | (true, _, Char('p')) => {
                self.overlay_scroll = self.overlay_scroll.saturating_sub(1)
            }
            (_, _, PageDown) | (true, _, Char('v')) => {
                self.overlay_scroll = self.overlay_scroll.saturating_add(5)
            }
            (_, _, PageUp) | (_, true, Char('v')) => {
                self.overlay_scroll = self.overlay_scroll.saturating_sub(5)
            }
            (_, _, Home) | (true, _, Char('a')) => self.overlay_scroll = 0,
            (_, _, End) | (true, _, Char('e')) => self.overlay_scroll = u16::MAX,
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
            if cancel {
                self.pending_edit_targets.clear();
                self.status_message = Some("編集を取り消しました。".into());
            } else if matches!(key.code, Up | Down) || (ctrl && matches!(key.code, Char('n' | 'p')))
            {
                let count = self.pending_edit_targets.len();
                let forward = matches!(key.code, Down | Char('n'));
                self.target_index =
                    (self.target_index + if forward { 1 } else { count - 1 }) % count;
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
                        self.status_message = Some(format!("{target} has no selected MCP in the configured targets; choose another target or Esc"));
                    }
                }
            }
            return;
        }
        match (ctrl, alt, key.code) {
            (true, _, Char('n' | 'p')) if self.expanded => {
                self.preview_scroll = if key.code == Char('n') {
                    self.preview_scroll.saturating_add(1)
                } else {
                    self.preview_scroll.saturating_sub(1)
                };
                return;
            }
            (_, _, Down) | (true, _, Char('n')) => return self.nav_down(),
            (_, _, Up) | (true, _, Char('p')) => return self.nav_up(),
            (true, _, Char('s' | 'r')) => {
                if !self.search_mode {
                    self.start_search();
                } else if key.code == Char('s') {
                    self.nav_down();
                } else {
                    self.nav_up();
                }
                return;
            }
            (true, _, Char('v')) => return self.select(self.index() + self.page_size),
            (_, true, Char('v')) => {
                return self.select(self.index().saturating_sub(self.page_size))
            }
            _ => {}
        }
        if self.search_mode {
            return self.edit_query(key);
        }
        if cancel {
            if self.expanded {
                self.expanded = false;
                self.preview_scroll = 0;
            } else if self.status_message.is_some() {
                self.status_message = None;
            } else if !self.search_query.is_empty() || self.filter != Filter::All {
                self.search_query.clear();
                self.filter = Filter::All;
                self.select(0);
            } else if !self.marked.is_empty() {
                self.marked.clear();
            } else if key.code == Esc {
                self.running = false;
            }
            return;
        }
        if ctrl || alt {
            match (ctrl, alt, key.code) {
                (true, _, Char('a')) | (_, true, Char('<')) => self.select(0),
                (true, _, Char('e')) | (_, true, Char('>')) => self.select(usize::MAX),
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
                    self.status_message = None;
                    self.refresh();
                }
                _ => {}
            }
            return;
        }
        let skills = self.active_tab == ActiveTab::Skills;
        let doctor = self.active_tab == ActiveTab::Doctor;
        let editable = matches!(self.active_tab, ActiveTab::Skills | ActiveTab::Plugins);
        match key.code {
            Char('q') => self.running = false,
            Char('?') => self.show(Overlay::Help),
            Char('!') if self.status_message.is_some() => self.show(Overlay::Result),
            Tab | BackTab | Char('1'..='4') => {
                let idx = match key.code {
                    Char(c) => c as usize - '1' as usize,
                    BackTab => (self.active_tab as usize + 3) % 4,
                    _ => (self.active_tab as usize + 1) % 4,
                };
                if let Err(e) = self.save_position() {
                    self.status_message = Some(e.to_string());
                    return;
                }
                self.switch(
                    [
                        ActiveTab::Skills,
                        ActiveTab::Mcp,
                        ActiveTab::Plugins,
                        ActiveTab::Doctor,
                    ][idx],
                );
                if let Err(e) = self.restore_position() {
                    self.status_message = Some(e.to_string());
                }
            }
            Char('H' | 'S') => self.toggle_scope(),
            Char('/') => self.start_search(),
            Char('f') => {
                self.filter = self.filter.next(doctor);
                self.select(0);
            }
            Char('j') => self.nav_down(),
            Char('k') => self.nav_up(),
            Home => self.select(0),
            End => self.select(usize::MAX),
            Left => {
                self.expanded = false;
                self.preview_scroll = 0;
            }
            Right | Enter if doctor => {
                self.expanded = !self.expanded;
                self.preview_scroll = 0;
            }
            Char(' ' | 'a') if self.active_tab == ActiveTab::Skills && !self.expanded => {
                self.mark_skills(key.code == Char('a'))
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
                self.work.action = if key.code == Char('d') {
                    Action::Remove
                } else {
                    Action::Update
                };
                self.begin_targets();
            }
            Char('e') if !self.marked.is_empty() => {
                self.status_message =
                    Some("一括配布は → で配布先へ。個別編集は選択を外してください。".into());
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
                    self.show(if key.code == Char('d') {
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
        let value: serde_json::Value = serde_json::from_slice(&std::fs::read(self.file.path())?)
            .context("Edited MCP recipe must be valid JSON; provider settings were not changed")?;
        for field in value
            .as_object()
            .context("MCP recipe must be a JSON object")?
            .keys()
        {
            if !["command", "args", "url", "cwd", "env", "transport"].contains(&field.as_str()) {
                bail!("Unknown MCP recipe field: {field}; provider settings were not changed");
            }
        }
        let recipe: McpRecipe = serde_json::from_value(value)
            .context("Invalid MCP recipe; provider settings were not changed")?;
        crate::adapters::validate_recipe(&recipe)?;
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

fn mcp_native_identity(
    root: &Path,
    mcp: &McpStatus,
    target: TargetName,
) -> anyhow::Result<(String, ServerInfo)> {
    let entries = crate::catalog::store::list_mcps()?;
    let servers = get_mcp_servers(target, get_agent_mcp_config_path(root, target))?;
    let mut matches = servers.into_iter().filter(|(name, info)| {
        let canonical = info
            .recipe
            .as_ref()
            .and_then(|recipe| crate::core::mcp::match_entry(&entries, name, recipe))
            .map(|entry| entry.id.as_str())
            .unwrap_or(name.as_str());
        canonical == mcp.name
    });
    let selected = matches
        .next()
        .context("MCP definition no longer exists on this target; refresh and try again")?;
    if matches.next().is_some() {
        bail!("Multiple native MCP definitions match this item; resolve the ambiguity using the CLI first");
    }
    Ok(selected)
}

/// Run an external editor without a shell, preserving quoted program paths and arguments.
pub fn run_external_editor(editor: &str, file: &Path) -> anyhow::Result<()> {
    let args = editor_arguments(editor)?;
    let status = Command::new(&args[0])
        .args(&args[1..])
        .arg(file)
        .status()
        .context("Could not start the configured editor")?;
    if !status.success() {
        bail!("Editor exited unsuccessfully ({status}); no MCP recipe changes were applied");
    }
    Ok(())
}

fn editor_arguments(editor: &str) -> anyhow::Result<Vec<String>> {
    let mut args = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escaped = false;
    let mut started = false;
    let mut chars = editor.chars().peekable();
    while let Some(ch) = chars.next() {
        if escaped {
            word.push(ch);
            escaped = false;
            started = true;
        } else if ch == '\\'
            && quote != Some('\'')
            && chars
                .peek()
                .is_some_and(|next| matches!(next, '\\' | '\'' | '"') || next.is_whitespace())
        {
            escaped = true;
            started = true;
        } else if Some(ch) == quote {
            quote = None;
        } else if quote.is_none() && matches!(ch, '\'' | '"') {
            quote = Some(ch);
            started = true;
        } else if quote.is_none() && ch.is_whitespace() {
            if started {
                args.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(ch);
            started = true;
        }
    }
    if escaped || quote.is_some() {
        bail!("Invalid editor command: unterminated quote or escape");
    }
    if started {
        args.push(word);
    }
    if args.first().is_none_or(|program| program.is_empty()) {
        bail!("Configured editor command is empty");
    }
    Ok(args)
}

pub fn run_tui(project_root: &Path, targets: &[TargetName]) -> anyhow::Result<()> {
    run_tui_tab(project_root, targets, ActiveTab::Skills)
}

pub fn run_tui_tab(
    project_root: &Path,
    targets: &[TargetName],
    tab: ActiveTab,
) -> anyhow::Result<()> {
    let default_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            event::DisableMouseCapture,
            event::DisableBracketedPaste,
            LeaveAlternateScreen
        );
        default_panic(info);
    }));

    enable_raw_mode()?;
    struct TerminalCleanup;
    impl Drop for TerminalCleanup {
        fn drop(&mut self) {
            let _ = disable_raw_mode();
            let _ = execute!(
                io::stdout(),
                event::DisableMouseCapture,
                event::DisableBracketedPaste,
                LeaveAlternateScreen
            );
        }
    }
    let _cleanup = TerminalCleanup;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        event::EnableMouseCapture,
        event::EnableBracketedPaste
    )?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(project_root.to_path_buf(), targets.to_vec());
    app.switch(tab);
    if let Err(error) = app.restore_position() {
        app.status_message = Some(format!("表示の復元に失敗  {error}"));
    }

    while app.running {
        terminal.draw(|f| crate::tui::ui::render(f, &mut app))?;

        if let Some(file_to_edit) = app.pending_editor_file.take() {
            disable_raw_mode()?;
            execute!(
                terminal.backend_mut(),
                event::DisableMouseCapture,
                event::DisableBracketedPaste,
                LeaveAlternateScreen
            )?;
            terminal.show_cursor()?;

            let editor_env = std::env::var("VISUAL")
                .or_else(|_| std::env::var("EDITOR"))
                .unwrap_or_else(|_| "nano".to_string());

            let editor_result = run_external_editor(&editor_env, &file_to_edit);

            enable_raw_mode()?;
            execute!(
                terminal.backend_mut(),
                EnterAlternateScreen,
                event::EnableMouseCapture,
                event::EnableBracketedPaste
            )?;
            terminal.hide_cursor()?;
            terminal.clear()?;

            app.complete_editor(&file_to_edit, editor_result);
            continue;
        }

        match event::read()? {
            Event::Key(key) => {
                let size = terminal.size()?;
                if size.width >= 32 && size.height >= 9 {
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

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        event::DisableMouseCapture,
        event::DisableBracketedPaste,
        LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    app.save_position()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_commands_keep_quoted_and_escaped_words() {
        for (command, expected) in [
            ("vim", vec!["vim"]),
            ("  code   --wait ", vec!["code", "--wait"]),
            ("'/a b/edit' \"x y\"", vec!["/a b/edit", "x y"]),
            (r"/a\ b/edit", vec!["/a b/edit"]),
            (r"C:\bin\edit.exe", vec![r"C:\bin\edit.exe"]),
            ("edit ''", vec!["edit", ""]),
        ] {
            assert_eq!(editor_arguments(command).unwrap(), expected, "{command}");
        }
        for command in ["", "  ", "''", "'open", "\"open"] {
            assert!(editor_arguments(command).is_err(), "{command:?}");
        }
    }
}
