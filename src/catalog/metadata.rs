use crate::paths::get_skills_metadata_path;
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkillMetadataEntry {
    #[serde(flatten)]
    pub extra: HashMap<String, toml::Value>,
    #[serde(rename = "displayName", skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    #[serde(rename = "sourceType", skip_serializing_if = "Option::is_none")]
    pub source_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deprecated: Option<bool>,
    #[serde(rename = "sourceUrl", skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(rename = "sourceKind", skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    #[serde(rename = "sourceRef", skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked: Option<bool>,
    #[serde(rename = "installedAt", skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<String>,
    #[serde(rename = "upstreamCheckedAt", skip_serializing_if = "Option::is_none")]
    pub upstream_checked_at: Option<String>,
    /// An explicit empty list is kept apart from an absent one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkillsMetadataFile {
    #[serde(flatten)]
    pub extra: HashMap<String, toml::Value>,
    #[serde(default)]
    pub skills: HashMap<String, SkillMetadataEntry>,
}

pub fn load_skills_metadata() -> anyhow::Result<SkillsMetadataFile> {
    let path = get_skills_metadata_path();
    if !path.exists() {
        return Ok(SkillsMetadataFile::default());
    }
    let content = fs::read_to_string(&path).context("Failed to read skills-metadata.toml")?;
    let data: SkillsMetadataFile =
        toml::from_str(&content).context("Invalid skills-metadata.toml")?;
    Ok(data)
}

pub fn update_skill_metadata<T>(
    id: &str,
    update: impl FnOnce(&mut SkillMetadataEntry) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    crate::storage::update_value(&get_skills_metadata_path(), |value| {
        let entry = crate::storage::object_at(value, "skills")?
            .entry(id)
            .or_insert_with(|| serde_json::json!({}));
        let mut typed: SkillMetadataEntry = serde_json::from_value(entry.clone())
            .with_context(|| format!("Invalid metadata for skill {id}"))?;
        let result = update(&mut typed)?;
        *entry = serde_json::to_value(typed)?;
        Ok(result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_keeps_unknown_fields_and_explicit_empty_values() {
        let stored: toml::Value = toml::from_str(
            r#"
            pinned = false
            tags = []
            reviewed = 2026-01-02T03:04:05Z
            rating = 4.5
            [custom]
            nested = [1, "two"]
            "#,
        )
        .unwrap();
        let stored = serde_json::to_value(stored).unwrap();
        let entry: SkillMetadataEntry = serde_json::from_value(stored.clone()).unwrap();
        assert_eq!(entry.pinned, Some(false));
        assert_eq!(entry.tags, Some(Vec::new()));
        assert_eq!(serde_json::to_value(entry).unwrap(), stored);
    }
}
