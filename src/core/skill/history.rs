//! Named skill sets and machine-local undo. Both share locks with earlier versions.
use super::deployment::tracked::Receipt;
use crate::paths::{get_tui_history_path, get_tui_state_path};
use crate::storage::{lock_value, object_at, read_value, update_value, write_value};
use crate::types::TargetName;
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub(crate) type Sets = BTreeMap<String, BTreeSet<String>>;

pub(crate) fn sets() -> anyhow::Result<Sets> {
    Ok(serde_json::from_value(
        read_value(&get_tui_state_path())?
            .get("sets")
            .cloned()
            .unwrap_or(json!({})),
    )?)
}

pub(crate) fn write_set(
    name: &str,
    expected: Option<&BTreeSet<String>>,
    replacement: Option<&BTreeSet<String>>,
) -> anyhow::Result<()> {
    let expected = expected.map(|s| json!(s));
    update_value(&get_tui_state_path(), |v| {
        let sets = object_at(v, "sets")?;
        if sets.get(name) != expected.as_ref() {
            bail!("セットが変更されました。再度開いてください");
        }
        match replacement {
            Some(set) => sets.insert(name.to_owned(), json!(set)),
            None => sets.remove(name),
        };
        Ok(())
    })
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Group {
    pub time: String,
    pub items: Vec<Receipt>,
    #[serde(default)]
    pub undone: bool,
    #[serde(default)]
    pub restored: Vec<usize>,
}

pub(crate) fn scope(root: &Path) -> String {
    root.canonicalize()
        .unwrap_or_else(|_| root.to_path_buf())
        .display()
        .to_string()
}

fn groups(v: &Value, key: &str) -> anyhow::Result<Vec<Group>> {
    match v.get(key) {
        None => Ok(vec![]),
        Some(data) => Ok(serde_json::from_value(data.clone())?),
    }
}

pub(crate) fn load(root: &Path) -> anyhow::Result<Vec<Group>> {
    groups(&read_value(&get_tui_history_path())?, &scope(root))
}

pub(crate) fn record(root: &Path, items: Vec<Receipt>) -> anyhow::Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let key = scope(root);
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

pub(crate) struct UndoResult {
    pub name: String,
    pub target: String,
    pub result: anyhow::Result<()>,
}

fn restore_items(root: &Path, group: &mut Group, targets: &[TargetName]) -> Vec<UndoResult> {
    let mut results = vec![];
    for (i, item) in group.items.iter().enumerate().rev() {
        if group.restored.contains(&i) {
            continue;
        }
        let result = targets
            .iter()
            .find(|t| t.as_str() == item.target)
            .context("現在の配布先にありません")
            .and_then(|&target| item.undo(root, target));
        if result.is_ok() {
            group.restored.push(i);
        }
        results.push(UndoResult {
            name: item.name.clone(),
            target: item.target.clone(),
            result,
        });
    }
    group.undone = group.restored.len() == group.items.len();
    results
}

pub(crate) fn undo_latest(
    root: &Path,
    expected: &Group,
    targets: &[TargetName],
) -> anyhow::Result<Vec<UndoResult>> {
    // Hold the same lock through validation, restoration and the history write.
    // Releasing it between steps could let another undo replay a receipt.
    let key = scope(root);
    let path = get_tui_history_path();
    let _lock = lock_value(&path)?;
    let mut state = read_value(&path)?;
    let mut log = groups(&state, &key)?;
    let group = log
        .iter_mut()
        .find(|g| !g.undone)
        .context("履歴が変更されました")?;
    if json!(group) != json!(expected) {
        bail!("履歴が変更されました。再確認してください");
    }
    let results = restore_items(root, group, targets);
    let updated = serde_json::to_value(log)?;
    if state[key.as_str()] != updated {
        state[key] = updated;
        write_value(&path, &state)?;
    }
    Ok(results)
}
