//! What someone can do with their own account.

use super::{Answer, Body, DONE, Done, Made, Said};
use crate::{
    App,
    auth::KeyUser,
    calendar::Kind as Calendar,
    error::{ApiFail, Fail},
    hooks::{Hook, Wish},
    ids::now,
    letters::Letter,
    libraries::{Choices, Kind, Own, Server},
    links::{Link, Service},
    people::{Key, Passkey, read_filter},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};

pub fn routes() -> OpenApiRouter<Arc<App>> {
    OpenApiRouter::new()
        .routes(routes!(me, change_me, delete_me))
        .routes(routes!(set_picture, remove_picture))
        .routes(routes!(settings, change_settings))
        .routes(routes!(undo_filter))
        .routes(routes!(keys, make_key))
        .routes(routes!(remove_key))
        .routes(routes!(passkeys))
        .routes(routes!(remove_passkey, rename_passkey))
        .routes(routes!(picture_from, preview_from))
        .routes(routes!(picture_from_discord, preview_from_discord))
        .routes(routes!(set_email))
        .routes(routes!(send_letter))
        .routes(routes!(news))
        .routes(routes!(end_sessions))
        .routes(routes!(links))
        .routes(routes!(unlink))
        .routes(routes!(read_again))
        .routes(routes!(watchlist))
        .routes(routes!(servers))
        .routes(routes!(save_server, remove_server))
        .routes(routes!(choices))
        .routes(routes!(webhooks, make_webhook))
        .routes(routes!(change_webhook, remove_webhook))
        .routes(routes!(test_webhook))
}

#[derive(Serialize, ToSchema)]
struct Me {
    id: i64,
    name: String,
    admin: bool,
    /// Such as Europe/London.
    time_zone: String,
    /// The address of your picture.
    picture: Option<String>,
    /// Where you look after your account at the sign-in provider. Nothing if there is no such page.
    account_page: Option<String>,
}

