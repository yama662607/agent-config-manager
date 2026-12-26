use crate::core::redact::redact_text;
use crate::error::{CodedError, ErrorCode};
use crate::types::TargetName;
use serde::Serialize;
use serde_json::{json, Map, Value};

use std::fmt;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Failure {
    code: &'static str,
    pub(crate) message: String,
}

impl Failure {
    fn from_error(error: &anyhow::Error) -> Self {
        Self {
            code: error_code(error),
            message: redact_text(&format!("{error:#}")),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct Item<T = Value> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) target: Option<TargetName>,
    pub(crate) resource: String,
    #[serde(flatten)]
    pub(crate) result: ItemResult<T>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub(crate) enum ItemResult<T = Value> {
    Success {
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<T>,
    },
    Failed {
        error: Failure,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<Value>,
    },
}

#[derive(Debug, Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    operation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    results: Option<Vec<Item>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_targets: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_resources: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    completed_operations: Vec<Envelope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Failure>,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

impl Envelope {
    pub fn success(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: Some(message.into()),
            ..Self::default()
        }
    }

    fn fields(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(fields) => fields,
            data => Map::from_iter([("data".into(), data)]),
        }
    }

    pub fn failure(code: &'static str, message: String) -> Self {
        Self {
            error: Some(Failure { code, message }),
            ..Self::default()
        }
    }

    fn with_fields(mut self, value: Value) -> Self {
        self.fields = Self::fields(value);
        self.fields.remove("ok");
        if self.error.is_some() {
            self.fields.remove("error");
        }
        if self.results.is_some() {
            self.fields.remove("results");
        }
        if self.retry_targets.is_some() {
            self.fields.remove("retryTargets");
        }
        self
    }

    pub fn output(value: Value, reports: &[Self]) -> anyhow::Result<Value> {
        if reports.is_empty() {
            return Ok(value);
        }
        let results = reports
            .iter()
            .flat_map(|r| r.results.iter().flatten().cloned())
            .collect();
        let report = Self {
            ok: true,
            results: Some(results),
            retry_targets: Some(vec![]),
            ..Self::default()
        };
        Ok(serde_json::to_value(report.with_fields(value))?)
    }

    pub fn error_response(
        error: &anyhow::Error,
        value: Option<Value>,
        completed: Vec<Self>,
    ) -> OperationFailure {
        let mut report = if let Some(failure) = error.downcast_ref::<OperationFailure>() {
            failure.report.clone()
        } else {
            Self {
                error: Some(Failure::from_error(error)),
                ..Self::default()
            }
            .with_fields(value.unwrap_or_else(|| json!({})))
        };
        if !completed.is_empty() {
            report.completed_operations = completed;
        }
        OperationFailure { report }
    }

    pub fn verification(fields: Value, retry: Vec<String>) -> anyhow::Result<Value> {
        let ok = retry.is_empty();
        const MESSAGE:&str="Some native plugin identities or provider states could not be verified; unknown records were retained";
        let report = Self {
            ok,
            operation: Some("plugin.verify".into()),
            retry_targets: Some(retry),
            error: (!ok).then(|| Failure {
                code: "verification_unknown",
                message: MESSAGE.into(),
            }),
            ..Self::default()
        }
        .with_fields(fields);
        if !ok {
            return Err(OperationFailure { report }.into());
        }
        Ok(serde_json::to_value(report)?)
    }
}

#[derive(Debug)]
pub struct OperationFailure {
    pub report: Envelope,
}

impl fmt::Display for OperationFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = self
            .report
            .error
            .as_ref()
            .map_or("Operation failed", |e| e.message.as_str());
        write!(f, "{message}")?;
        for item in self.report.results.iter().flatten() {
            if let ItemResult::Failed { error, .. } = &item.result {
                write!(
                    f,
                    "; {}: {}",
                    item.target.map_or("operation", |t| t.as_str()),
                    error.message
                )?;
            }
        }
        Ok(())
    }
}
impl std::error::Error for OperationFailure {}

#[derive(Default)]
pub(crate) struct Batch<T = Value> {
    pub(crate) results: Vec<Item<T>>,
    retry_targets: Vec<String>,
    retry_resources: Vec<String>,
}

impl<T> Batch<T> {
    pub(crate) fn has_failures(&self) -> bool {
        !self.retry_resources.is_empty()
    }

    pub(crate) fn push(
        &mut self,
        target: Option<TargetName>,
        resource: &str,
        result: anyhow::Result<Option<T>>,
    ) {
        let result = match result {
            Ok(detail) => ItemResult::Success { detail },
            Err(error) => {
                let nested = error.downcast_ref::<OperationFailure>().map(|e| &e.report);
                if let Some(target) = target {
                    self.retry_targets.push(target.to_string());
                } else if let Some(nested) = nested {
                    self.retry_targets
                        .extend(nested.retry_targets.iter().flatten().cloned());
                }
                self.retry_resources.push(resource.into());
                let detail = nested
                    .map(|report| json!(report))
                    .or_else(|| target.is_none().then_some(Value::Null));
                ItemResult::Failed {
                    error: Failure::from_error(&error),
                    detail,
                }
            }
        };
        self.results.push(Item {
            target,
            resource: resource.into(),
            result,
        });
    }
}

impl Batch {
    fn report(self, operation: String, resource: Option<String>, message: &str) -> Envelope {
        let ok = !self.has_failures();
        let retry_resources = resource.is_none().then_some(self.retry_resources);
        Envelope {
            ok,
            operation: Some(operation),
            resource,
            results: Some(self.results),
            retry_targets: Some(self.retry_targets),
            retry_resources,
            error: (!ok).then(|| Failure {
                code: "operation_failed",
                message: message.into(),
            }),
            ..Envelope::default()
        }
    }
}

