use crate::core::redact::redact_text;
use crate::error::{CodedError, ErrorCode};
use crate::types::TargetName;
use serde_json::{json, Value};
use std::fmt;

#[derive(Debug)]
pub struct OperationFailure {
    pub report: Value,
}

impl fmt::Display for OperationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = self.report["error"]["message"]
            .as_str()
            .unwrap_or("Operation failed");
        write!(f, "{message}")?;
        if let Some(results) = self.report["results"].as_array() {
            for item in results {
                if item["status"] == "failed" {
                    write!(
                        f,
                        "; {}: {}",
                        item["target"].as_str().unwrap_or("operation"),
                        item["error"]["message"].as_str().unwrap_or("failed")
                    )?;
                }
            }
        }
        Ok(())
    }
}
impl std::error::Error for OperationFailure {}

pub struct OperationReport {
    operation: String,
    resource: String,
    results: Vec<Value>,
}

impl OperationReport {
    pub fn new(operation: &str, resource: &str) -> Self {
        Self {
            operation: operation.into(),
            resource: resource.into(),
            results: Vec::new(),
        }
    }

    pub fn push(&mut self, target: TargetName, result: anyhow::Result<Value>) {
        self.results.push(match result {
            Ok(detail) => json!({"target":target,"resource":self.resource,"status":"success","detail":detail}),
            Err(error) => {
                let mut item = json!({"target":target,"resource":self.resource,"status":"failed","error":{"code":error_code(&error),"message":redact_text(&format!("{error:#}"))}});
                if let Some(failure) = error.downcast_ref::<OperationFailure>() {
                    item["detail"] = failure.report.clone();
                }
                item
            }
        });
    }

    pub fn finish(self) -> anyhow::Result<Value> {
        let retry: Vec<_> = self
            .results
            .iter()
            .filter(|item| item["status"] == "failed")
            .map(|item| item["target"].clone())
            .collect();
        let ok = retry.is_empty();
        let mut report = json!({"ok":ok,"operation":self.operation,"resource":self.resource,"results":self.results,"retryTargets":retry});
        if !ok {
            report["error"] = json!({"code":"operation_failed","message":"One or more targets failed; successful targets were retained"});
            return Err(OperationFailure { report }.into());
        }
        Ok(report)
    }
}

pub fn error_code(error: &anyhow::Error) -> &'static str {
    if error.downcast_ref::<OperationFailure>().is_some() {
        return ErrorCode::OperationFailed.as_str();
    }
    error
        .downcast_ref::<CodedError>()
        .map_or_else(|| code_from_text(&error.to_string()), |coded| coded.code)
        .as_str()
}

/// Provider commands and the operating system describe failures only in words.
fn code_from_text(message: &str) -> ErrorCode {
    let message = message.to_lowercase();
    let mentions = |words: &[&str]| words.iter().any(|word| message.contains(word));
    if mentions(&["conflict", "modified", "local edit"]) {
        ErrorCode::Conflict
    } else if mentions(&["not found", "does not exist"]) {
        ErrorCode::NotFound
    } else if mentions(&["permission"]) {
        ErrorCode::PermissionDenied
    } else if mentions(&["timed out", "timeout"]) {
        ErrorCode::Timeout
    } else {
        ErrorCode::OperationFailed
    }
}

pub fn collect_resources(
    operation: &str,
    ids: &[String],
    mut action: impl FnMut(&str) -> anyhow::Result<Value>,
) -> anyhow::Result<Value> {
    let mut values = Vec::new();
    let mut results = Vec::new();
    let mut retry_resources = Vec::new();
    let mut retry_targets = std::collections::BTreeSet::new();
    for id in ids {
        match action(id) {
            Ok(value) => {
                results.push(json!({"resource":id,"status":"success","detail":value}));
                values.push(value);
            }
            Err(error) => {
                retry_resources.push(id.clone());
                let detail = error
                    .downcast_ref::<OperationFailure>()
                    .map(|failure| failure.report.clone())
                    .unwrap_or(Value::Null);
                for target in detail["retryTargets"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    retry_targets.insert(target.to_owned());
                }
                results.push(json!({"resource":id,"status":"failed","error":{"code":error_code(&error),"message":redact_text(&format!("{error:#}"))},"detail":detail}));
            }
        }
    }
    if !retry_resources.is_empty() {
        return Err(OperationFailure{report:json!({"ok":false,"operation":operation,"results":results,"retryResources":retry_resources,"retryTargets":retry_targets,"error":{"code":"operation_failed","message":"One or more resources failed; successful resources were retained"}})}.into());
    }
    Ok(json!(values))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, bail, Context};

    #[test]
    fn a_coded_error_keeps_its_code_when_reworded_or_wrapped() {
        let missing = ErrorCode::NotFound.says("no such skill");
        assert_eq!(error_code(&anyhow!(missing)), "not_found");
        let context = None::<()>
            .context(ErrorCode::NotFound.says("no such skill"))
            .context("while updating")
            .unwrap_err();
        assert_eq!(error_code(&context), "not_found");
        assert_eq!(format!("{context:#}"), "while updating: no such skill");
        // The words of a path or name must not override the code.
        let failed = || -> anyhow::Result<()> {
            bail!(ErrorCode::Timeout.says("gave up on /tmp/conflict/not found"))
        };
        assert_eq!(error_code(&failed().unwrap_err()), "timeout");
    }

    #[test]
    fn external_failures_are_classified_by_their_text() {
        for (text, code) in [
            ("claude failed: server was modified", "conflict"),
            ("codex failed: plugin not found", "not_found"),
            ("Permission denied (os error 13)", "permission_denied"),
            ("connection timed out", "timeout"),
            ("something else", "operation_failed"),
        ] {
            assert_eq!(error_code(&anyhow!(text)), code, "{text}");
        }
        let failure = OperationFailure { report: json!({}) };
        assert_eq!(error_code(&failure.into()), "operation_failed");
    }
}
