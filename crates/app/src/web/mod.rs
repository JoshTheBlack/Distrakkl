//! The pages. Each one asks the same functions the API does, and turns the answer into HTML.

pub mod account;
pub mod admin;
pub mod assets;
pub mod calendar;
pub mod distrakt;
mod docs;
pub mod names;
pub mod news;
pub mod ranker;
pub mod share;
pub mod shell;
pub mod title;

use crate::{App, api, auth, error::Fail};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware,
    response::Redirect,
    routing::{get, post},
};
use std::sync::Arc;
use tower_http::compression::CompressionLayer;

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Redirect::to("/calendar") }))
        .merge(account::routes())
        .merge(admin::routes())
        .merge(calendar::routes())
        .merge(title::routes())
        .merge(distrakt::routes())
        .merge(ranker::routes())
        .merge(share::routes())
        .merge(news::routes())
        .route("/login", get(auth::login_page))
        .route("/logout", post(auth::logout))
        .route("/welcome", get(auth::welcome).post(auth::welcome_done))
        .route("/join/{ticket}", get(auth::join))
        .route("/auth/start", get(auth::start))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/old", post(auth::old_login))
        .route("/auth/backchannel-logout", post(auth::backchannel_logout))
        .route("/auth/passkey/options", post(auth::passkey_options))
        .route("/auth/passkey/add", post(auth::passkey_add))
        .route("/auth/passkey/login", post(auth::passkey_login))
        .route("/assets/{version}/{file}", get(assets::serve))
        .route("/health", get(|| async { "ok" }))
        .merge(docs::routes())
        .merge(api::router())
        .fallback(|| async { Fail::new(404, "There's nothing at this address.") })
        .layer(DefaultBodyLimit::max(20 << 20))
        .layer(middleware::from_fn_with_state(app.clone(), crate::headers))
        .layer(CompressionLayer::new())
        .with_state(app)
}
