//! The API. Everything a person or administrator can do in the app can be done here, through the
//! same functions the pages use.

mod account;
mod admin;
mod calendar;
mod ranker;
mod tracker;

use crate::{
    App,
    error::{ApiFail, Fail, Problem},
};
use axum::{
    Json, Router,
    extract::{FromRequest, FromRequestParts, Query, Request},
    http::{StatusCode, request::Parts},
    routing::get,
};
use serde::{Serialize, de::DeserializeOwned};
use std::sync::Arc;
use utoipa::{
    Modify, OpenApi, ToSchema,
    openapi::{
        self, ContentBuilder, RefOr, ResponseBuilder,
        security::{Http, HttpAuthScheme, SecurityScheme},
    },
};
use utoipa_axum::router::OpenApiRouter;

type Answer<T> = Result<Json<T>, ApiFail>;
/// For operations with nothing to tell but that they worked.
type Done = Result<StatusCode, ApiFail>;

const DONE: Done = Ok(StatusCode::NO_CONTENT);

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Distrakkl",
        description = "Everything you can do in Distrakkl, for programs.\n\nMake a key on your account page and send it as `Authorization: Bearer <key>`. A key acts as you, and one marked read-only can only use the operations that read.\n\nDays are written as 2026-12-31 and months as 2026-12. Moments are seconds since 1970. When something can't be done, the answer has an `error` that can be shown to a person."
    ),
    components(schemas(Problem)),
    security(("key" = [])),
    modifiers(&Finish)
)]
struct Doc;

struct Finish;

impl Modify for Finish {
    fn modify(&self, doc: &mut openapi::OpenApi) {
        let c = doc.components.get_or_insert_default();
        c.add_security_scheme("key", SecurityScheme::Http(Http::new(HttpAuthScheme::Bearer)));
    }
}

/// Says of every operation how it fails, which is the same for all of them.
fn describe_failure(doc: &mut openapi::OpenApi) {
    let content = ContentBuilder::new().schema(Some(openapi::Ref::from_schema_name("Problem"))).build();
    let problem = ResponseBuilder::new().description("It couldn't be done. `error` says why.").content("application/json", content).build();
    for item in doc.paths.paths.values_mut() {
        for o in [&mut item.get, &mut item.put, &mut item.post, &mut item.patch, &mut item.delete].into_iter().flatten() {
            o.responses.responses.insert("default".into(), RefOr::T(problem.clone()));
        }
    }
}

/// The body of a request. Unlike axum's own, what is wrong with it is answered like every other problem.
struct Body<T>(T);

impl<T: DeserializeOwned> FromRequest<Arc<App>> for Body<T> {
    type Rejection = ApiFail;
    async fn from_request(r: Request, app: &Arc<App>) -> Result<Self, ApiFail> {
        Json::<T>::from_request(r, app).await.map(|j| Body(j.0)).map_err(|e| Fail::bad(e.body_text()).into())
    }
}

/// The same for what comes after the question mark.
struct Asked<T>(T);

impl<T: DeserializeOwned> FromRequestParts<Arc<App>> for Asked<T> {
    type Rejection = ApiFail;
    async fn from_request_parts(p: &mut Parts, app: &Arc<App>) -> Result<Self, ApiFail> {
        Query::<T>::from_request_parts(p, app).await.map(|q| Asked(q.0)).map_err(|e| Fail::bad(e.body_text()).into())
    }
}

/// Something new was made.
#[derive(Serialize, ToSchema)]
struct Made {
    id: i64,
}

/// A line to show to a person.
#[derive(Serialize, ToSchema)]
struct Said {
    said: String,
}

/// An address, to open or to pass on.
#[derive(Serialize, ToSchema)]
struct Address {
    address: String,
}

fn day_of(s: &str) -> Result<i64, Fail> {
    distrakkl_rules::day::parse(s).ok_or_else(|| Fail::bad("Write days as 2026-12-31."))
}

fn month_of(s: &str) -> Result<i64, Fail> {
    distrakkl_rules::day::parse_month(s).ok_or_else(|| Fail::bad("Write months as 2026-12."))
}

fn operations() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::with_openapi(Doc::openapi())
        .merge(account::routes())
        .merge(calendar::routes())
        .merge(tracker::routes())
        .merge(ranker::routes())
        .merge(admin::routes())
}

pub fn document() -> openapi::OpenApi {
    let mut doc = operations().split_for_parts().1;
    describe_failure(&mut doc);
    doc
}

pub fn router() -> Router<Arc<App>> {
    let doc = Arc::new(document());
    operations()
        .split_for_parts()
        .0
        .route("/api/v1/openapi.json", get(move || async move { Json((*doc).clone()) }))
        .route("/api/{*rest}", axum::routing::any(|| async { ApiFail::from(Fail::new(404, "There is no such operation.")) }))
}
