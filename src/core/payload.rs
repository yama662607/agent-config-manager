//! What counts as the content of a skill or plugin directory.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::{DirEntry, WalkDir};

/// Version control data and Finder metadata inside a directory are never part of its payload.
pub fn is_payload(entry: &DirEntry) -> bool {
    entry.depth() == 0
        || ![".git", ".DS_Store"]
            .iter()
            .any(|name| entry.file_name() == *name)
}

/// Every payload file under `dir`, following links, in path order.
pub fn payload_files(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in WalkDir::new(dir)
        .follow_links(true)
        .into_iter()
        .filter_entry(is_payload)
    {
        let entry = entry?;
        if entry.file_type().is_file() {
            files.push(entry.into_path());
        }
    }
    files.sort();
    Ok(files)
}

/// Relative path to content hash. Permissions and empty directories do not count.
pub fn file_digests(dir: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    payload_files(dir)?
        .into_iter()
        .map(|file| {
            let name = file.strip_prefix(dir)?.to_string_lossy().into_owned();
            Ok((name, format!("{:x}", Sha256::digest(fs::read(&file)?))))
        })
        .collect()
}

pub fn directory_changes(before: Option<&Path>, after: Option<&Path>) -> anyhow::Result<Value> {
    let digests = |dir: Option<&Path>| match dir.filter(|dir| dir.is_dir()) {
        Some(dir) => file_digests(dir),
        None => Ok(BTreeMap::new()),
    };
    let before = digests(before)?;
    let after = digests(after)?;
    let added: Vec<_> = after
        .keys()
        .filter(|key| !before.contains_key(*key))
        .collect();
    let removed: Vec<_> = before
        .keys()
        .filter(|key| !after.contains_key(*key))
        .collect();
    let modified: Vec<_> = after
        .iter()
        .filter(|(key, value)| before.get(*key).is_some_and(|old| old != *value))
        .map(|(key, _)| key)
        .collect();
    Ok(json!({"added":added,"modified":modified,"removed":removed}))
}
