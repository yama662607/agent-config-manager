use super::validate_plugin_id;
use crate::paths::{get_catalog_dir, is_home_scope};
use crate::storage::{object_at, read_value, update_value};
use crate::types::TargetName;
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// TOML non-finite floats become JSON null. A present verifiedAt, even
// if malformed, must not be treated as a never-verified installation.
fn present<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

// Legacy fields have no fixed schema. In particular, provenance must be
// validated when resolving a source, without preventing inspection or repair.
#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct PluginMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    native_installations: Option<BTreeMap<String, NativeInstallation>>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) installed_for: Option<Value>,
    #[serde(flatten)]
    pub(crate) source: SourceMetadata,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct SourceMetadata {
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(crate) skills: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) source_name: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(crate) source_path: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) source_app: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) source_app_version: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(crate) source_digest: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) version: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) name: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) description: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) mcps: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) installed_at: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub(super) updated_at: Option<Value>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct NativeInstallation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activation_pending: Option<bool>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub target: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub root: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub deployed_digest: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub verification_state: Option<Value>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub verified_enabled_known: Option<Value>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}

impl NativeInstallation {
    pub fn recorded_enabled(&self) -> bool {
        self.enabled.unwrap_or(self.verified_at.is_none())
    }
    pub fn begin_install(&mut self, target: TargetName, root: &Path) {
        self.target = Some(json!(target));
        self.root = Some(json!(crate::paths::format_home_path(root)));
        if self.installed_at.is_none() {
            self.installed_at = Some(json!(chrono::Utc::now().to_rfc3339()));
        }
        self.activation_pending = Some(true);
        self.enabled = None;
        self.deployed_digest = None;
        self.verified_at = None;
        self.verification_state = None;
        self.verified_enabled_known = None;
    }
}

impl PluginMetadata {
    pub(crate) fn parse(value: &Value) -> anyhow::Result<Self> {
        validate_plugin_metadata_value(value)?;
        Ok(Self::deserialize(value)?)
    }
    pub(crate) fn installation(&self, key: &str) -> Option<&NativeInstallation> {
        self.native_installations.as_ref()?.get(key)
    }
    pub(crate) fn installations_mut(&mut self) -> &mut BTreeMap<String, NativeInstallation> {
        self.native_installations.get_or_insert_with(BTreeMap::new)
    }
    pub(crate) fn recorded(&self, root: &Path, target: TargetName, key: &str) -> bool {
        self.installation(key).is_some()
            || (legacy_home_applies(root, target)
                && self
                    .installed_for
                    .as_ref()
                    .and_then(Value::as_array)
                    .is_some_and(|values| values.contains(&json!(target))))
    }
    pub(crate) fn has_installations(&self) -> bool {
        self.native_installations
            .as_ref()
            .is_some_and(|m| !m.is_empty())
            || self
                .installed_for
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(|v| !v.is_empty())
    }
    pub(crate) fn forget(&mut self, root: &Path, target: TargetName, key: &str) {
        if let Some(installs) = self.native_installations.as_mut() {
            installs.remove(key);
        }
        if legacy_home_applies(root, target) {
            if let Some(legacy) = self.installed_for.as_mut().and_then(Value::as_array_mut) {
                legacy.retain(|v| v != &json!(target));
            }
        }
    }
}

pub fn metadata_path() -> PathBuf {
    get_catalog_dir().join("plugins-metadata.toml")
}

pub fn plugin_metadata(id: &str) -> anyhow::Result<Value> {
    Ok(serde_json::to_value(load_plugin_metadata(id)?)?)
}

pub(crate) fn load_plugin_metadata(id: &str) -> anyhow::Result<PluginMetadata> {
    validate_plugin_id(id)?;
    let metadata = read_value(&metadata_path())?;
    let Some(plugins) = metadata.get("plugins") else {
        return Ok(PluginMetadata::default());
    };
    let plugins = plugins
        .as_object()
        .context("Plugin metadata plugins must be an object")?;
    plugins
        .get(id)
        .map(PluginMetadata::parse)
        .transpose()
        .map(Option::unwrap_or_default)
}

