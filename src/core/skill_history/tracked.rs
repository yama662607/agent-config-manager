//! A review pins both trees. Recheck under the placement lock before committing.
use super::*;
use crate::core::placement::default_placement_mode;
use crate::paths::{get_agent_mcp_config_path, get_catalog_skill_dir, get_catalog_skills_dir};
use crate::storage::{object_at, update_value};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    #[default]
    Add,
    Remove,
    Update,
}
impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Add => "追加",
            Self::Remove => "解除",
            Self::Update => "更新",
        }
    }
}

pub struct Review {
    pub name: String,
    pub target: TargetName,
    pub action: Action,
    pub detail: Vec<String>,
    pub error: Option<String>,
    before: Option<Tree>,
    source: Option<Tree>,
    registry: Option<Value>,
}

#[derive(Serialize, Deserialize)]
enum Restore {
    Copy(String),
    Link {
        before: Option<PathBuf>,
        after: Option<PathBuf>,
    },
    Registry {
        before: Value,
        after: Value,
    },
}
#[derive(Serialize, Deserialize)]
pub struct Receipt {
    pub name: String,
    pub target: String,
    pub action: Action,
    path: PathBuf,
    restore: Restore,
}

fn location(root: &Path, t: TargetName, name: &str) -> PathBuf {
    if t.spec().uses_config_skill_registry {
        get_agent_mcp_config_path(root, t)
    } else {
        get_skill_path(root, t, name)
    }
}

impl Review {
    pub fn new(root: &Path, target: TargetName, name: &str, action: Action) -> Self {
        let mut plan = Self {
            name: name.into(),
            target,
            action,
            detail: vec![],
            error: None,
            before: None,
            source: None,
            registry: None,
        };
        if let Err(e) = plan.prepare(root) {
            plan.error = Some(format!("{e:#}"));
        }
        plan
    }
    fn prepare(&mut self, root: &Path) -> anyhow::Result<()> {
        crate::core::validate::validate_skill_name(&self.name)?;
        let scope = Scope::new(root, self.target, &self.name)?;
        let source = get_catalog_skill_dir(&self.name);
        if self.target.spec().uses_config_skill_registry {
            let path = location(root, self.target, &self.name);
            crate::adapters::grok::skill_paths(&path)?;
            self.registry = Some(registry_fields(&crate::storage::read_value(&path)?));
            if self.action == Action::Add
                && !crate::adapters::grok::is_skill_path_registered(
                    &path,
                    &get_catalog_skills_dir().display().to_string(),
                )?
            {
                self.detail
                    .push("初回登録はカタログ全体を有効にします。".into());
            }
            if self.action == Action::Add && !source.join("SKILL.md").is_file() {
                bail!("カタログにありません");
            }
            self.detail.push(format!("設定  {}", path.display()));
            return Ok(());
        }
        check_destination(&scope, false)?;
        self.before = tree(&scope.destination, false)?;
        check_placement_type(self.before.as_ref(), true)?;
        match self.action {
            Action::Remove => {
                if self.before.is_none() {
                    bail!("配布先が見つかりません");
                }
                self.detail.push(format!(
                    "{}を削除  {}",
                    if scope.destination.is_symlink() {
                        "リンク"
                    } else {
                        "フォルダ"
                    },
                    scope.destination.display()
                ));
            }
            Action::Add | Action::Update => {
                if self.action == Action::Add && self.before.is_some() {
                    bail!("既存の配布先は上書きしません");
                }
                check_source(&scope, &source)?;
                if !source.join("SKILL.md").is_file() {
                    bail!("SKILL.md がありません");
                }
                let desired = tree(&source, true)?.context("配布元がありません")?;
                if self.action == Action::Update {
                    let before = self.before.as_ref().context("配布先がありません")?;
                    check_placement_type(Some(before), false)?;
                    self.detail = diff(&scope.destination, &source, before, &desired);
                    if let Some(reason) =
                        conflict(Some(before), baseline(&scope)?.as_ref(), &desired)
                    {
                        bail!("{reason}");
                    }
                }
                self.source = Some(desired);
            }
        }
        Ok(())
    }
    pub fn apply(
        &self,
        root: &Path,
        previous: Option<&Receipt>,
    ) -> anyhow::Result<Option<Receipt>> {
        if let Some(error) = &self.error {
            bail!("{error}");
        }
        let name = &self.name;
        let target = self.target;
        let path = location(root, target, name);
        let restore = if target.spec().uses_config_skill_registry {
            if self.action == Action::Update {
                return Ok(None);
            }
            let dir = get_catalog_skills_dir();
            let adding = self.action == Action::Add;
            if adding && !get_catalog_skill_dir(name).join("SKILL.md").is_file() {
                bail!("配布元がありません");
            }
            update_value(&path, |v| {
                let before = registry_fields(v);
                // Each item in a batch observes the preceding write to this registry.
                let expected = match previous {
                    Some(Receipt {
                        path: prior,
                        restore: Restore::Registry { after, .. },
                        ..
                    }) if prior == &path => Some(after),
                    _ => self.registry.as_ref(),
                };
                if expected != Some(&before) {
                    bail!("確認後に登録内容が変わりました");
                }
                let skills = object_at(v, "skills")?;
                if adding {
                    let paths = skills
                        .entry("paths")
                        .or_insert_with(|| json!([]))
                        .as_array_mut()
                        .context("Invalid skills.paths")?;
                    if !crate::adapters::grok::is_skill_path_registered(
                        &path,
                        &dir.display().to_string(),
                    )? {
                        paths.push(json!(dir));
                    }
                }
                let disabled = skills
                    .entry("disabled")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .context("Invalid skills.disabled")?;
                if adding {
                    disabled.retain(|v| v != name);
                } else if !disabled.contains(&json!(name)) {
                    disabled.push(json!(name));
                }
                let after = registry_fields(v);
                Ok(Restore::Registry { before, after })
            })?
        } else {
            let scope = Scope::new(root, target, name)?;
            check_destination(&scope, false)?;
            let _lock = FileLock::acquire(&resource_lock_path(&scope.destination))?;
            check_destination(&scope, false)?;
            let current = tree(&scope.destination, false)?;
            if current != self.before {
                bail!("確認後に配布先が変わりました");
            }
            let previous = baseline(&scope)?;
            if self.action == Action::Remove {
                let restore = if scope.destination.is_symlink() {
                    Restore::Link {
                        before: Some(fs::read_link(&scope.destination)?),
                        after: None,
                    }
                } else {
                    Restore::Copy(save_backup(
                        &scope,
                        "removal",
                        current.as_ref(),
                        None,
                        previous.as_ref(),
                    )?)
                };
                commit_payload(&scope, None, current.as_ref(), None)?;
                restore
            } else {
                let source = get_catalog_skill_dir(name);
                check_source(&scope, &source)?;
                let desired = tree(&source, true)?.context("配布元がありません")?;
                if Some(&desired) != self.source.as_ref() {
                    bail!("確認後に配布元が変わりました");
                }
                if let Some(reason) = conflict(current.as_ref(), previous.as_ref(), &desired) {
                    bail!("{reason}");
                }
                if current.as_ref() == Some(&desired) {
                    return Ok(None);
                }
                let mode = if self.action == Action::Update {
                    SkillPlacementMode::Copy
                } else {
                    default_placement_mode(root)
                };
                let id = install_payload(
                    &scope,
                    &source,
                    mode,
                    &desired,
                    current.as_ref(),
                    previous.as_ref(),
                    true,
                )?;
                if let Some(id) = id {
                    Restore::Copy(id)
                } else {
                    Restore::Link {
                        before: None,
                        after: Some(fs::read_link(&scope.destination)?),
                    }
                }
            }
        };
        Ok(Some(Receipt {
            name: name.clone(),
            target: target.to_string(),
            action: self.action,
            path,
            restore,
        }))
    }
}

