//! What only administrators can do.

use super::{Address, Answer, Body, DONE, Done, Said};
use crate::{
    App,
    auth::KeyAdmin,
    error::Fail,
    invite::{Invited, Pending},
    people::{Open, Person},
    settings::{Kind, SETTINGS, Setting},
    shares::Retired,
    web::admin::{Attention, Tried, Upgrade},
};
use axum::{
    Json,
    extract::{Path, State},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn routes() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::new()
        .routes(routes!(attention))
        .routes(routes!(activity))
        .routes(routes!(jobs))
        .routes(routes!(run_job))
        .routes(routes!(people))
        .routes(routes!(change_person, delete_person))
        .routes(routes!(sign_out))
        .routes(routes!(forget_sign_in))
        .routes(routes!(empty_person))
        .routes(routes!(open_links))
        .routes(routes!(cancel_link))
        .routes(routes!(retired))
        .routes(routes!(release))
        .routes(routes!(upgrade))
        .routes(routes!(new_link))
        .routes(routes!(link))
        .routes(routes!(mail_link))
        .routes(routes!(mail_unswitched))
        .routes(routes!(invited, invite))
        .routes(routes!(cancel_invite))
        .routes(routes!(invite_link))
        .routes(routes!(mail_invite))
        .routes(routes!(settings, save_settings))
        .routes(routes!(test))
        .routes(routes!(leave_provider))
}

/// What needs an administrator's attention.
#[utoipa::path(get, path = "/api/v1/admin/attention", tag = "Administration", responses((status = 200, body = Vec<Attention>)))]
async fn attention(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin) -> Answer<Vec<Attention>> {
    Ok(Json(app.attention().await?))
}

#[derive(Serialize, ToSchema)]
struct Entry {
    at: i64,
    who: String,
    what: String,
}

/// What people and administrators did lately.
#[utoipa::path(get, path = "/api/v1/admin/activity", tag = "Administration", responses((status = 200, body = Vec<Entry>)))]
async fn activity(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin) -> Answer<Vec<Entry>> {
    let rows = app.db.rows("SELECT at, who, what FROM audit ORDER BY at DESC LIMIT 300", &[]).await?;
    Ok(Json(rows.into_iter().map(|mut r| Entry { at: r.int(0), who: r.take(1), what: r.take(2) }).collect()))
}

#[derive(Serialize, ToSchema)]
struct Job {
    name: String,
    due: i64,
    ran: i64,
    /// How often it failed in a row.
    failed: i64,
    result: String,
}

/// The background work.
#[utoipa::path(get, path = "/api/v1/admin/jobs", tag = "Administration", responses((status = 200, body = Vec<Job>)))]
async fn jobs(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin) -> Answer<Vec<Job>> {
    let rows = app.db.rows("SELECT name, due, ran, failed, note FROM job ORDER BY name", &[]).await?;
    Ok(Json(
        rows.into_iter().map(|mut r| Job { name: r.take(0), due: r.int(1), ran: r.int(2), failed: r.int(3), result: r.take(4) }).collect(),
    ))
}

/// Run a job now.
#[utoipa::path(post, path = "/api/v1/admin/jobs/{name}/run", tag = "Administration", responses((status = 204)))]
async fn run_job(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin, Path(name): Path<String>) -> Done {
    app.run_soon(&name).await?;
    DONE
}

