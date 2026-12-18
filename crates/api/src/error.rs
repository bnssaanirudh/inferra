use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use serde_json::{json, Value};

use inferra_core::CoreError;
use inferra_storage::StorageError;

#[derive(Debug, Serialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
    pub details: Value,
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: String,
    pub message: String,
    pub details: Value,
}

impl ApiError {
    pub fn new(
        status: StatusCode,
        code: impl Into<String>,
        message: impl Into<String>,
        details: Value,
    ) -> Self {
        Self {
            status,
            code: code.into(),
            message: message.into(),
            details,
        }
    }

    pub fn from_json_rejection(rej: JsonRejection) -> Self {
        match rej {
            JsonRejection::BytesRejection(b) => {
                let msg = b.body_text();
                if msg.to_ascii_lowercase().contains("length limit exceeded") {
                    Self::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "PAYLOAD_TOO_LARGE",
                        "request body exceeds 1 MiB limit",
                        json!({}),
                    )
                } else {
                    Self::new(
                        StatusCode::BAD_REQUEST,
                        "MALFORMED_REQUEST_BODY",
                        msg,
                        json!({}),
                    )
                }
            }
            other => Self::new(
                StatusCode::BAD_REQUEST,
                "MALFORMED_JSON",
                other.body_text(),
                json!({}),
            ),
        }
    }
}

impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        let code = err.code().to_owned();
        Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            code,
            err.to_string(),
            json!({}),
        )
    }
}

impl From<StorageError> for ApiError {
    fn from(err: StorageError) -> Self {
        match err {
            StorageError::Core(c) => ApiError::from(c),
            StorageError::Validation { code, message } => {
                Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message, json!({}))
            }
            StorageError::Conflict { code, message } => {
                Self::new(StatusCode::CONFLICT, code, message, json!({}))
            }
            StorageError::NotFound { code, message } => {
                Self::new(StatusCode::NOT_FOUND, code, message, json!({}))
            }
            StorageError::InjectedFailure(point) => {
                tracing::error!(hook = point, "injected transactional failure");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "internal transactional failure",
                    json!({}),
                )
            }
            StorageError::Sqlite(e) => {
                tracing::error!(error = %e, "sqlite error");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "internal storage failure",
                    json!({}),
                )
            }
            StorageError::Internal(msg) => {
                tracing::error!(error = %msg, "internal storage error");
                Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "INTERNAL_ERROR",
                    "internal error",
                    json!({}),
                )
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(ErrorBody {
            code: self.code,
            message: self.message,
            details: self.details,
        });
        (self.status, body).into_response()
    }
}
