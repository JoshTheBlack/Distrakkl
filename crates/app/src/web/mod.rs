//! The pages. Each one asks the same functions the API does, and turns the answer into HTML.

pub mod account;
pub mod admin;
pub mod assets;
pub mod calendar;
pub mod distrakt;
mod docs;
mod filters;
pub mod names;
pub mod news;
pub mod ranker;
pub mod share;
pub mod shell;
pub mod title;

use crate::{App, api, auth, error::Fail};
use axum::{
    Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{Method, header},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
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
        .route("/join/{ticket}", get(auth::join).post(auth::join_once))
        .route("/auth/start", get(auth::start))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/old", post(auth::old_login))
        .route("/auth/backchannel-logout", post(auth::backchannel_logout))
        .route("/auth/passkey/options", post(auth::passkey_options))
        .route("/auth/passkey/add", post(auth::passkey_add))
        .route("/auth/passkey/login", post(auth::passkey_login))
        .route("/assets/{version}/{file}", get(assets::serve))
        .route("/manifest.webmanifest", get(assets::manifest))
        .route("/health", get(|| async { "ok" }))
        .merge(docs::routes())
        .merge(api::router())
        .fallback(|| async { Fail::new(404, "There's nothing at this address.") })
        .layer(DefaultBodyLimit::max(20 << 20))
        .layer(middleware::from_fn_with_state(app.clone(), crate::headers))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn_with_state(app.clone(), at_home))
        .with_state(app)
}

/// On one's own computer, "localhost" and its numbers are different sites to a browser: only the
/// first can have passkeys, and it doesn't share its sign-ins. So everyone is brought to that one.
async fn at_home(State(app): State<Arc<App>>, r: Request, next: Next) -> Response {
    let host = r.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let own = |h: &str| matches!(h.rsplit_once(':').map_or(h, |h| h.0), "localhost" | "127.0.0.1" | "[::1]");
    let elsewhere = app.cfg.host() == "localhost" && own(host) && app.cfg.origin() != format!("http://{host}");
    if elsewhere && r.method() == Method::GET && r.uri().path() != "/health" {
        let path = r.uri().path_and_query().map_or("/", |p| p.as_str());
        return Redirect::temporary(&app.cfg.link(path)).into_response();
    }
    next.run(r).await
}