/// Everyone with an account.
#[utoipa::path(get, path = "/api/v1/admin/people", tag = "Administration", responses((status = 200, body = Vec<Person>)))]
async fn people(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin) -> Answer<Vec<Person>> {
    Ok(Json(app.people().await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct PersonChange {
    /// An empty one removes it.
    email: Option<String>,
    admin: Option<bool>,
    /// Switched off: can't sign in, but nothing of theirs is deleted.
    disabled: Option<bool>,
}

/// Change someone's account.
#[utoipa::path(patch, path = "/api/v1/admin/people/{id}", tag = "Administration", request_body = PersonChange, responses((status = 204)))]
async fn change_person(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>, Body(c): Body<PersonChange>) -> Done {
    if let Some(e) = &c.email {
        app.set_email(&u, id, e).await?;
    }
    if let Some(on) = c.admin {
        app.set_admin(&u, id, on).await?;
    }
    if let Some(off) = c.disabled {
        app.set_disabled(&u, id, off).await?;
    }
    DONE
}

/// Delete someone and everything of theirs. This can't be undone.
#[utoipa::path(delete, path = "/api/v1/admin/people/{id}", tag = "Administration", responses((status = 204)))]
async fn delete_person(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Done {
    app.delete_person(&u, id).await?;
    DONE
}

/// Sign someone out everywhere.
#[utoipa::path(delete, path = "/api/v1/admin/people/{id}/sessions", tag = "Administration", responses((status = 204)))]
async fn sign_out(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Done {
    app.sign_out(&u, id).await?;
    DONE
}

/// Remove every way someone has of signing in, API keys included. What is theirs stays.
#[utoipa::path(delete, path = "/api/v1/admin/people/{id}/sign-in", tag = "Administration", responses((status = 204)))]
async fn forget_sign_in(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Done {
    app.forget_sign_in(&u, id).await?;
    DONE
}

/// Delete everything of someone's but the account itself. This can't be undone.
#[utoipa::path(delete, path = "/api/v1/admin/people/{id}/data", tag = "Administration", responses((status = 204)))]
async fn empty_person(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Done {
    app.empty_person(&u, id).await?;
    DONE
}

/// One-time links nobody has used yet.
#[utoipa::path(get, path = "/api/v1/admin/links", tag = "Administration", responses((status = 200, body = Vec<Open>)))]
async fn open_links(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Open>> {
    Ok(Json(app.open_links(&u).await?))
}

/// Cancel a one-time link.
#[utoipa::path(delete, path = "/api/v1/admin/links/{id}", tag = "Administration", responses((status = 204)))]
async fn cancel_link(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<String>) -> Done {
    app.cancel_link(&u, &id).await?;
    DONE
}

/// Addresses of shared pages that are kept from being used by anyone but their old owner.
#[utoipa::path(get, path = "/api/v1/admin/addresses", tag = "Administration", responses((status = 200, body = Vec<Retired>)))]
async fn retired(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Retired>> {
    Ok(Json(app.retired(&u).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Release {
    /// The end of the address, such as c/films.
    path: String,
}

/// Let anyone use such an address again.
#[utoipa::path(post, path = "/api/v1/admin/addresses/release", tag = "Administration", request_body = Release, responses((status = 204)))]
async fn release(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Body(r): Body<Release>) -> Done {
    app.release(&u, &r.path).await?;
    DONE
}

/// What came along from the previous version, and what didn't.
#[utoipa::path(get, path = "/api/v1/admin/upgrade", tag = "Administration", responses((status = 200, body = Upgrade)))]
async fn upgrade(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Upgrade> {
    Ok(Json(app.upgrade(&u).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Newcomer {
    /// They can change it.
    #[serde(default)]
    name: String,
}

/// Make a one-time link for a new person. Only where people sign in with passkeys.
#[utoipa::path(post, path = "/api/v1/admin/people", tag = "Administration", request_body = Newcomer, responses((status = 200, body = Address)))]
async fn new_link(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Body(n): Body<Newcomer>) -> Answer<Address> {
    Ok(Json(Address { address: app.sign_in_link(&u, None, &n.name).await? }))
}

/// Make a one-time link with which someone can set up a new way of signing in.
#[utoipa::path(post, path = "/api/v1/admin/people/{id}/link", tag = "Administration", responses((status = 200, body = Address)))]
async fn link(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Answer<Address> {
    Ok(Json(Address { address: app.sign_in_link(&u, Some(id), "").await? }))
}

/// Email someone such a link.
#[utoipa::path(post, path = "/api/v1/admin/people/{id}/link/email", tag = "Administration", responses((status = 204)))]
async fn mail_link(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Done {
    app.mail_link(&u, id).await?;
    DONE
}

/// Email such a link to everyone who still has a password from the previous version.
#[utoipa::path(post, path = "/api/v1/admin/people/email-links", tag = "Administration", responses((status = 200, body = Said)))]
async fn mail_unswitched(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Said> {
    Ok(Json(Said { said: format!("Emailed {} people.", app.mail_unswitched(&u).await?) }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewInvite {
    email: String,
    /// Also email it to them.
    #[serde(default)]
    send: bool,
}

/// Everyone who was invited and hasn't signed in yet.
#[utoipa::path(get, path = "/api/v1/admin/invitations", tag = "Administration", responses((status = 200, body = Vec<Pending>)))]
async fn invited(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Pending>> {
    Ok(Json(app.invited(&u).await?))
}

/// Have the sign-in provider invite someone. An earlier invitation of the same address stops working.
#[utoipa::path(post, path = "/api/v1/admin/invitations", tag = "Administration", request_body = NewInvite, responses((status = 200, body = Invited)))]
async fn invite(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Body(i): Body<NewInvite>) -> Answer<Invited> {
    Ok(Json(app.invite(&u, &i.email, i.send).await?))
}

/// Cancel an invitation that hasn't been used, or take one that ran out off the list.
#[utoipa::path(delete, path = "/api/v1/admin/invitations/{id}", tag = "Administration", responses((status = 204)))]
async fn cancel_invite(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<String>) -> Done {
    app.cancel_invite(&u, &id).await?;
    DONE
}

/// The link of an invitation that still works.
#[utoipa::path(get, path = "/api/v1/admin/invitations/{id}/link", tag = "Administration", responses((status = 200, body = Invited)))]
async fn invite_link(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<String>) -> Answer<Invited> {
    Ok(Json(app.invite_link(&u, &id).await?))
}

/// Email an invitation once more.
#[utoipa::path(post, path = "/api/v1/admin/invitations/{id}/email", tag = "Administration", responses((status = 204)))]
async fn mail_invite(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<String>) -> Done {
    app.mail_invite_again(&u, &id).await?;
    DONE
}

#[derive(Serialize, ToSchema)]
struct Current {
    #[serde(flatten)]
    setting: Setting,
    /// Never given for a secret.
    value: Option<String>,
    /// Whether it is filled in.
    set: bool,
}

/// Every setting, what it's for and what it is now.
#[utoipa::path(get, path = "/api/v1/admin/settings", tag = "Administration", responses((status = 200, body = Vec<Current>)))]
async fn settings(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin) -> Json<Vec<Current>> {
    let now = app.settings();
    let one = |s: &Setting| Current {
        setting: *s,
        value: now.get(s.name).filter(|_| s.kind != Kind::Secret).cloned(),
        set: now.contains_key(s.name),
    };
    Json(SETTINGS.iter().map(one).collect())
}

/// Change settings, by name. All of them are saved, or none if one isn't right.
#[utoipa::path(patch, path = "/api/v1/admin/settings", tag = "Administration", request_body = BTreeMap<String, String>, responses((status = 204)))]
async fn save_settings(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Body(new): Body<BTreeMap<String, String>>) -> Done {
    app.save_settings(&u.name, &new.into_iter().collect::<Vec<_>>()).await?;
    DONE
}

#[derive(Serialize, ToSchema)]
struct Way {
    /// A one-time link to make a passkey with, if you have none.
    link: Option<String>,
}

/// Go back from the sign-in provider to passkeys. Switching to one takes a browser: open `/admin/settings/signin`.
#[utoipa::path(delete, path = "/api/v1/admin/provider", tag = "Administration", responses((status = 200, body = Way)))]
async fn leave_provider(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Way> {
    Ok(Json(Way { link: app.leave_provider(&u).await? }))
}

/// Try out the settings of one page: titles, libraries, email or invites.
#[utoipa::path(post, path = "/api/v1/admin/settings/{page}/test", tag = "Administration", responses((status = 200, body = Vec<Tried>)))]
async fn test(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(page): Path<String>) -> Answer<Vec<Tried>> {
    Ok(Json(app.try_settings(&u, &page).await?.ok_or_else(|| Fail::missing("page"))?))
}
