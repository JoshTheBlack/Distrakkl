//! The API. Everything a person or administrator can do in the app can be done here, through the
//! same functions.

use crate::{
    App,
    auth::{KeyAdmin, KeyUser},
    error::{ApiFail, Problem},
    people::{Key, Person},
};
use axum::{Json, Router, extract::State, routing::get};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use utoipa::{
    Modify, OpenApi, ToSchema,
    openapi::security::{Http, HttpAuthScheme, SecurityScheme},
};
use utoipa_axum::{router::OpenApiRouter, routes};

type Answer<T> = Result<Json<T>, ApiFail>;

#[derive(OpenApi)]
#[openapi(
    info(title = "Distrakkl", description = "Everything you can do in Distrakkl, for programs. Make a key on your account page and send it as `Authorization: Bearer <key>`."),
    components(schemas(Problem)),
    security(("key" = [])),
    modifiers(&KeyScheme)
)]
struct Doc;

struct KeyScheme;

impl Modify for KeyScheme {
    fn modify(&self, doc: &mut utoipa::openapi::OpenApi) {
        let c = doc.components.get_or_insert_default();
        c.add_security_scheme("key", SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)));
    }
}

fn operations() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::with_openapi(Doc::openapi()).routes(routes!(me)).routes(routes!(list_keys, make_key)).routes(routes!(list_people))
}

pub fn router() -> Router<Arc<App>> {
    let (router, doc) = operations().split_for_parts();
    let doc = Arc::new(doc);
    router.route("/api/v1/openapi.json", get(move || async move { Json((*doc).clone()) }))
}

#[derive(Serialize, ToSchema)]
struct Me {
    id: i64,
    name: String,
    admin: bool,
    /// Such as Europe/London.
    time_zone: String,
}

/// Who the key belongs to.
#[utoipa::path(get, path = "/api/v1/me", tag = "Account", responses((status = 200, body = Me)))]
async fn me(KeyUser(u): KeyUser) -> Json<Me> {
    Json(Me { id: u.id, name: u.name, admin: u.admin, time_zone: u.zone_name })
}

/// Your API keys.
#[utoipa::path(get, path = "/api/v1/keys", tag = "Account", responses((status = 200, body = Vec<Key>)))]
async fn list_keys(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Key>> {
    Ok(Json(app.keys(&u).await?))
}

#[derive(Deserialize, ToSchema)]
struct NewKey {
    name: String,
    /// Whether it may change things.
    #[serde(default)]
    writes: bool,
    /// How many days it works for; 0 for no end.
    days: i64,
}

#[derive(Serialize, ToSchema)]
struct MadeKey {
    /// Shown this once.
    key: String,
}

/// Make another API key.
#[utoipa::path(post, path = "/api/v1/keys", tag = "Account", request_body = NewKey, responses((status = 200, body = MadeKey)))]
async fn make_key(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Json(k): Json<NewKey>) -> Answer<MadeKey> {
    Ok(Json(MadeKey { key: app.make_key(&u, &k.name, k.writes, k.days).await? }))
}

/// Everyone with an account.
#[utoipa::path(get, path = "/api/v1/admin/people", tag = "Administration", responses((status = 200, body = Vec<Person>)))]
async fn list_people(State(app): State<Arc<App>>, KeyAdmin(_): KeyAdmin) -> Answer<Vec<Person>> {
    Ok(Json(app.people().await?))
}
