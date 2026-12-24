//! Errors as HTTP responses.
//!
//! Every error is JSON: `{"error": "<kind>", "message": "..."}`, plus
//! `expected` and `actual` for a revision conflict. `patina-remote` turns
//! them back into the same [`PatinaError`] variants.

use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use patina_core::PatinaError;
use serde_json::json;

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
    pub conflict: Option<(u64, u64)>,
    /// Seconds to wait, sent as `Retry-After` (and `retry_after` in the
    /// body) on a 429.
    pub retry_after: Option<u64>,
    /// The `error` code, when the status alone does not say it.
    pub code: Option<&'static str>,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            conflict: None,
            retry_after: None,
            code: None,
        }
    }

    /// Too many failed sign-ins: try again after `wait`.
    pub fn rate_limited(wait: std::time::Duration) -> Self {
        // Round up, so a client that waits exactly this long gets through.
        let secs = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        let when = match secs {
            0..=1 => "a second".to_owned(),
            2..=90 => format!("{secs} seconds"),
            _ => format!("{} minutes", secs.div_ceil(60)),
        };
        Self {
            retry_after: Some(secs),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("too many failed sign-ins; try again in {when}"),
            )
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

    /// The server's terms of use must be accepted first
    /// (`POST /api/v1/terms/accept`).
    pub fn terms_required(title: &str) -> Self {
        Self {
            code: Some("terms_required"),
            ..Self::forbidden(format!("accept the {} first", title.to_lowercase()))
        }
    }

    fn kind(&self) -> &'static str {
        if let Some(c) = self.code {
            return c;
        }
        match self.status {
            StatusCode::BAD_REQUEST => "bad_request",
            StatusCode::UNAUTHORIZED => "unauthorized",
            StatusCode::FORBIDDEN => "forbidden",
            StatusCode::NOT_FOUND => "not_found",
            StatusCode::CONFLICT => "conflict",
            StatusCode::NOT_IMPLEMENTED => "unsupported",
            StatusCode::TOO_MANY_REQUESTS => "rate_limited",
            StatusCode::NOT_ACCEPTABLE => "not_acceptable",
            StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported_media_type",
            StatusCode::PAYLOAD_TOO_LARGE => "too_large",
            s if s.is_client_error() => "bad_request",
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
        if let Some(secs) = self.retry_after {
            body["retry_after"] = secs.into();
            return (
                self.status,
                [(header::RETRY_AFTER, secs.to_string())],
                Json(body),
            )
                .into_response();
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
            PatinaError::Invalid(m) => Self::bad(m),
            PatinaError::Unauthorized(m) => Self::unauthorized(m),
            PatinaError::Unsupported(m) => Self::new(StatusCode::NOT_IMPLEMENTED, m),
            PatinaError::Conflict { expected, actual } => Self {
                status: StatusCode::CONFLICT,
                message: msg,
                conflict: Some((expected, actual)),
                retry_after: None,
                code: None,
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

/// The JSON body of every error reply, as documented in the API reference.
#[allow(dead_code)]
#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct ErrorBody {
    /// What went wrong, as a stable code: `bad_request`, `unauthorized`,
    /// `forbidden`, `not_found`, `conflict`, `unsupported`, `rate_limited`,
    /// `terms_required` (accept the terms of use first) or `internal`.
    pub error: String,
    /// A sentence for people.
    pub message: String,
    /// On a `conflict`: the revision the client expected.
    pub expected: Option<u64>,
    /// On a `conflict`: the revision the server has.
    pub actual: Option<u64>,
    /// On `rate_limited`: seconds to wait (also sent as `Retry-After`).
    pub retry_after: Option<u64>,
}
