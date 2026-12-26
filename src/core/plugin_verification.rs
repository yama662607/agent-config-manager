//! Explicit, bounded observation of native plugin state. Observations never activate plugins.
use super::operations::OperationFailure;
use super::plugin::{
    catalog_plugin_ids, installation_key, legacy_home_applies, native_operation_lock,
    parse_plugin_dir, plugin_metadata, update_metadata, validate_plugin_id, MARKETPLACE,
};
use super::process::{run_bounded, Limits};
use super::redact::redact_text;
use crate::paths::{
    expand_home, format_home_path, get_catalog_dir, get_catalog_plugin_dir, is_home_scope,
    read_acm_config,
};
use crate::storage::object_at;
use crate::types::TargetName;
use anyhow::{bail, Context};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub fn provider_executable(target: TargetName) -> anyhow::Result<PathBuf> {
    let variable = format!("ACM_{}_BIN", target.provider().as_str().to_uppercase());
    if let Some(path) = std::env::var_os(&variable) {
        if path.is_empty() {
            bail!("{variable} must name an executable");
        }
        return Ok(expand_home(&path.to_string_lossy()));
    }
    let config = read_acm_config()?;
    if let Some(commands) = config.get("provider_commands") {
        let commands = commands
            .as_table()
            .context("provider_commands must be a table")?;
        if let Some(path) = commands.get(target.provider().as_str()) {
            let path = path
                .as_str()
                .filter(|p| !p.is_empty())
                .context("provider_commands values must be nonempty executable paths")?;
            return Ok(expand_home(path));
        }
    }
    Ok(PathBuf::from(target.spec().default_executable))
}

pub(crate) fn validate_provider_paths(target: TargetName, operation: &str) -> anyhow::Result<()> {
    let TargetName::Profile(instance) = target else {
        return Ok(());
    };
    // Only Claude lets a profile override individual paths, and its CLI cannot select them.
    let Some(home) = target
        .spec()
        .relocatable_home
        .filter(|_| instance.provider == TargetName::Claude)
    else {
        return Ok(());
    };
    if operation == "mcp" && instance.mcp_config != home.mcp_config_in(&instance.home_dir) {
        bail!(
            "profile {} has an MCP path that Claude CLI cannot select",
            instance.id
        );
    }
    if operation == "plugin"
        && instance
            .plugins_dir
            .as_ref()
            .is_some_and(|path| *path != home.plugins_dir_in(&instance.home_dir))
    {
        bail!(
            "profile {} has a plugin path that Claude CLI cannot select",
            instance.id
        );
    }
    Ok(())
}

/// No shell interpretation, stdin interaction, unlimited output, or implicit executable fallback.
pub fn bounded_provider_command(
    target: TargetName,
    root: &Path,
    args: &[String],
) -> anyhow::Result<String> {
    let executable = provider_executable(target)?;
    let default_timeout = if args
        .iter()
        .map(String::as_str)
        .eq(["plugin", "list", "--json"])
        || args
            .iter()
            .map(String::as_str)
            .eq(["plugin", "marketplace", "list", "--json"])
    {
        10_000
    } else {
        120_000
    };
    let timeout_ms = match std::env::var("ACM_PROVIDER_TIMEOUT_MS") {
        Ok(value) => value
            .parse::<u64>()
            .ok()
            .filter(|n| (10..=120_000).contains(n))
            .context("ACM_PROVIDER_TIMEOUT_MS must be between 10 and 120000")?,
        Err(std::env::VarError::NotPresent) => default_timeout,
        Err(error) => return Err(error.into()),
    };
    let mut command = Command::new(&executable);
    if let Some(operation) = args.first() {
        validate_provider_paths(target, operation)?;
    }
    if let Some(variable) = crate::paths::provider_home_env(target) {
        let override_dir = match target {
            TargetName::Profile(instance) => Some(instance.home_dir.clone()),
            _ => crate::paths::provider_home_override(target),
        };
        match override_dir {
            Some(path) => command.env(variable, path),
            None => command.env_remove(variable),
        };
    }
    command.args(args).current_dir(root);
    let output = run_bounded(
        command,
        &target.to_string(),
        "Provider",
        Limits {
            timeout: Duration::from_millis(timeout_ms),
            stdout: 1_048_576,
            stderr: 262_144,
        },
        || {
            format!("Cannot execute {target}; install its CLI or configure provider_commands.{target} / ACM_{}_BIN", target.as_str().to_uppercase())
        },
    )?;
    if !output.status.success() {
        // Output can contain provider credentials; never expose it unredacted.
        bail!(
            "{target} command failed: {}",
            redact_text(&format!(
                "{} {}",
                String::from_utf8_lossy(&output.stderr),
                String::from_utf8_lossy(&output.stdout)
            ))
            .trim()
        );
    }
    Ok(String::from_utf8(output.stdout)
        .context("Provider returned non-UTF-8 output")?
        .trim()
        .to_owned())
}

