//! Executable selection, profile validation and bounded provider subprocesses.
use super::process::{run_bounded, Limits};
use super::redact::redact_text;
use crate::paths::{expand_home, AcmConfig};
use crate::types::TargetName;
use anyhow::{bail, Context};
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
    if let Some(path) = AcmConfig(&crate::paths::read_acm_config()?).provider_command(target)? {
        return Ok(path);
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
