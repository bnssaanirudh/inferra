use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("core validation error: {0}")]
    Core(#[from] inferra_core::CoreError),

    #[error("conflict [{code}]: {message}")]
    Conflict { code: &'static str, message: String },

    #[error("domain validation [{code}]: {message}")]
    Validation { code: &'static str, message: String },

    #[error("not found [{code}]: {message}")]
    NotFound { code: &'static str, message: String },

    #[error("injected failure at {0}")]
    InjectedFailure(&'static str),

    #[error("internal storage error: {0}")]
    Internal(String),
}

impl StorageError {
    pub fn conflict(code: &'static str, message: impl Into<String>) -> Self {
        Self::Conflict {
            code,
            message: message.into(),
        }
    }

    pub fn validation(code: &'static str, message: impl Into<String>) -> Self {
        Self::Validation {
            code,
            message: message.into(),
        }
    }

    pub fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::NotFound {
            code,
            message: message.into(),
        }
    }
}
