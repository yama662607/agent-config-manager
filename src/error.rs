//! Typed failure codes, usable from every layer.
use std::fmt;

/// The kinds of failure that JSON output names in `error.code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    Conflict,
    NotFound,
    PermissionDenied,
    Timeout,
    OperationFailed,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::NotFound => "not_found",
            Self::PermissionDenied => "permission_denied",
            Self::Timeout => "timeout",
            Self::OperationFailed => "operation_failed",
        }
    }

    /// An error, or an error context, that keeps this code however it is worded.
    pub fn says(self, message: impl Into<String>) -> CodedError {
        CodedError {
            code: self,
            message: message.into(),
        }
    }
}

#[derive(Debug)]
pub struct CodedError {
    pub code: ErrorCode,
    message: String,
}

impl fmt::Display for CodedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CodedError {}
