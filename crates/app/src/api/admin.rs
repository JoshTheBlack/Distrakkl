//! What only administrators can do.

use super::{Address, Answer, Body, DONE, Done, Said};
use crate::{
    App,
    admin::{Account, Attention, Entry, Job, Tried, Upgrade},
    auth::KeyAdmin,
    error::Fail,
    invite::{Invited, Pending},
    libraries::{Choices, Kind as Library, Server},
    people::{Identity, Open, Person},
    settings::Current,
    shares::Retired,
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
        .routes(routes!(identities, link_identity))
        .routes(routes!(unlink_identity))
        .routes(routes!(empty_person))
        .routes(routes!(accounts))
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
        .routes(routes!(choices))
        .routes(routes!(leave_provider))
}

/// What needs an administrator's attention.
#[utoipa::path(get, path = "/api/v1/admin/attention", tag = "Administration", responses((status = 200, body = Vec<Attention>)))]
async fn attention(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Attention>> {
    Ok(Json(app.attention(&u).await?))
}

/// What people and administrators did lately.
#[utoipa::path(get, path = "/api/v1/admin/activity", tag = "Administration", responses((status = 200, body = Vec<Entry>)))]
async fn activity(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Entry>> {
    Ok(Json(app.activity(&u).await?))
}

/// The background work.
#[utoipa::path(get, path = "/api/v1/admin/jobs", tag = "Administration", responses((status = 200, body = Vec<Job>)))]
async fn jobs(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Job>> {
    Ok(Json(app.jobs(&u).await?))
}

/// Run a job now.
#[utoipa::path(post, path = "/api/v1/admin/jobs/{name}/run", tag = "Administration", responses((status = 204)))]
async fn run_job(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin, Path(name): Path<String>) -> Done {
    app.run_soon(&name).await?;
    DONE
}

/// Everyone with an account.
#[utoipa::path(get, path = "/api/v1/admin/people", tag = "Administration", responses((status = 200, body = Vec<Person>)))]
async fn people(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin) -> Answer<Vec<Person>> {
    Ok(Json(app.people(&u).await?))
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

/// The accounts at the sign-in provider that someone can sign in with.
#[utoipa::path(get, path = "/api/v1/admin/people/{id}/identities", tag = "Administration", responses((status = 200, body = Vec<Identity>)))]
async fn identities(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Answer<Vec<Identity>> {
    Ok(Json(app.identities(&u, id).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewIdentity {
    /// The provider's own ID for the person, which it sends as `sub`. Not their name or email address.
    subject: String,
}

/// Connect an account at the sign-in provider to someone here. Whoever has that account can then sign in as them.
#[utoipa::path(post, path = "/api/v1/admin/people/{id}/identities", tag = "Administration", request_body = NewIdentity, responses((status = 200, body = Identity)))]
async fn link_identity(
    State(app): State<Arc<App>>,
    KeyAdmin(u): KeyAdmin,
    Path(id): Path<i64>,
    Body(n): Body<NewIdentity>,
) -> Answer<Identity> {
    Ok(Json(app.link_identity(&u, id, &n.subject).await?))
}

/// Disconnect such an account, and sign the person out.
#[utoipa::path(delete, path = "/api/v1/admin/people/{id}/identities/{identity}", tag = "Administration", responses((status = 204)))]
async fn unlink_identity(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path((id, identity)): Path<(i64, String)>) -> Done {
    app.unlink_identity(&u, id, &identity).await?;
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

/// The Trakt and Simkl accounts someone has linked.
#[utoipa::path(get, path = "/api/v1/admin/people/{id}/accounts", tag = "Administration", responses((status = 200, body = Vec<Account>)))]
async fn accounts(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(id): Path<i64>) -> Answer<Vec<Account>> {
    Ok(Json(app.accounts_of(&u, id).await?))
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

/// Every setting, what it's for and what it is now.
#[utoipa::path(get, path = "/api/v1/admin/settings", tag = "Administration", responses((status = 200, body = Vec<Current>)))]
async fn settings(State(app): State<Arc<App>>, KeyAdmin(_u): KeyAdmin) -> Json<Vec<Current>> {
    Json(app.current())
}

/// Change settings, by name. All of them are saved, or none if one isn't right.
#[utoipa::path(patch, path = "/api/v1/admin/settings", tag = "Administration", request_body = BTreeMap<String, String>, responses((status = 204)))]
async fn save_settings(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Body(new): Body<BTreeMap<String, String>>) -> Done {
    app.save_settings(&u, &new.into_iter().collect::<Vec<_>>()).await?;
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

/// Ask a server that is shared what there is to choose from, before saving it. Leave the key empty to use the one that is saved.
#[utoipa::path(post, path = "/api/v1/admin/servers/{kind}/choices", tag = "Administration", params(("kind" = Library, Path)), request_body = Server, responses((status = 200, body = Choices)))]
async fn choices(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(kind): Path<Library>, Body(s): Body<Server>) -> Answer<Choices> {
    Ok(Json(app.choices_at(&u, kind, true, s).await?))
}

/// Try out the settings of one page: titles, libraries, email or invites.
#[utoipa::path(post, path = "/api/v1/admin/settings/{page}/test", tag = "Administration", responses((status = 200, body = Vec<Tried>)))]
async fn test(State(app): State<Arc<App>>, KeyAdmin(u): KeyAdmin, Path(page): Path<String>) -> Answer<Vec<Tried>> {
    Ok(Json(app.try_settings(&u, &page).await?.ok_or_else(|| Fail::missing("page"))?))
}