fn registry_fields(v: &Value) -> Value {
    json!({"paths":v["skills"]["paths"],"disabled":v["skills"]["disabled"]})
}

impl Receipt {
    pub fn undo(&self, root: &Path, target: TargetName) -> anyhow::Result<()> {
        if self.target != target.to_string() || self.path != location(root, target, &self.name) {
            bail!("配布先が変わりました");
        }
        let scope = Scope::new(root, target, &self.name)?;
        match &self.restore {
            Restore::Copy(id) => {
                restore_skill_backup(root, &self.name, id, target, false, false)?;
            }
            Restore::Registry { before, after } => {
                if !target.spec().uses_config_skill_registry {
                    bail!("対象外の設定です");
                }
                update_value(&self.path, |v| {
                    if registry_fields(v) != *after {
                        bail!("操作後に登録内容が変わりました");
                    }
                    let skills = object_at(v, "skills")?;
                    for key in ["paths", "disabled"] {
                        if before[key].is_null() {
                            skills.remove(key);
                        } else {
                            skills.insert(key.into(), before[key].clone());
                        }
                    }
                    Ok(())
                })?;
            }
            Restore::Link { before, after } => {
                let _lock = FileLock::acquire(&resource_lock_path(&scope.destination))?;
                check_destination(&scope, false)?;
                let current = tree(&scope.destination, false)?;
                if let Some(expected) = after {
                    if fs::read_link(&scope.destination).ok().as_ref() != Some(expected) {
                        bail!("リンク先が変わりました");
                    }
                    commit_payload(&scope, None, current.as_ref(), None)?;
                } else {
                    if current.is_some() {
                        bail!("配布先が再作成されています");
                    }
                    let parent = scope.destination.parent().context("Missing parent")?;
                    fs::create_dir_all(parent)?;
                    let stage = DisposableDirectory::new(parent)?;
                    let link = stage.path().join("link");
                    create_dir_link(before.as_ref().context("Missing link")?, &link)?;
                    commit_payload(&scope, Some(&link), None, None)?;
                }
            }
        }
        Ok(())
    }
}

