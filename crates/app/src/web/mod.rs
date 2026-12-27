//! The pages. Each one asks the same functions the API does, and turns the answer into HTML.

pub mod account;
pub mod admin;
mod arrivals;
pub mod assets;
pub mod calendar;
pub mod distrakt;
mod docs;
mod filters;
mod hooks;
pub mod news;
pub mod ranker;
mod servers;
pub mod share;
pub mod shell;
pub mod title;

use crate::{
    App, api, auth,
    error::{ApiFail, Fail},
    version::VERSION,
};
use axum::{
    Json, Router,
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
        .merge(arrivals::routes())
        .merge(title::routes())
        .merge(distrakt::routes())
        .merge(ranker::routes())
        .merge(share::routes())
        .merge(servers::routes())
        .merge(hooks::routes())
        .merge(news::routes())
        .route("/login", get(auth::login_page))
        .route("/logout", post(auth::logout))
        .route("/welcome", get(auth::welcome).post(auth::welcome_done))
        .route("/join/{ticket}", get(auth::join).post(auth::join_once))
        .route("/auth/start", get(auth::start))
        .route("/auth/sign-up", get(auth::sign_up))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/old", post(auth::old_login))
        .route("/auth/backchannel-logout", post(auth::backchannel_logout))
        .route("/auth/passkey/options", post(auth::passkey_options))
        .route("/auth/passkey/add", post(auth::passkey_add))
        .route("/auth/passkey/login", post(auth::passkey_login))
        .route("/assets/{version}/{file}", get(assets::serve))
        .route("/manifest.webmanifest", get(assets::manifest))
        .route("/health", get(|| async { "ok" }))
        .route("/version", get(|| async { Json(VERSION) }))
        .merge(docs::routes())
        .merge(api::router())
        .fallback(|| async { Fail::new(404, "There's nothing at this address.") })
        .layer(DefaultBodyLimit::max(20 << 20))
        .layer(middleware::from_fn(to_the_end))
        .layer(middleware::from_fn_with_state(app.clone(), crate::headers))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn_with_state(app.clone(), at_home))
        .with_state(app)
}

/// Answers each request in a task of its own. A browser that goes away would otherwise stop the work
/// at any point, such as between renewing a login and writing the new one down. And should answering
/// fail in a way nobody thought of, that costs one page and not the whole app.
async fn to_the_end(r: Request, next: Next) -> Response {
    let api = r.uri().path().starts_with("/api/");
    tokio::spawn(next.run(r)).await.unwrap_or_else(|e| {
        let f = Fail::new(500, "Something went wrong. Try again.").detail(e);
        if api { ApiFail(f).into_response() } else { f.into_response() }
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    async fn breaks() -> &'static str {
        panic!("on purpose")
    }

    #[tokio::test]
    async fn a_page_that_breaks_leaves_the_rest_standing() {
        let app: Router = Router::new()
            .route("/api/broken", get(breaks))
            .route("/broken", get(breaks))
            .route("/fine", get(|| async { "ok" }))
            .layer(middleware::from_fn(to_the_end));
        let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", door.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(door, app).await });
        let ask = |path: &str| {
            let r = reqwest::get(format!("{at}{path}"));
            async move {
                let r = r.await.unwrap();
                (r.status().as_u16(), r.text().await.unwrap())
            }
        };
        let (status, body) = ask("/broken").await;
        assert!(status == 500 && body.contains("<html") && !body.contains("on purpose"), "{body}");
        assert_eq!(ask("/api/broken").await, (500, "{\"error\":\"Something went wrong. Try again.\"}".into()));
        assert_eq!(ask("/fine").await.0, 200);
    }
}
