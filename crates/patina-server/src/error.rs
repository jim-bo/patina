//! Errors as HTTP responses.
//!
//! Every error is JSON: `{"error": "<kind>", "message": "..."}`, plus
//! `expected` and `actual` for a revision conflict. `patina-remote` turns
//! them back into the same [`PatinaError`] variants.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use patina_core::PatinaError;
use serde_json::json;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub conflict: Option<(u64, u64)>,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            conflict: None,
        }
    }

    pub fn bad(message: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message.to_string())
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn internal(message: impl std::fmt::Display) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message.to_string())
    }

    fn kind(&self) -> &'static str {
        match self.status {
            StatusCode::BAD_REQUEST => "bad_request",
            StatusCode::UNAUTHORIZED => "unauthorized",
            StatusCode::FORBIDDEN => "forbidden",
            StatusCode::NOT_FOUND => "not_found",
            StatusCode::CONFLICT => "conflict",
            StatusCode::NOT_IMPLEMENTED => "unsupported",
            _ => "internal",
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.kind(), "message": self.message });
        if let Some((expected, actual)) = self.conflict {
            body["expected"] = expected.into();
            body["actual"] = actual.into();
        }
        (self.status, Json(body)).into_response()
    }
}

impl From<PatinaError> for ApiError {
    fn from(e: PatinaError) -> Self {
        let msg = e.to_string();
        match e {
            PatinaError::NotFound(m) => Self::not_found(m),
            PatinaError::TileOutOfRange { .. } => Self::not_found(msg),
            PatinaError::Forbidden(m) => Self::forbidden(m),
            PatinaError::Unauthorized(m) => Self::unauthorized(m),
            PatinaError::Unsupported(m) => Self::new(StatusCode::NOT_IMPLEMENTED, m),
            PatinaError::Conflict { expected, actual } => Self {
                status: StatusCode::CONFLICT,
                message: msg,
                conflict: Some((expected, actual)),
            },
            PatinaError::Backend(_) | PatinaError::Io(_) => {
                log::error!("{msg}");
                Self::internal(msg)
            }
        }
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        PatinaError::Io(e).into()
    }
}

impl From<axum::extract::rejection::JsonRejection> for ApiError {
    fn from(e: axum::extract::rejection::JsonRejection) -> Self {
        Self::bad(e.body_text())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
