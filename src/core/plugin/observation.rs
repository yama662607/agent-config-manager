//! Native listing validation and ownership checks shared by install and verification.
use super::{protocol::Protocol, validate_plugin_id, MARKETPLACE};
use crate::core::provider_command::bounded_provider_command;
use crate::paths::{expand_home, get_catalog_dir, is_home_scope};
use crate::types::TargetName;
use anyhow::{bail, Context};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Clone)]
pub(crate) struct Listing {
    entries: Vec<Value>,
}

fn parse_listing(target: TargetName, raw: &str) -> anyhow::Result<Listing> {
    if target.provider() == TargetName::Antigravity && raw.trim() == "No imported plugins." {
        return Ok(Listing {
            entries: Vec::new(),
        });
    }
    let value: Value = serde_json::from_str(raw)
        .context("Provider returned an unsupported plugin list representation")?;
    let protocol = Protocol::for_target(target);
    let entries = protocol
        .entries(&value)
        .context("Provider plugin list has an unsupported schema")?;
    for entry in entries {
        let name_key = protocol.identity_key;
        if entry
            .get(name_key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            bail!("Provider plugin list contains an entry without a valid identity");
        }
        match target.provider() {
            TargetName::Claude => {
                if !matches!(
                    entry.get("scope").and_then(Value::as_str),
                    Some("user" | "project" | "local" | "managed")
                ) {
                    bail!("Claude plugin list contains an unknown scope");
                }
                if matches!(entry["scope"].as_str(), Some("project" | "local"))
                    && entry.get("projectPath").and_then(Value::as_str).is_none()
                {
                    bail!("Claude project installation has no projectPath");
                }
            }
            TargetName::Codex => {
                if entry
                    .get("marketplaceName")
                    .and_then(Value::as_str)
                    .is_none()
                    || entry.get("installed").and_then(Value::as_bool) != Some(true)
                {
                    bail!("Codex installed entry does not confirm marketplace and installation");
                }
            }
            TargetName::Grok => {
                if entry.get("status").and_then(Value::as_str) != Some("installed") {
                    bail!("Grok plugin list contains an unknown installation status");
                }
            }
            TargetName::Antigravity | TargetName::DeepSeek => {}
            TargetName::Profile(_) => unreachable!(),
        }
        if entry
            .get("enabled")
            .is_some_and(|v| !v.is_boolean() && !v.is_null())
        {
            bail!("Provider enabled state has an unsupported type");
        }
    }
    Ok(Listing {
        entries: entries.clone(),
    })
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left.is_absolute() && right.is_absolute() && left == right,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ObservedState {
    Unknown,
    Missing,
    Disabled,
    Installed,
}

/// What a provider's own listing says about one plugin.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub state: ObservedState,
    /// `None` when the provider's answer does not settle it.
    pub installed: Option<bool>,
    pub enabled: Option<bool>,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    identity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate_present: Option<bool>,
}

impl Observation {
    pub(crate) fn new(state: ObservedState, installed: Option<bool>, reason: &str) -> Self {
        Self {
            state,
            installed,
            enabled: None,
            reason: reason.into(),
            identity: None,
            candidate_present: None,
        }
    }
}

pub(crate) fn observe(root: &Path, id: &str, target: TargetName, listing: &Listing) -> Observation {
    let selector = format!("{id}@{MARKETPLACE}");
    let expected_source = get_catalog_dir().join("marketplace/plugins").join(id);
    let mut matches = Vec::new();
    let mut ambiguous = false;
    for entry in &listing.entries {
        let matches_identity = match target.provider() {
            TargetName::Claude => {
                if entry["id"] != selector {
                    continue;
                }
                let expected_scope = if is_home_scope(root) {
                    "user"
                } else {
                    "project"
                };
                if entry["scope"] != expected_scope {
                    continue;
                }
                if expected_scope == "project"
                    && !same_path(&expand_home(entry["projectPath"].as_str().unwrap()), root)
                {
                    continue;
                }
                true
            }
            TargetName::Codex => {
                if entry["pluginId"] != selector {
                    continue;
                }
                if entry["marketplaceName"] != MARKETPLACE
                    || entry.get("name").is_some_and(|name| name != id)
                {
                    ambiguous = true;
                    continue;
                }
                true
            }
            TargetName::Grok => {
                if entry["name"] != id {
                    continue;
                }
                // ACM installs Grok plugins by local source, not marketplace selector.
                let source = entry.get("source").and_then(Value::as_str);
                if source.is_some_and(|source| same_path(&expand_home(source), &expected_source)) {
                    true
                } else {
                    ambiguous = true;
                    continue;
                }
            }
            TargetName::Antigravity | TargetName::DeepSeek => {
                if entry["name"] == id {
                    ambiguous = true;
                }
                continue;
            }
            TargetName::Profile(_) => unreachable!(),
        };
        if matches_identity {
            matches.push(entry);
        }
    }
    if ambiguous || matches.len() > 1 {
        return Observation {
            candidate_present: Some(true),
            ..Observation::new(ObservedState::Unknown, None, "Native listing contains an ambiguous same-name/source/scope identity; ACM records were retained")
        };
    }
    let Some(entry) = matches.first() else {
        return Observation::new(
            ObservedState::Missing,
            Some(false),
            "Successful complete provider listing contains no matching installation",
        );
    };
    let enabled = entry.get("enabled").and_then(Value::as_bool);
    let state = if enabled == Some(false) {
        ObservedState::Disabled
    } else {
        ObservedState::Installed
    };
    let reason = if enabled.is_some() {
        "Native provider confirmed identity and enabled state"
    } else {
        "Native provider confirmed installation; enabled state is not exposed by this listing"
    };
    Observation {
        enabled,
        identity: Some(selector),
        ..Observation::new(state, Some(true), reason)
    }
}