fn diff(old: &Path, new: &Path, before: &Tree, after: &Tree) -> Vec<String> {
    let mut lines = vec![];
    let delta = changes(Some(before), Some(after));
    for (key, label) in [("added", "追加"), ("removed", "削除"), ("modified", "変更")] {
        for name in delta[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if name.is_empty() {
                continue;
            }
            lines.push(format!("{label}  {name}"));
            if lines.len() > 500 {
                lines.push("以降の差分は省略しました".into());
                return lines;
            }
            let read = |base: &Path, entries: &Tree| -> Option<String> {
                let Some(entry) = entries.get(name) else {
                    return Some(String::new());
                };
                let path = base.join(name);
                if entry.kind != "file" || fs::symlink_metadata(&path).ok()?.len() > 65536 {
                    return None;
                }
                let text = fs::read_to_string(path).ok()?;
                if text.contains('\0') {
                    return None;
                }
                Some(crate::core::operations::redact_text(&text))
            };
            let (Some(a), Some(b)) = (read(old, before), read(new, after)) else {
                lines.push("  本文は表示対象外です（大きなファイル、バイナリなど）".into());
                continue;
            };
            let a: Vec<_> = a.lines().collect();
            let b: Vec<_> = b.lines().collect();
            let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
            let suffix = a[prefix..]
                .iter()
                .rev()
                .zip(b[prefix..].iter().rev())
                .take_while(|(x, y)| x == y)
                .count();
            text_changes(
                &mut lines,
                &a[prefix..a.len() - suffix],
                &b[prefix..b.len() - suffix],
                prefix,
            );
        }
    }
    lines
}

// Bounded LCS keeps unchanged lines between separate edits out of the diff.
// For large replacements show the changed block without allocating a quadratic table.
fn text_changes(out: &mut Vec<String>, old: &[&str], new: &[&str], prefix: usize) {
    let stride = new.len() + 1;
    let cells = (old.len() + 1).saturating_mul(stride);
    let mut lengths = vec![];
    if cells <= 500_000 {
        lengths.resize(cells, 0u32);
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                let k = i * stride + j;
                lengths[k] = if old[i] == new[j] {
                    1 + lengths[k + stride + 1]
                } else {
                    lengths[k + stride].max(lengths[k + 1])
                };
            }
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut hunk = true;
    let start = out.len();
    while i < old.len() || j < new.len() {
        if out.len() - start >= 120 {
            out.push("  … 残りの行を省略".into());
            break;
        }
        if i < old.len() && j < new.len() && old[i] == new[j] {
            i += 1;
            j += 1;
            hunk = true;
            continue;
        }
        if hunk {
            out.push(format!("@@ -{} +{} @@", prefix + i + 1, prefix + j + 1));
            hunk = false;
        }
        let k = i * stride + j;
        let (sign, line) = if j == new.len()
            || (i < old.len() && (lengths.is_empty() || lengths[k + stride] >= lengths[k + 1]))
        {
            i += 1;
            ("-", old[i - 1])
        } else {
            j += 1;
            ("+", new[j - 1])
        };
        let mut chars = line.chars().filter(|c| !c.is_control());
        let text: String = chars.by_ref().take(240).collect();
        out.push(format!(
            "{sign} {text}{}",
            if chars.next().is_some() { "…" } else { "" }
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(old: &[&str], new: &[&str], prefix: usize) -> Vec<String> {
        let mut out = Vec::new();
        text_changes(&mut out, old, new, prefix);
        out
    }

    #[test]
    fn text_changes_split_hunks_around_unchanged_lines() {
        assert_eq!(
            lines(&["a", "same", "b"], &["A", "same", "b", "c"], 10),
            ["@@ -11 +11 @@", "- a", "+ A", "@@ -14 +14 @@", "+ c"]
        );
        assert!(lines(&["same"], &["same"], 0).is_empty());
    }

    #[test]
    fn text_changes_are_bounded_and_strip_control_characters() {
        let old = vec!["x"; 500];
        let output = lines(&old, &[], 0);
        assert_eq!(output.len(), 121);
        assert!(output.last().unwrap().contains("省略"));
        let long = format!("\u{1b}{}", "y".repeat(241));
        assert_eq!(
            lines(&[], &[&long], 0)[1],
            format!("+ {}…", "y".repeat(240))
        );
    }
}
