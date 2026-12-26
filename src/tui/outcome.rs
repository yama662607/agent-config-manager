//! Keep message boundaries and failures independent of localized text and user data.
use crate::core::operations::{Batch, ItemResult};
use crate::core::redact::redact_text;
use crate::types::TargetName;

#[derive(Debug)]
enum Detail {
    Message(String),
    Target {
        label: String,
        result: Result<String, String>,
        skill: Option<String>,
    },
    Retry {
        labels: Vec<String>,
        separator: &'static str,
    },
}

#[derive(Debug)]
pub struct Outcome {
    summary: String,
    details: Vec<Detail>,
    pub(super) failed: bool,
}

impl Outcome {
    pub fn summary(&self) -> &str {
        &self.summary
    }
    pub fn is_failure(&self) -> bool {
        self.failed
    }
    pub fn details(&self) -> impl ExactSizeIterator<Item = String> + '_ {
        self.details.iter().map(|detail| match detail {
            Detail::Message(message) => message.clone(),
            Detail::Retry { labels, separator } => {
                format!("再試行の対象  {}", labels.join(separator))
            }
            Detail::Target {
                label,
                result,
                skill,
            } => {
                let description = match result {
                    Ok(value) => value.clone(),
                    Err(error) => format!("失敗 ({error})"),
                };
                let suffix = skill.as_ref().map(|s| format!("  {s}")).unwrap_or_default();
                format!("{label}  {description}{suffix}")
            }
        })
    }

    pub fn notice(message: impl AsRef<str>) -> Self {
        Self {
            summary: redact_text(message.as_ref()),
            details: vec![],
            failed: false,
        }
    }

    pub fn failure(message: impl AsRef<str>) -> Self {
        Self {
            failed: true,
            ..Self::notice(message)
        }
    }

    pub(super) fn add(&mut self, detail: impl AsRef<str>) {
        self.details
            .push(Detail::Message(redact_text(detail.as_ref())));
    }

    pub(super) fn append_error(&mut self, error: impl AsRef<str>) {
        self.failed = true;
        self.add(error);
    }

    pub(super) fn prepend_error(&mut self, error: impl AsRef<str>) {
        self.failed = true;
        self.details.insert(
            0,
            Detail::Message(std::mem::replace(
                &mut self.summary,
                redact_text(error.as_ref()),
            )),
        );
    }

    pub(super) fn batch(
        summary: String,
        batch: Batch<String>,
        label: impl Fn(TargetName) -> String,
        skills: bool,
    ) -> Self {
        let mut result = Self::notice(summary);
        let mut retry = vec![];
        for item in batch.results {
            let Some(target) = item.target else { continue };
            let label = redact_text(&label(target));
            let detail = match item.result {
                ItemResult::Success { detail, .. } => Ok(redact_text(&detail.unwrap_or_default())),
                ItemResult::Failed { error, .. } => {
                    retry.push(label.clone());
                    Err(error.message)
                }
            };
            result.details.push(Detail::Target {
                label,
                result: detail,
                skill: skills.then(|| redact_text(&item.resource)),
            });
        }
        if !retry.is_empty() {
            result.failed = true;
            if skills {
                retry.sort();
                retry.dedup();
                result.details.insert(
                    0,
                    Detail::Retry {
                        labels: retry,
                        separator: ", ",
                    },
                );
            } else {
                result.details.push(Detail::Retry {
                    labels: retry,
                    separator: ",",
                });
            }
        }
        result
    }
}

impl From<&str> for Outcome {
    fn from(value: &str) -> Self {
        Self::notice(value)
    }
}