/// A targeted ownership check for an installer that reports an existing local deployment.
pub(crate) fn observe_provider_plugin(
    root: &Path,
    id: &str,
    target: TargetName,
) -> anyhow::Result<Observation> {
    validate_plugin_id(id)?;
    Ok(observe(root, id, target, &list_plugins(root, target)?))
}

pub(crate) fn list_plugins(root: &Path, target: TargetName) -> anyhow::Result<Listing> {
    let raw = bounded_provider_command(
        target,
        root,
        &["plugin".into(), "list".into(), "--json".into()],
    )?;
    parse_listing(target, &raw)
}

pub(crate) fn marketplace_source_matches(
    root: &Path,
    target: TargetName,
    expected: &Path,
) -> anyhow::Result<bool> {
    let raw = bounded_provider_command(
        target,
        root,
        &[
            "plugin".into(),
            "marketplace".into(),
            "list".into(),
            "--json".into(),
        ],
    )?;
    let value: Value = serde_json::from_str(&raw)
        .context("Cannot verify the existing marketplace source: unsupported JSON")?;
    let entries = match target.provider() {
        TargetName::Codex => value.get("marketplaces").and_then(Value::as_array),
        TargetName::Claude | TargetName::Grok => value.as_array(),
        TargetName::Antigravity | TargetName::DeepSeek => None,
        TargetName::Profile(_) => unreachable!(),
    }
    .context("Cannot verify the existing marketplace source: unsupported schema")?;
    if matches!(target.provider(), TargetName::Claude | TargetName::Codex)
        && entries
            .iter()
            .filter(|entry| entry["name"] == MARKETPLACE)
            .count()
            != 1
    {
        return Ok(false);
    }
    let mut matches = 0;
    for entry in entries {
        let source = match target.provider() {
            TargetName::Claude
                if entry["name"] == MARKETPLACE && entry["source"] == "directory" =>
            {
                entry.get("path").and_then(Value::as_str)
            }
            TargetName::Codex
                if entry["name"] == MARKETPLACE
                    && entry["marketplaceSource"]["sourceType"] == "local" =>
            {
                entry["marketplaceSource"]
                    .get("source")
                    .and_then(Value::as_str)
            }
            TargetName::Grok if entry["kind"] == "local" => {
                entry["source"].get("path").and_then(Value::as_str)
            }
            _ => None,
        };
        if source.is_some_and(|source| same_path(&expand_home(source), expected)) {
            matches += 1;
        }
    }
    Ok(matches == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_listings_accept_known_schemas_and_reject_the_rest() {
        use TargetName::*;
        for (target, raw, count) in [
            (
                Claude,
                r#"[{"id":"a@acm","scope":"user","enabled":true}]"#,
                1,
            ),
            (
                Codex,
                r#"{"installed":[{"pluginId":"a@acm","marketplaceName":"acm","installed":true}]}"#,
                1,
            ),
            (
                Grok,
                r#"[{"name":"a","status":"installed","enabled":null}]"#,
                1,
            ),
            (Antigravity, r#"{"imports":[{"name":"a"}]}"#, 1),
            (Antigravity, "No imported plugins.\n", 0),
            (DeepSeek, "[]", 0),
        ] {
            let listing = parse_listing(target, raw).unwrap();
            assert_eq!(listing.entries.len(), count, "{target}: {raw}");
        }
        for (target, raw) in [
            (Claude, "not json"),
            (Claude, "{}"),
            (Claude, r#"[{"id":"","scope":"user"}]"#),
            (Claude, r#"[{"id":"a","scope":"elsewhere"}]"#),
            (Claude, r#"[{"id":"a","scope":"project"}]"#),
            (Claude, r#"[{"id":"a","scope":"user","enabled":"yes"}]"#),
            (
                Codex,
                r#"{"installed":[{"pluginId":"a","installed":true}]}"#,
            ),
            (
                Codex,
                r#"{"installed":[{"pluginId":"a","marketplaceName":"m","installed":false}]}"#,
            ),
            (Grok, r#"[{"name":"a","status":"pending"}]"#),
            (Grok, "No imported plugins."),
        ] {
            assert!(parse_listing(target, raw).is_err(), "{target}: {raw}");
        }
    }
}