#[derive(Clone)]
struct Listing {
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
    let entries = match target.provider() {
        TargetName::Claude | TargetName::Grok => value.as_array(),
        TargetName::Codex => value.get("installed").and_then(Value::as_array),
        TargetName::Antigravity => value.get("imports").and_then(Value::as_array),
        TargetName::DeepSeek => value.as_array(),
        TargetName::Profile(_) => unreachable!(),
    }
    .context("Provider plugin list has an unsupported schema")?;
    for entry in entries {
        let name_key = match target.provider() {
            TargetName::Claude => "id",
            TargetName::Codex => "pluginId",
            _ => "name",
        };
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
    fn new(state: ObservedState, installed: Option<bool>, reason: &str) -> Self {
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

/// An observation next to what acm has recorded for the same target.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TargetReport {
    #[serde(flatten)]
    observed: Observation,
    target: TargetName,
    recorded: bool,
    recorded_enabled: Value,
    reconciled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reconcile_error: Option<String>,
}

fn observe(root: &Path, id: &str, target: TargetName, listing: &Listing) -> Observation {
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
    let raw = bounded_provider_command(
        target,
        root,
        &["plugin".into(), "list".into(), "--json".into()],
    )?;
    Ok(observe(root, id, target, &parse_listing(target, &raw)?))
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

/// The result is useful on failure too: OperationFailure retains every observation as one document.
pub fn verify_plugins(
    root: &Path,
    ids: &[String],
    targets: &[TargetName],
    reconcile: bool,
) -> anyhow::Result<Value> {
    let ids = if ids.is_empty() {
        catalog_plugin_ids()?
    } else {
        ids.to_vec()
    };
    for id in &ids {
        validate_plugin_id(id)?;
    }
    let mut locks = Vec::new();
    if reconcile {
        for id in ids.iter().collect::<BTreeSet<_>>() {
            locks.push(native_operation_lock(id)?);
        }
    }
    let mut listings = BTreeMap::new();
    for &target in targets {
        if listings.contains_key(target.as_str()) {
            continue;
        }
        let listing = if !is_home_scope(root) && !target.spec().supports_project_plugins {
            Err(anyhow::anyhow!(
                "{target} native plugins use home scope; use --home"
            ))
        } else {
            bounded_provider_command(
                target,
                root,
                &["plugin".into(), "list".into(), "--json".into()],
            )
            .and_then(|raw| parse_listing(target, &raw))
        };
        listings.insert(
            target.as_str(),
            listing.map_err(|error| redact_text(&error.to_string())),
        );
    }
    let mut reports = Vec::new();
    let mut retry = BTreeSet::new();
    let providers: Vec<_> = listings
        .iter()
        .map(|(target, result)| match result {
            Ok(_) => json!({"target":target,"state":"queried"}),
            Err(reason) => {
                retry.insert(*target);
                json!({"target":target,"state":"unknown","reason":reason})
            }
        })
        .collect();
    for id in ids {
        let metadata = plugin_metadata(&id)?;
        let mut observations = Vec::new();
        for &target in targets {
            let key = installation_key(root, target);
            let recorded = metadata
                .get("nativeInstallations")
                .and_then(|v| v.get(&key))
                .is_some()
                || legacy_home_applies(root, target)
                    && metadata
                        .get("installedFor")
                        .and_then(Value::as_array)
                        .is_some_and(|values| values.contains(&json!(target)));
            let observed = match &listings[target.as_str()] {
                Ok(listing) => observe(root, &id, target, listing),
                Err(reason) => Observation::new(ObservedState::Unknown, None, reason),
            };
            let mut report = TargetReport {
                observed,
                target,
                recorded,
                recorded_enabled: metadata
                    .get("nativeInstallations")
                    .and_then(|v| v.get(&key))
                    .and_then(|v| v.get("enabled"))
                    .cloned()
                    .unwrap_or(Value::Null),
                reconciled: false,
                reconcile_error: None,
            };
            let observed = &report.observed;
            if observed.state == ObservedState::Unknown {
                retry.insert(target.as_str());
            } else if reconcile && (recorded || observed.installed == Some(true)) {
                let mutation = update_metadata(&id, |entry| {
                    if observed.installed == Some(false) {
                        // An absent, unrecorded resource must not create metadata merely by verification.
                        if let Some(installs) = entry
                            .get_mut("nativeInstallations")
                            .and_then(Value::as_object_mut)
                        {
                            installs.remove(&key);
                        }
                        if legacy_home_applies(root, target) {
                            if let Some(legacy) =
                                entry.get_mut("installedFor").and_then(Value::as_array_mut)
                            {
                                legacy.retain(|value| value != &json!(target));
                            }
                        }
                    } else {
                        let installs = object_at(entry, "nativeInstallations")?;
                        let installation = installs.entry(&key).or_insert_with(
                            || json!({"target":target,"root":format_home_path(root)}),
                        );
                        let installation = installation
                            .as_object_mut()
                            .context("Invalid native installation metadata")?;
                        installation
                            .insert("verifiedAt".into(), json!(chrono::Utc::now().to_rfc3339()));
                        installation.insert("verificationState".into(), json!(observed.state));
                        if let Some(enabled) = observed.enabled {
                            installation.insert("enabled".into(), json!(enabled));
                            if enabled {
                                installation.remove("activationPending");
                            }
                        }
                        // Preserve any historical recorded state when the current CLI cannot
                        // expose it. A new unknown observation must not imply enabled=true.
                        installation.insert(
                            "verifiedEnabledKnown".into(),
                            json!(observed.enabled.is_some()),
                        );
                    }
                    Ok(())
                });
                // Only a confirmed installation or an existing record needs a write.
                match mutation {
                    Ok(()) => report.reconciled = true,
                    Err(error) => {
                        report.reconcile_error = Some(redact_text(&error.to_string()));
                        retry.insert(target.as_str());
                    }
                }
            }
            observations.push(report);
        }
        reports.push(json!({"id":id,"targets":observations}));
    }
    let ok = retry.is_empty();
    let mut report = json!({"ok":ok,"operation":"plugin.verify","plugins":reports,"providers":providers,"retryTargets":retry,"reconcile":reconcile});
    if !ok {
        report["error"] = json!({"code":"verification_unknown","message":"Some native plugin identities or provider states could not be verified; unknown records were retained"});
        return Err(OperationFailure { report }.into());
    }
    Ok(report)
}

/// Capability preservation is not proof that an arbitrary component executes on every provider.
pub fn compatibility_report(id: &str, targets: &[TargetName]) -> anyhow::Result<Value> {
    validate_plugin_id(id)?;
    let source = get_catalog_plugin_dir(id);
    let info = parse_plugin_dir(&source)?;
    let metadata = plugin_metadata(id)?;
    let mut capabilities = BTreeSet::new();
    if !info.skills.is_empty()
        || metadata
            .get("skills")
            .and_then(Value::as_array)
            .is_some_and(|v| !v.is_empty())
    {
        capabilities.insert("skills");
    }
    if !info.mcp_servers.is_empty() {
        capabilities.insert("mcps");
    }
    for field in ["hooks", "commands", "agents", "apps", "interface"] {
        if info.manifest.get(field).is_some() || source.join(field).exists() {
            capabilities.insert(field);
        }
    }
    let reports: Vec<_> = targets.iter().map(|target| {
        let version = target.spec().validated_version;
        let components: Vec<_> = capabilities.iter().map(|capability| {
            let (state, reason) = if *capability == "skills" {
                ("supported", "A local skills-only plugin was installed, listed and removed with this native CLI in a network-denied isolated environment; skill execution was not tested")
            } else {
                ("unknown", "Payload is preserved, but this capability was not exercised by isolated native lifecycle validation; provider-specific schemas and runtime behavior may differ")
            };
            json!({"capability":capability,"state":state,"reason":reason})
        }).collect();
        json!({"target":target,"validatedVersion":version,"capabilities":components})
    }).collect();
    Ok(
        json!({"id":id,"targets":reports,"evidence":"isolated native skills-only lifecycle, 2026-09-05","scopeNote":"Codex, Antigravity and Grok native installations use home scope; Claude also supports project scope","runtimeGuarantee":false}),
    )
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