fn validate_plugin_metadata_value(value: &Value) -> anyhow::Result<()> {
    value
        .as_object()
        .context("Plugin metadata entry must be an object")?;
    if let Some(installations) = value.get("nativeInstallations") {
        for installation in installations
            .as_object()
            .context("nativeInstallations must be an object")?
            .values()
        {
            let installation = installation
                .as_object()
                .context("Native installation record must be an object")?;
            for field in ["enabled", "activationPending"] {
                if installation
                    .get(field)
                    .is_some_and(|value| !value.is_boolean())
                {
                    bail!("Native installation {field} must be a boolean");
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn update_metadata<T>(
    id: &str,
    update: impl FnOnce(&mut PluginMetadata) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    edit_entry(id, PluginMetadata::parse, update)
}

// Source-only edits must preserve even unrecognized installation formats.
pub(super) fn update_source<T>(
    id: &str,
    update: impl FnOnce(&mut SourceMetadata) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    edit_entry(id, |value| Ok(SourceMetadata::deserialize(value)?), update)
}

fn edit_entry<M: Serialize, T>(
    id: &str,
    parse: impl FnOnce(&Value) -> anyhow::Result<M>,
    update: impl FnOnce(&mut M) -> anyhow::Result<T>,
) -> anyhow::Result<T> {
    update_value(&metadata_path(), |value| {
        let entry = object_at(value, "plugins")?
            .entry(id)
            .or_insert_with(|| json!({}));
        entry
            .as_object()
            .context("Plugin metadata entry must be an object")?;
        let mut typed = parse(entry)?;
        let result = update(&mut typed)?;
        *entry = serde_json::to_value(typed)?;
        Ok(result)
    })
}

pub(crate) fn installation_key(root: &Path, target: TargetName) -> String {
    if !target.spec().supports_project_plugins || is_home_scope(root) {
        if let TargetName::Profile(instance) = target {
            return format!("{target}:home:{}", instance.home_dir.display());
        }
        let default_dir = target
            .spec()
            .relocatable_home
            .map(|home| crate::paths::home_dir().join(home.default_dir));
        match crate::paths::provider_home_override(target) {
            Some(dir) if Some(&dir) != default_dir.as_ref() => {
                format!("{target}:home:{}", dir.display())
            }
            _ => format!("{target}:home"),
        }
    } else {
        format!("{target}:{}", root.display())
    }
}

/// Legacy records have no profile or alternate-home identity; they describe only
/// the historical built-in home and must never be attributed to another account.
pub(crate) fn legacy_home_applies(root: &Path, target: TargetName) -> bool {
    is_home_scope(root)
        && !matches!(target, TargetName::Profile(_))
        && installation_key(root, target) == format!("{target}:home")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_edits_preserve_unknown_and_empty_fields() {
        for original in [
            json!({}),
            json!({"installedFor":[],"nativeInstallations":{},"skills":[]}),
            json!({"sourcePath": 42, "future":{"tags":[]}, "nativeInstallations":{"x":{"enabled":false,"future":[2]}}}),
        ] {
            let mut entry = PluginMetadata::parse(&original).unwrap();
            assert_eq!(serde_json::to_value(&entry).unwrap(), original);
            if let Some(record) = entry.installations_mut().get_mut("x") {
                record.enabled = Some(true);
                let mut expected = original;
                expected["nativeInstallations"]["x"]["enabled"] = json!(true);
                assert_eq!(serde_json::to_value(entry).unwrap(), expected);
            }
        }
    }

    #[test]
    fn verification_without_an_enabled_flag_does_not_grant_activation() {
        for (value, expected) in [
            (json!({}), true),
            (json!({"verifiedAt":"now"}), false),
            (
                serde_json::to_value(toml::from_str::<toml::Value>("verifiedAt = nan").unwrap())
                    .unwrap(),
                false,
            ),
            (json!({"verifiedAt":"now","enabled":true}), true),
            (json!({"enabled":false}), false),
        ] {
            let record: NativeInstallation = serde_json::from_value(value).unwrap();
            assert_eq!(record.recorded_enabled(), expected);
        }
        for field in ["enabled", "activationPending"] {
            let invalid = json!({"nativeInstallations":{"x":{field:"yes"}}});
            assert!(PluginMetadata::parse(&invalid)
                .err()
                .unwrap()
                .to_string()
                .contains(field));
        }
    }
    #[test]
    fn source_updates_leave_unknown_native_formats_alone() {
        let value = json!({"nativeInstallations": ["future"], "installedFor": [], "sourceName": "old", "custom": true});
        let mut source = SourceMetadata::deserialize(&value).unwrap();
        source.source_name = Some(json!("new"));
        let mut expected = value;
        expected["sourceName"] = json!("new");
        assert_eq!(serde_json::to_value(source).unwrap(), expected);
    }
}
