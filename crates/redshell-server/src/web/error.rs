//! Error responses: an [`ApiError`] body with a matching status.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use redshell_core::settings::ssh;
use redshell_protocol::{ApiError, ErrorCode};

use crate::auth::AuthError;
use crate::config::EditError;
use crate::hosts::HostError;
use crate::sessions::CreateError;

#[derive(Debug)]
pub struct Failure(pub ApiError);

pub type ApiResult<T> = Result<Json<T>, Failure>;

impl Failure {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self(ApiError { code, message: message.into(), retry_after_secs: None })
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::BadRequest, message)
    }

    pub fn not_found(what: &str) -> Self {
        Self::new(ErrorCode::NotFound, format!("no such {what}"))
    }

    pub fn unauthorized() -> Self {
        Self::new(ErrorCode::Unauthorized, "sign in first")
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Forbidden, message)
    }

    pub fn status(code: ErrorCode) -> StatusCode {
        match code {
            ErrorCode::BadRequest => StatusCode::BAD_REQUEST,
            ErrorCode::InvalidCredentials | ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
            ErrorCode::Forbidden | ErrorCode::PasskeyRequired | ErrorCode::ReauthRequired => StatusCode::FORBIDDEN,
            ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::Conflict => StatusCode::CONFLICT,
            ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let retry = self.0.retry_after_secs;
        let mut response = (Self::status(self.0.code), Json(self.0)).into_response();
        if let Some(secs) = retry {
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(secs));
        }
        response
    }
}

impl From<anyhow::Error> for Failure {
    fn from(err: anyhow::Error) -> Self {
        log::error!("{err:#}");
        Self::new(ErrorCode::Internal, "something went wrong on the server; its log says what")
    }
}

impl From<AuthError> for Failure {
    fn from(err: AuthError) -> Self {
        let message = err.to_string();
        match err {
            AuthError::InvalidCredentials => Self::new(ErrorCode::InvalidCredentials, message),
            AuthError::RateLimited(wait) => Self(ApiError {
                code: ErrorCode::RateLimited,
                message,
                retry_after_secs: Some(wait.as_secs_f64().ceil() as u64),
            }),
            AuthError::BadRequest(_) => Self::new(ErrorCode::BadRequest, message),
            AuthError::Forbidden(_) => Self::new(ErrorCode::Forbidden, message),
            AuthError::Conflict(_) => Self::new(ErrorCode::Conflict, message),
            AuthError::NotFound(_) => Self::new(ErrorCode::NotFound, message),
            AuthError::PasskeyRequired => Self::new(ErrorCode::PasskeyRequired, message),
            AuthError::ReauthRequired => Self::new(ErrorCode::ReauthRequired, message),
            AuthError::PasskeyRejected(_) => Self::new(ErrorCode::InvalidCredentials, message),
            AuthError::Unavailable(_) => Self::new(ErrorCode::Unavailable, message),
            AuthError::Internal(err) => err.into(),
        }
    }
}

impl From<EditError<HostError>> for Failure {
    fn from(err: EditError<HostError>) -> Self {
        match err {
            EditError::Refused(err @ HostError::Invalid(ssh::HostError::NameTaken)) => {
                Self::new(ErrorCode::Conflict, err.to_string())
            }
            EditError::Refused(err @ HostError::NotFound(_)) => Self::new(ErrorCode::NotFound, err.to_string()),
            EditError::Refused(err) => Self::bad_request(err.to_string()),
            EditError::Failed(err) => err.into(),
        }
    }
}

impl From<CreateError> for Failure {
    fn from(err: CreateError) -> Self {
        match err {
            CreateError::BadRequest(message) => Self::bad_request(message),
            CreateError::Failed(err) => err.into(),
        }
    }
}