pub struct OperationReport {
    operation: String,
    resource: String,
    batch: Batch,
}

impl OperationReport {
    pub fn new(operation: &str, resource: &str) -> Self {
        Self {
            operation: operation.into(),
            resource: resource.into(),
            batch: Batch::default(),
        }
    }

    pub fn push(&mut self, target: TargetName, result: anyhow::Result<Value>) {
        self.batch
            .push(Some(target), &self.resource, result.map(Some));
    }

    pub fn finish(self) -> anyhow::Result<Envelope> {
        let report = self.batch.report(
            self.operation,
            Some(self.resource),
            "One or more targets failed; successful targets were retained",
        );
        if !report.ok {
            return Err(OperationFailure { report }.into());
        }
        Ok(report)
    }
}

pub(crate) fn collect_targets<T: Serialize>(
    operation: &str,
    resource: &str,
    targets: &[TargetName],
    mut action: impl FnMut(TargetName) -> anyhow::Result<T>,
) -> anyhow::Result<(Envelope, Vec<Value>)> {
    let mut report = OperationReport::new(operation, resource);
    let mut values = Vec::new();
    for &target in targets {
        let result = action(target).and_then(|value| Ok(serde_json::to_value(value)?));
        if let Ok(value) = &result {
            values.push(value.clone());
        }
        report.push(target, result);
    }
    Ok((report.finish()?, values))
}

pub fn collect_resources(
    operation: &str,
    ids: &[String],
    mut action: impl FnMut(&str) -> anyhow::Result<Value>,
) -> anyhow::Result<Value> {
    let mut batch = Batch::default();
    let mut values = Vec::new();
    for id in ids {
        let result = action(id);
        if let Ok(value) = &result {
            values.push(value.clone());
        }
        batch.push(None, id, result.map(Some));
    }
    if batch.retry_resources.is_empty() {
        return Ok(Value::Array(values));
    }
    sort_unique(&mut batch.retry_targets);
    let report = batch.report(
        operation.into(),
        None,
        "One or more resources failed; successful resources were retained",
    );
    Err(OperationFailure { report }.into())
}

fn sort_unique(items: &mut Vec<String>) {
    items.sort();
    items.dedup();
}

#[derive(Default)]
pub(crate) struct McpUpdates {
    batch: Batch,
    updated: Vec<String>,
}
impl McpUpdates {
    pub fn push(&mut self, target: TargetName, name: &str, result: anyhow::Result<()>) {
        if result.is_ok() {
            self.updated.push(format!("Updated {target}: {name}"));
        }
        self.batch.push(Some(target), name, result.map(|_| None));
    }

    pub fn finish(mut self) -> anyhow::Result<Vec<String>> {
        if self.batch.retry_targets.is_empty() {
            return Ok(self.updated);
        }
        sort_unique(&mut self.batch.retry_targets);
        sort_unique(&mut self.batch.retry_resources);
        let report = self
            .batch
            .report(
                "mcp.update".into(),
                None,
                "One or more MCP updates failed; successful updates were retained",
            )
            .with_fields(json!({"updated":self.updated}));
        Err(OperationFailure { report }.into())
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
        let failure = OperationFailure {
            report: Envelope::default(),
        };
        assert_eq!(error_code(&failure.into()), "operation_failed");
    }

    #[test]
    fn nested_failures_keep_successes_and_distinct_retry_targets() {
        let ids = vec!["one".into(), "two".into(), "three".into()];
        let err = collect_resources("batch", &ids, |id| {
            if id == "two" {
                return Ok(json!("ok"));
            }
            let mut report = OperationReport::new("install", id);
            report.push(TargetName::Codex, Ok(json!(true)));
            report.push(TargetName::Claude, Err(anyhow!("unavailable")));
            Ok(json!(report.finish()?))
        })
        .unwrap_err();
        let value = json!(err.downcast_ref::<OperationFailure>().unwrap().report);
        assert_eq!(value["retryTargets"], json!(["claude"]));
        assert_eq!(value["retryResources"], json!(["one", "three"]));
        assert_eq!(
            value["results"][1],
            json!({"status":"success","resource":"two","detail":"ok"})
        );
        assert_eq!(
            value["results"][2]["detail"]["results"][0]["target"],
            "codex"
        );
    }

    #[test]
    fn completed_operations_survive_a_later_failure_with_non_object_output() {
        let mut first = OperationReport::new("add", "one");
        first.push(TargetName::Claude, Ok(json!(true)));
        let failure = Envelope::error_response(
            &anyhow!("permission denied"),
            Some(json!([1])),
            vec![first.finish().unwrap()],
        );
        let value = json!(failure.report);
        assert_eq!(value["data"], json!([1]));
        assert_eq!(value["error"]["code"], "permission_denied");
        assert_eq!(
            value["completedOperations"][0]["results"][0]["detail"],
            true
        );
        assert!(value.get("retryTargets").is_none());
    }

    #[test]
    fn plain_failures_distinguish_absent_and_null_details() {
        let target = collect_targets(
            "toggle",
            "test",
            &[TargetName::Claude],
            |_| -> anyhow::Result<()> { bail!("offline") },
        )
        .unwrap_err();
        let report = json!(target.downcast_ref::<OperationFailure>().unwrap().report);
        assert!(report["results"][0].get("detail").is_none());
        assert!(target.to_string().ends_with("; claude: offline"));
        let resource =
            collect_resources("update", &["test".into()], |_| bail!("offline")).unwrap_err();
        let report = json!(resource.downcast_ref::<OperationFailure>().unwrap().report);
        assert_eq!(report["results"][0].get("detail"), Some(&Value::Null));
        assert!(resource.to_string().ends_with("; operation: offline"));
    }
}
