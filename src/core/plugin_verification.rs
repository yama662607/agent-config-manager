//! Explicit, bounded observation of native plugin state. Observations never activate plugins.
use super::operations::Envelope;
use super::plugin::observation::{list_plugins, observe};
pub use super::plugin::observation::{Observation, ObservedState};
use super::plugin::{
    catalog_plugin_ids, installation_key, load_plugin_metadata, native_operation_lock,
    parse_plugin_dir, update_metadata, validate_plugin_id,
};
pub use super::provider_command::{bounded_provider_command, provider_executable};
use super::redact::redact_text;
use crate::paths::{format_home_path, get_catalog_plugin_dir, is_home_scope};

use crate::types::TargetName;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// An observation next to what acm has recorded for the same target.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TargetReport {
    #[serde(flatten)]
    observed: Observation,
    target: TargetName,
    recorded: bool,
    recorded_enabled: Option<bool>,
    reconciled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reconcile_error: Option<String>,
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
            list_plugins(root, target)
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
        let metadata = load_plugin_metadata(&id)?;
        let mut observations = Vec::new();
        for &target in targets {
            let key = installation_key(root, target);
            let recorded = metadata.recorded(root, target, &key);
            let observed = match &listings[target.as_str()] {
                Ok(listing) => observe(root, &id, target, listing),
                Err(reason) => Observation::new(ObservedState::Unknown, None, reason),
            };
            let mut report = TargetReport {
                observed,
                target,
                recorded,
                recorded_enabled: metadata.installation(&key).and_then(|i| i.enabled),
                reconciled: false,
                reconcile_error: None,
            };
            let observed = &report.observed;
            if observed.state == ObservedState::Unknown {
                retry.insert(target.as_str());
            } else if reconcile && (recorded || observed.installed == Some(true)) {
                let mutation = update_metadata(&id, |entry| {
                    if observed.installed == Some(false) {
                        entry.forget(root, target, &key);
                    } else {
                        let installation =
                            entry.installations_mut().entry(key).or_insert_with(|| {
                                let mut record = super::plugin::NativeInstallation::default();
                                record.target = Some(json!(target));
                                record.root = Some(json!(format_home_path(root)));
                                record
                            });
                        installation.verified_at = Some(json!(chrono::Utc::now().to_rfc3339()));
                        installation.verification_state = Some(json!(observed.state));
                        if let Some(enabled) = observed.enabled {
                            installation.enabled = Some(enabled);
                            if enabled {
                                installation.activation_pending = None;
                            }
                        }
                        // An unknown observation must not erase historical activation state.
                        installation.verified_enabled_known =
                            Some(json!(observed.enabled.is_some()));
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
    Envelope::verification(
        json!({"plugins":reports,"providers":providers,"reconcile":reconcile}),
        retry.into_iter().map(str::to_owned).collect(),
    )
}

/// Capability preservation is not proof that an arbitrary component executes on every provider.
pub fn compatibility_report(id: &str, targets: &[TargetName]) -> anyhow::Result<Value> {
    validate_plugin_id(id)?;
    let source = get_catalog_plugin_dir(id);
    let info = parse_plugin_dir(&source)?;
    let metadata = load_plugin_metadata(id)?;
    let mut capabilities = BTreeSet::new();
    if !info.skills.is_empty()
        || metadata
            .source
            .skills
            .as_ref()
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
