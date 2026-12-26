//! Shared view of the four resource types. Filtering, badges and review use the
//! same snapshot as the action handlers.
use super::app::{ActiveTab, App};
use crate::core::doctor::{CheckStatus, DiagnosticCheck};
use crate::types::{
    McpState, McpStatus, PluginPlacementState as P, PluginStatus, SkillPlacementState as S,
    SkillStatus, TargetName,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Filter {
    #[default]
    All,
    Attention,
    Active,
    Inactive,
}

impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "すべて",
            Self::Attention => "要確認",
            Self::Active => "有効",
            Self::Inactive => "未使用",
        }
    }

    pub fn next(self, doctor: bool) -> Self {
        match self {
            Self::All => Self::Attention,
            Self::Attention if !doctor => Self::Active,
            Self::Active => Self::Inactive,
            _ => Self::All,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Row<'a> {
    Skill(&'a SkillStatus),
    Mcp(&'a McpStatus),
    Plugin(&'a PluginStatus),
    Check(&'a DiagnosticCheck),
}

impl<'a> Row<'a> {
    pub fn name(self) -> &'a str {
        match self {
            Self::Skill(s) => &s.name,
            Self::Mcp(m) => &m.name,
            Self::Plugin(p) => &p.id,
            Self::Check(c) => &c.title,
        }
    }

    pub fn active(self) -> bool {
        match self {
            Self::Skill(s) => s.enabled,
            Self::Mcp(m) => m.enabled,
            Self::Plugin(p) => p.enabled,
            Self::Check(c) => c.status == CheckStatus::Pass,
        }
    }

    pub fn installed(self, t: TargetName) -> bool {
        match self {
            Self::Skill(s) => s.targets.contains(&t),
            Self::Mcp(m) => m.state.get(&t).is_some_and(|state| state.is_active()),
            Self::Plugin(p) => p.targets.contains(&t),
            Self::Check(_) => false,
        }
    }

    pub fn attention(self) -> bool {
        match self {
            Self::Skill(s) => s
                .placement
                .values()
                .any(|v| matches!(v, S::BrokenLink | S::CopyStale)),
            Self::Mcp(m) => m.state.values().any(|v| *v == McpState::Differs),
            Self::Plugin(p) => p.placement.values().any(|v| *v == P::Broken),
            Self::Check(c) => matches!(c.status, CheckStatus::Error | CheckStatus::Warning),
        }
    }

    pub fn matches(self, filter: Filter, query: &str) -> bool {
        let included = match filter {
            Filter::All => true,
            Filter::Attention => self.attention(),
            Filter::Active => self.active(),
            Filter::Inactive => !self.active(),
        };
        included
            && query.split_whitespace().all(|word| {
                let has = |text: &str| text.to_lowercase().contains(word);
                has(self.name())
                    || match self {
                        Self::Skill(_) => false,
                        Self::Mcp(m) => m.plugin.as_deref().is_some_and(has),
                        Self::Plugin(p) => {
                            has(&p.name)
                                || has(&p.description)
                                || p.skills.iter().chain(&p.mcp_servers).any(|s| has(s))
                        }
                        Self::Check(c) => has(&c.category) || c.detail.as_deref().is_some_and(has),
                    }
            })
    }

    pub fn placement(self, target: TargetName) -> (char, &'static str) {
        match self {
            Self::Skill(s) => match s.placement.get(&target) {
                Some(S::Linked) => ('L', "リンク"),
                Some(S::CopyCurrent) => ('C', "コピー"),
                Some(S::CopyStale) => ('!', "更新あり"),
                Some(S::BrokenLink) => ('X', "リンク切れ"),
                Some(S::Registered) => ('R', "登録済み"),
                Some(S::Unlinked) => ('~', "個別管理"),
                _ => ('-', "未導入"),
            },
            Self::Mcp(m) => match m.state.get(&target) {
                Some(McpState::Synced) => ('+', "同期済み"),
                Some(McpState::Inline) => ('I', "個別設定"),
                Some(McpState::Disabled) => ('~', "無効"),
                Some(McpState::Differs) => ('!', "設定差分"),
                Some(McpState::Plugin | McpState::Missing) | None => ('-', "未設定"),
            },
            Self::Plugin(p) => match p.placement.get(&target) {
                Some(P::NativeLinked) => ('+', "導入記録あり"),
                Some(P::ConvertedLinked) => ('L', "変換済み"),
                Some(P::Injected) => ('I', "展開済み"),
                Some(P::Broken) => ('X', "ファイル欠落"),
                Some(P::Disabled) => ('~', "無効"),
                _ => ('-', "未導入"),
            },
            Self::Check(_) => unreachable!(),
        }
    }
}

impl App {
    pub fn rows(&self) -> Vec<Row<'_>> {
        match self.active_tab {
            ActiveTab::Skills => self.filtered_skills().into_iter().map(Row::Skill).collect(),
            ActiveTab::Mcp => self.filtered_mcps().into_iter().map(Row::Mcp).collect(),
            ActiveTab::Plugins => self
                .filtered_plugins()
                .into_iter()
                .map(Row::Plugin)
                .collect(),
            ActiveTab::Doctor => {
                let q = self.search_query.to_lowercase();
                self.doctor_report
                    .iter()
                    .flat_map(|r| &r.checks)
                    .map(Row::Check)
                    .filter(|r| r.matches(self.filter, &q))
                    .collect()
            }
        }
    }
    pub fn index(&self) -> usize {
        match self.active_tab {
            ActiveTab::Skills => self.selected_skill_index,
            ActiveTab::Mcp => self.selected_mcp_index,
            ActiveTab::Plugins => self.selected_plugin_index,
            ActiveTab::Doctor => self.selected_check_index,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{McpRecipe, ResourceSource};
    use std::collections::HashMap;

    #[test]
    fn rows_match_every_query_word_within_the_selected_filter() {
        let status = McpStatus {
            name: "Alpha Server".into(),
            enabled: true,
            targets: vec![TargetName::Codex],
            recipe: McpRecipe::default(),
            source: ResourceSource::Catalog,
            state: HashMap::from([(TargetName::Codex, McpState::Differs)]),
            deployed: HashMap::new(),
            catalog: None,
            plugin: Some("Toolbox".into()),
        };
        let row = Row::Mcp(&status);
        assert!(row.matches(Filter::All, ""));
        assert!(row.matches(Filter::All, "alpha server"));
        assert!(row.matches(Filter::All, "alpha toolbox"));
        assert!(!row.matches(Filter::All, "alpha missing"));
        assert!(row.matches(Filter::Attention, "alpha"));
        assert!(row.matches(Filter::Active, ""));
        assert!(!row.matches(Filter::Inactive, ""));
    }
}