/// Who the key belongs to.
#[utoipa::path(get, path = "/api/v1/me", tag = "Account", responses((status = 200, body = Me)))]
async fn me(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Me> {
    let account_page = app.account_page(&u).await?;
    let picture = u.picture.map(|p| app.cfg.link(&format!("/pictures/{p}")));
    Ok(Json(Me { id: u.id, name: u.name, admin: u.admin, time_zone: u.zone_name, picture, account_page }))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: Option<String>,
    time_zone: Option<String>,
}

/// Change your name or time zone.
#[utoipa::path(patch, path = "/api/v1/me", tag = "Account", request_body = Profile, responses((status = 204)))]
async fn change_me(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(p): Body<Profile>) -> Done {
    app.save_profile(&u, p.name.as_deref().unwrap_or(&u.name), p.time_zone.as_deref().unwrap_or(&u.zone_name)).await?;
    DONE
}

/// Delete your account and everything of yours. This can't be undone.
#[utoipa::path(delete, path = "/api/v1/me", tag = "Account", responses((status = 204)))]
async fn delete_me(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Done {
    app.delete_person(&u, u.id).await?;
    DONE
}

/// Set your picture: a PNG, JPEG or WebP file of up to 5 MB.
#[utoipa::path(put, path = "/api/v1/me/picture", tag = "Account", request_body(content = Vec<u8>, content_type = "application/octet-stream"), responses((status = 204)))]
async fn set_picture(State(app): State<Arc<App>>, KeyUser(u): KeyUser, body: Bytes) -> Done {
    app.set_picture(&u, body.to_vec()).await?;
    DONE
}

/// Remove your picture.
#[utoipa::path(delete, path = "/api/v1/me/picture", tag = "Account", responses((status = 204)))]
async fn remove_picture(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Done {
    app.remove_picture(&u).await?;
    DONE
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Which {
    /// The filter for films instead of the other one.
    #[serde(default)]
    films: bool,
}

/// Take back the last change to one of your usual filters. The latest 20 changes to each are kept.
#[utoipa::path(post, path = "/api/v1/me/filter/undo", tag = "Account", request_body = Which, responses((status = 204)))]
async fn undo_filter(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(w): Body<Which>) -> Done {
    app.undo_filter(&u, w.films).await?;
    DONE
}

#[derive(Serialize, ToSchema)]
struct Settings {
    /// Your usual calendar filter, by kind of fact, such as `{"genre": "-news,-soap", "language": "en"}`.
    filter: BTreeMap<String, String>,
    /// The one for films. Nothing means the same one.
    film_filter: Option<BTreeMap<String, String>>,
    /// Your usual filters are kept, but not used for now.
    filter_off: bool,
    /// Calendars show only posters.
    posters: bool,
    /// The calendar that opens first, such as premieres.
    start: String,
    /// The Discord emoji for each network.
    emoji: BTreeMap<String, String>,
    /// The one for networks not listed.
    default_emoji: String,
    nitro: bool,
    /// The regular emails you get.
    #[schema(value_type = Vec<Letter>)]
    emails: std::collections::BTreeSet<String>,
}

/// Your settings.
#[utoipa::path(get, path = "/api/v1/me/settings", tag = "Account", responses((status = 200, body = Settings)))]
async fn settings(KeyUser(u): KeyUser) -> Json<Settings> {
    let p = u.prefs;
    Json(Settings {
        filter: p.filter,
        film_filter: p.films,
        filter_off: p.paused,
        posters: p.posters,
        start: p.start,
        emoji: p.emoji,
        default_emoji: p.default_emoji,
        nitro: p.nitro,
        emails: p.mail,
    })
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewSettings {
    /// Replaces the whole filter.
    filter: Option<BTreeMap<String, String>>,
    /// Replaces the one for films. An empty one uses the other for films too.
    film_filter: Option<BTreeMap<String, String>>,
    filter_off: Option<bool>,
    posters: Option<bool>,
    start: Option<Calendar>,
    /// Emoji to change, by network. An empty one goes back to the usual emoji.
    #[serde(default)]
    emoji: BTreeMap<String, String>,
    default_emoji: Option<String>,
    nitro: Option<bool>,
    /// Replaces which regular emails you get.
    emails: Option<Vec<Letter>>,
}

/// Change some of your settings. What you leave out stays as it is.
#[utoipa::path(patch, path = "/api/v1/me/settings", tag = "Account", request_body = NewSettings, responses((status = 204)))]
async fn change_settings(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(n): Body<NewSettings>) -> Done {
    let mut p = u.prefs.clone();
    if let Some(f) = n.filter {
        p = p.refilter(false, Some(&read_filter(&f)));
    }
    if let Some(f) = n.film_filter {
        p = p.refilter(true, (!f.is_empty()).then(|| read_filter(&f)).as_ref());
    }
    p.paused = n.filter_off.unwrap_or(p.paused);
    p.posters = n.posters.unwrap_or(p.posters);
    p.start = n.start.map_or(p.start, |k| k.slug().into());
    p.set_emoji(n.default_emoji.as_deref(), n.emoji.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    p.nitro = n.nitro.unwrap_or(p.nitro);
    if let Some(l) = n.emails {
        p.mail = l.iter().map(|l| l.name().to_string()).collect();
    }
    app.save_prefs(&u, &p).await?;
    DONE
}

/// Your API keys.
#[utoipa::path(get, path = "/api/v1/keys", tag = "Account", responses((status = 200, body = Vec<Key>)))]
async fn keys(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Key>> {
    Ok(Json(app.keys(&u).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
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

/// Make another API key. It can't outlast the key it is made with.
#[utoipa::path(post, path = "/api/v1/keys", tag = "Account", request_body = NewKey, responses((status = 200, body = MadeKey)))]
async fn make_key(State(app): State<Arc<App>>, headers: HeaderMap, KeyUser(u): KeyUser, Body(k): Body<NewKey>) -> Answer<MadeKey> {
    // Otherwise a stolen key could make itself last for good.
    let ends = app.key_ends(&headers).await?;
    if ends > 0 && (k.days == 0 || now() + k.days * 86_400 > ends) {
        return Err(ApiFail(Fail::bad("A key can't make one that lasts longer than itself.")));
    }
    Ok(Json(MadeKey { key: app.make_key(&u, &k.name, k.writes, k.days).await? }))
}

/// Remove an API key.
#[utoipa::path(delete, path = "/api/v1/keys/{id}", tag = "Account", responses((status = 204)))]
async fn remove_key(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.remove_key(&u, id).await?;
    DONE
}

/// Your passkeys. Adding one takes a browser: open your account page.
#[utoipa::path(get, path = "/api/v1/passkeys", tag = "Account", responses((status = 200, body = Vec<Passkey>)))]
async fn passkeys(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Passkey>> {
    Ok(Json(app.passkeys(&u).await?))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

/// Rename a passkey.
#[utoipa::path(patch, path = "/api/v1/passkeys/{id}", tag = "Account", request_body = Named, responses((status = 204)))]
async fn rename_passkey(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<String>, Body(n): Body<Named>) -> Done {
    app.rename_passkey(&u, &id, &n.name).await?;
    DONE
}

/// Use the picture you have at a linked service.
#[utoipa::path(post, path = "/api/v1/me/picture/{service}", tag = "Account", params(("service" = Service, Path)), responses((status = 204)))]
async fn picture_from(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(s): Path<Service>) -> Done {
    app.picture_from(&u, s).await?;
    DONE
}

/// The picture you have at a linked service, before you use it.
#[utoipa::path(get, path = "/api/v1/me/picture/{service}", tag = "Account", params(("service" = Service, Path)), responses((status = 200, body = Vec<u8>, content_type = "image/webp")))]
async fn preview_from(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(s): Path<Service>) -> Result<Response, ApiFail> {
    Ok(([(header::CONTENT_TYPE, "image/webp")], app.preview_from(&u, s).await?).into_response())
}

/// The picture you had at Discord when you last signed in, before you use it.
#[utoipa::path(get, path = "/api/v1/me/picture/discord", tag = "Account", responses((status = 200, body = Vec<u8>, content_type = "image/webp")))]
async fn preview_from_discord(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Result<Response, ApiFail> {
    Ok(([(header::CONTENT_TYPE, "image/webp")], app.preview_from_discord(&u).await?).into_response())
}

/// Use the picture you had at Discord when you last signed in, if the sign-in provider named it.
#[utoipa::path(post, path = "/api/v1/me/picture/discord", tag = "Account", responses((status = 204)))]
async fn picture_from_discord(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Done {
    app.picture_from_discord(&u).await?;
    DONE
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Email {
    /// An empty one removes it.
    email: String,
}

/// Change your email address. A new one gets an email with a link that has to be opened first.
#[utoipa::path(put, path = "/api/v1/me/email", tag = "Account", request_body = Email, responses((status = 204)))]
async fn set_email(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(e): Body<Email>) -> Done {
    app.offer_email(&u, &e.email).await?;
    DONE
}

#[derive(Serialize, ToSchema)]
struct Sent {
    /// False when there was nothing to write about.
    sent: bool,
}

/// Send yourself one of the regular emails now.
#[utoipa::path(post, path = "/api/v1/me/emails/{kind}", tag = "Account", params(("kind" = Letter, Path)), responses((status = 200, body = Sent)))]
async fn send_letter(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(l): Path<Letter>) -> Answer<Sent> {
    Ok(Json(Sent { sent: app.send_letter_now(&u, l).await? }))
}

/// What's new in each version, as Markdown.
#[utoipa::path(get, path = "/api/v1/news", tag = "Account", responses((status = 200, body = String)))]
async fn news(KeyUser(_u): KeyUser) -> &'static str {
    crate::web::news::LOG
}

/// Remove a passkey.
#[utoipa::path(delete, path = "/api/v1/passkeys/{id}", tag = "Account", responses((status = 204)))]
async fn remove_passkey(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<String>) -> Done {
    app.remove_passkey(&u, &id).await?;
    DONE
}

/// Sign out of every browser.
#[utoipa::path(delete, path = "/api/v1/sessions", tag = "Account", responses((status = 204)))]
async fn end_sessions(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Done {
    app.sign_out_elsewhere(&u).await?;
    DONE
}

/// The Trakt, Simkl and TMDB accounts you've linked. Linking one takes a browser: open `/account/links`.
#[utoipa::path(get, path = "/api/v1/links", tag = "Account", responses((status = 200, body = Vec<Link>)))]
async fn links(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Link>> {
    Ok(Json(app.links(u.id).await?))
}

#[derive(Deserialize, utoipa::IntoParams)]
#[serde(deny_unknown_fields)]
struct Forget {
    /// Also delete what was read from there.
    #[serde(default)]
    forget: bool,
}

/// Unlink an account. Nothing on your lists there changes.
#[utoipa::path(delete, path = "/api/v1/links/{service}", tag = "Account", params(("service" = Service, Path), Forget), responses((status = 204)))]
async fn unlink(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(s): Path<Service>, super::Asked(f): super::Asked<Forget>) -> Done {
    app.unlink(&u, s, f.forget).await?;
    DONE
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Watchlist {
    on: bool,
}

/// Choose whether what you mark as watching is put on your watchlist at a service. Switching it on
/// for Simkl takes a browser, because Simkl asks you for permission.
#[utoipa::path(put, path = "/api/v1/links/{service}/watchlist", tag = "Account", params(("service" = Service, Path)), request_body = Watchlist, responses((status = 204)))]
async fn watchlist(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(s): Path<Service>, Body(w): Body<Watchlist>) -> Done {
    app.set_watchlist(&u, s, w.on).await?;
    DONE
}

/// Read everything at a linked account again, in the background.
#[utoipa::path(post, path = "/api/v1/links/{service}/read", tag = "Account", params(("service" = Service, Path)), responses((status = 204)))]
async fn read_again(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(s): Path<Service>) -> Done {
    if app.cfg.rehearsal {
        return Err(ApiFail(Fail::bad("Linked accounts aren't used on a rehearsal copy.")));
    }
    app.read_all_again(u.id, s).await?;
    DONE
}

/// The Sonarr, Radarr and Seerr servers of your own.
#[utoipa::path(get, path = "/api/v1/servers", tag = "Account", responses((status = 200, body = Vec<Own>)))]
async fn servers(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Own>> {
    Ok(Json(app.own_servers(&u).await?))
}

/// Connect a server of your own, or change it. Leave the key empty to keep the one that is saved.
#[utoipa::path(put, path = "/api/v1/servers/{kind}", tag = "Account", params(("kind" = Kind, Path)), request_body = Server, responses((status = 200, body = Choices)))]
async fn save_server(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(kind): Path<Kind>, Body(s): Body<Server>) -> Answer<Choices> {
    Ok(Json(app.save_server(&u, kind, s).await?))
}

/// Ask a server of your own what there is to choose from, before saving it. Leave the key empty to use the one that is saved.
#[utoipa::path(post, path = "/api/v1/servers/{kind}/choices", tag = "Account", params(("kind" = Kind, Path)), request_body = Server, responses((status = 200, body = Choices)))]
async fn choices(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(kind): Path<Kind>, Body(s): Body<Server>) -> Answer<Choices> {
    Ok(Json(app.choices_at(&u, kind, false, s).await?))
}

/// Disconnect a server of your own.
#[utoipa::path(delete, path = "/api/v1/servers/{kind}", tag = "Account", params(("kind" = Kind, Path)), responses((status = 204)))]
async fn remove_server(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(kind): Path<Kind>) -> Done {
    app.remove_server(&u, kind).await?;
    DONE
}

/// Your webhooks: the addresses that are told when something happens here.
#[utoipa::path(get, path = "/api/v1/webhooks", tag = "Account", responses((status = 200, body = Vec<Hook>)))]
async fn webhooks(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Answer<Vec<Hook>> {
    Ok(Json(app.hooks(&u).await?))
}

/// Make a webhook.
#[utoipa::path(post, path = "/api/v1/webhooks", tag = "Account", request_body = Wish, responses((status = 200, body = Made)))]
async fn make_webhook(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(w): Body<Wish>) -> Answer<Made> {
    Ok(Json(Made { id: app.save_hook(&u, None, &w).await? }))
}

/// Change a webhook. What is waiting to be sent is forgotten.
#[utoipa::path(put, path = "/api/v1/webhooks/{id}", tag = "Account", request_body = Wish, responses((status = 204)))]
async fn change_webhook(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>, Body(w): Body<Wish>) -> Done {
    app.save_hook(&u, Some(id), &w).await?;
    DONE
}

/// Remove a webhook.
#[utoipa::path(delete, path = "/api/v1/webhooks/{id}", tag = "Account", responses((status = 204)))]
async fn remove_webhook(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Done {
    app.remove_hook(&u, id).await?;
    DONE
}

/// Send an example to a webhook now.
#[utoipa::path(post, path = "/api/v1/webhooks/{id}/test", tag = "Account", responses((status = 200, body = Said)))]
async fn test_webhook(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(id): Path<i64>) -> Answer<Said> {
    Ok(Json(Said { said: app.test_hook(&u, id).await? }))
}
