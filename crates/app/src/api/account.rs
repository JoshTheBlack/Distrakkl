//! What someone can do with their own account.

use super::{Answer, Body, DONE, Done};
use crate::{
    App,
    auth::KeyUser,
    error::{ApiFail, Fail},
    ids::now,
    libraries::{Choices, Kind, Own, Server},
    links::{Link, Service},
    people::{Key, Passkey},
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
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
        .routes(routes!(keys, make_key))
        .routes(routes!(remove_key))
        .routes(routes!(passkeys))
        .routes(routes!(remove_passkey))
        .routes(routes!(end_sessions))
        .routes(routes!(links))
        .routes(routes!(unlink))
        .routes(routes!(read_again))
        .routes(routes!(watchlist))
        .routes(routes!(servers))
        .routes(routes!(save_server, remove_server))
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
}

/// Who the key belongs to.
#[utoipa::path(get, path = "/api/v1/me", tag = "Account", responses((status = 200, body = Me)))]
async fn me(State(app): State<Arc<App>>, KeyUser(u): KeyUser) -> Json<Me> {
    let picture = u.picture.map(|p| app.cfg.link(&format!("/pictures/{p}")));
    Json(Me { id: u.id, name: u.name, admin: u.admin, time_zone: u.zone_name, picture })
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

#[derive(Serialize, ToSchema)]
struct Settings {
    /// Your usual calendar filter, by kind of fact, such as `{"genre": "-news,-soap", "language": "en"}`.
    filter: BTreeMap<String, String>,
    /// The Discord emoji for each network.
    emoji: BTreeMap<String, String>,
    /// The one for networks not listed.
    default_emoji: String,
    nitro: bool,
}

/// Your settings.
#[utoipa::path(get, path = "/api/v1/me/settings", tag = "Account", responses((status = 200, body = Settings)))]
async fn settings(KeyUser(u): KeyUser) -> Json<Settings> {
    let p = u.prefs;
    Json(Settings { filter: p.filter, emoji: p.emoji, default_emoji: p.default_emoji, nitro: p.nitro })
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewSettings {
    /// Replaces the whole filter.
    filter: Option<BTreeMap<String, String>>,
    /// Emoji to change, by network. An empty one goes back to the usual emoji.
    #[serde(default)]
    emoji: BTreeMap<String, String>,
    default_emoji: Option<String>,
    nitro: Option<bool>,
}

/// Change some of your settings. What you leave out stays as it is.
#[utoipa::path(patch, path = "/api/v1/me/settings", tag = "Account", request_body = NewSettings, responses((status = 204)))]
async fn change_settings(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Body(n): Body<NewSettings>) -> Done {
    let mut p = u.prefs.clone();
    if let Some(f) = n.filter {
        p = p.with_filter(&distrakkl_rules::filter::Filter::parse(f.iter().map(|(k, v)| (k.as_str(), v.as_str()))));
    }
    p.set_emoji(n.default_emoji.as_deref(), n.emoji.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    p.nitro = n.nitro.unwrap_or(p.nitro);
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
    app.read_all_again(u.id, s);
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

/// Disconnect a server of your own.
#[utoipa::path(delete, path = "/api/v1/servers/{kind}", tag = "Account", params(("kind" = Kind, Path)), responses((status = 204)))]
async fn remove_server(State(app): State<Arc<App>>, KeyUser(u): KeyUser, Path(kind): Path<Kind>) -> Done {
    app.remove_server(&u, kind).await?;
    DONE
}
