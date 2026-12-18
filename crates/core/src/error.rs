use thiserror::Error;

/// Core domain validation and canonicalization errors.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("validation error [{code}]: {message}")]
    Validation { code: &'static str, message: String },
}

impl CoreError {
    pub fn validation(code: &'static str, message: impl Into<String>) -> Self {
        Self::Validation {
            code,
            message: message.into(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Self::Validation { code, .. } => code,
        }
    }
}
