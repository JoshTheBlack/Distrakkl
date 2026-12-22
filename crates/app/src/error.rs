//! One error type. `message` is safe to show to anyone; `detail` goes to the log only.

use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};

#[derive(Debug)]
pub struct Fail {
    pub status: StatusCode,
    pub message: String,
    pub detail: String,
}

pub type Res<T> = Result<T, Fail>;

impl Fail {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        Self { status, message: message.into(), detail: String::new() }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(400, message)
    }

    pub fn missing(what: &str) -> Self {
        Self::new(404, format!("There is no such {what}. It may have been removed."))
    }

    /// Someone else, or the same person in another tab, got there first.
    pub fn stale() -> Self {
        Self::new(409, "This changed somewhere else since the page was opened. Reload the page and try again.")
    }

    pub fn detail(mut self, detail: impl ToString) -> Self {
        self.detail = detail.to_string();
        self
    }

    pub fn log(&self) {
        if self.status.is_server_error() || !self.detail.is_empty() {
            tracing::warn!(status = self.status.as_u16(), detail = self.detail, "{}", self.message);
        }
    }
}

impl From<distrakkl_store::Error> for Fail {
    fn from(e: distrakkl_store::Error) -> Self {
        match e {
            distrakkl_store::Error::Conflict => Self::stale(),
            distrakkl_store::Error::Duplicate => Self::new(409, "That already exists."),
            e => Self::new(500, "Something went wrong while reading or saving. Nothing was changed.").detail(e),
        }
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        self.log();
        let title = if self.status.is_server_error() { "Something went wrong" } else { "That didn't work" };
        (self.status, crate::web::shell::message(title, &self.message)).into_response()
    }
}

/// The same, for programs.
pub struct ApiFail(pub Fail);

impl<T: Into<Fail>> From<T> for ApiFail {
    fn from(f: T) -> Self {
        Self(f.into())
    }
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct Problem {
    /// What went wrong, in words that can be shown to a person.
    pub error: String,
}

impl IntoResponse for ApiFail {
    fn into_response(self) -> Response {
        self.0.log();
        (self.0.status, Json(Problem { error: self.0.message })).into_response()
    }
}
