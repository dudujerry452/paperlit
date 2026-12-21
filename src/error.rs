use std::fmt;

use anyhow::Error;

/// Exit codes from REQUIREMENTS.md FR-CLI-2.
#[derive(Debug, Clone)]
pub struct ExitCodeErr {
    pub code: i32,
    pub message: String,
    /// Optional machine-readable reason for PDF download failures.
    pub reason: Option<String>,
}

impl ExitCodeErr {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            reason: None,
        }
    }
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }
    pub fn usage(msg: impl Into<String>) -> Self {
        Self::new(2, msg)
    }
    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(3, msg)
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        Self::new(4, msg)
    }
}

impl fmt::Display for ExitCodeErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ExitCodeErr {}

pub fn fail_pdf(reason: &str, message: impl Into<String>) -> Error {
    Error::new(ExitCodeErr::new(5, message).with_reason(reason))
}

pub fn fail(code: i32, message: impl Into<String>) -> Error {
    Error::new(ExitCodeErr::new(code, message))
}

pub fn not_found(message: impl Into<String>) -> Error {
    Error::new(ExitCodeErr::not_found(message))
}

pub fn unavailable(message: impl Into<String>) -> Error {
    Error::new(ExitCodeErr::unavailable(message))
}

/// Map any error to a process exit code.
pub fn exit_code(err: &Error) -> i32 {
    if let Some(e) = err.downcast_ref::<ExitCodeErr>() {
        e.code
    } else {
        1
    }
}
