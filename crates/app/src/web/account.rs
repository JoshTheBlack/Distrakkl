//! Your own account: name, picture, ways to sign in, and keys.

use super::shell::{self, At, act, ask, csrf, page};
use crate::{
    App,
    auth::{Posted, User, check_csrf, cookie},
    error::{Fail, Res},
    libraries::{Kind, Server},
    links::Service,
};
use axum::{
    Router,
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::day;
use maud::{Html, html};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/account", get(show))
        .route("/account/profile", post(profile))
        .route("/account/picture", post(picture))
        .route("/account/picture/remove", post(remove_picture))
        .route("/account/keys", post(make_key))
        .route("/account/keys/remove", post(remove_key))
        .route("/account/passkeys/remove", post(remove_passkey))
        .route("/account/sessions/end", post(end_sessions))
        .route("/account/delete", post(delete))
        .route("/account/links", get(links))
        .route("/account/links/start", get(start_link))
        .route("/account/links/do", post(change_link))
        .route("/account/servers", get(servers).post(change_server))
        .route("/auth/{service}/callback", get(finish_link))
        .route("/pictures/{name}", get(serve_picture))
}

/// A moment as the day it was for this person.
pub fn when(u: &User, at: i64) -> String {
    if at == 0 {
        return "never".into();
    }
    let d = day::date(day::of_moment(at, &u.zone));
    d.strftime("%-d %b %Y").to_string()
}

/// Shows something that can only be shown once, with a button to copy it.
pub fn once(what: &str, value: &str, note: &str) -> Html {
    html! {
        div.panel.stack {
            h2 { (what) }
            p { "Copy it now. It isn't kept, so it can't be shown again." }
            div.row { input.grow id="once" value=(value) readonly aria-label=(what); button.main data-copy="#once" { "Copy" } }
            p.dim { (note) }
        }
    }
}

async fn show(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    let keys = app.keys(&u).await?;
    let passkeys = if app.cfg.oidc.is_none() { app.passkeys(&u).await? } else { vec![] };
    let body = html! {
        h1 { "Your account" }
        div.cols {
            section.panel.stack {
                h2 { "You" }
                form.stack method="post" action="/account/profile" {
                    (csrf(&u))
                    label { "Name" input name="name" value=(u.name) maxlength="100" required; }
                    label { "Time zone" input name="zone" value=(u.zone_name) data-zone list="zones" required; }
                    datalist id="zones" { @for z in jiff::tz::db().available() { option value=(z) {} } }
                    p { button.main { "Save" } }
                }
                form.stack method="post" action="/account/picture" enctype="multipart/form-data" {
                    (csrf(&u))
                    label { "Picture" input type="file" name="picture" accept="image/png,image/jpeg,image/webp" required; }
                    div.row { (shell::avatar(u.picture.as_deref(), &u.name)) button { "Upload" } }
                    p.faint { "Also shown on ranking pictures you export." }
                }
                @if u.picture.is_some() { (act(&u, "/account/picture/remove", &[], "small", "Remove picture")) }
            }
            section.panel.stack {
                h2 { "Signing in" }
                @if app.cfg.oidc.is_some() {
                    p { "You sign in through your sign-in provider, which also looks after your password and devices." }
                } @else {
                    ul.lines {
                        @for k in &passkeys {
                            li {
                                span.grow { b { (k.name) } br; span.faint { "Added " (when(&u, k.created)) ", last used " (when(&u, k.last_used)) } }
                                @if passkeys.len() > 1 { (act(&u, "/account/passkeys/remove", &[("id", &k.id)], "small risky", "Remove")) }
                            }
                        }
                    }
                    div.row { input.grow name="label" placeholder="What to call it, such as Phone" maxlength="60" aria-label="Name for the passkey"; button data-passkey="create" { "Add a passkey" } }
                }
                (act(&u, "/account/sessions/end", &[], "small", "Sign out everywhere else"))
            }
            section.panel.stack {
                h2 { "Your other accounts" }
                p.dim { "Trakt and Simkl, so that Distrakt knows what you've watched." }
                p { a.btn href="/account/links" { "Linked accounts" } }
                p.dim { "Your own Sonarr, Radarr and Seerr, for adding titles from here." }
                p { a.btn href="/account/servers" { "Your servers" } }
            }
            section.panel.stack {
                h2 { "API keys" }
                p.dim { "For programs of your own. A key can do what you can do here. " a href="/api/docs" { "What the API offers" } }
                ul.lines {
                    @for k in &keys {
                        li {
                            span.grow {
                                b { (k.name) } " " span.tag { @if k.writes { "can change things" } @else { "can only read" } }
                                br;
                                span.faint { "Last used " (when(&u, k.last_used)) @if k.expires > 0 { ", works until " (when(&u, k.expires)) } }
                            }
                            (act(&u, "/account/keys/remove", &[("id", &k.id.to_string())], "small risky", "Remove"))
                        }
                    }
                }
                form.stack method="post" action="/account/keys" {
                    (csrf(&u))
                    label { "Name" input name="name" maxlength="60" placeholder="What will use it" required; }
                    label { "Works for" select name="days" { option value="90" { "90 days" } option value="365" { "A year" } option value="0" { "Until you remove it" } } }
                    (shell::check("writes", "yes", false, shell::text("May change things, not only read them")))
                    p { button { "Make a key" } }
                }
            }
            section.panel.stack {
                h2 { "Leaving" }
                p.dim { "Deletes your account, watch history, tracker and rankings from here. Nothing at Trakt, Simkl or anywhere else is touched." }
                (ask(&u, "/account/delete", &[], "Delete my account", "This can't be undone.", "Delete everything"))
            }
        }
    };
    Ok(page(&app, &u, "Your account", At::Account, "", body))
}

async fn profile(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.save_profile(&p.user, p.form.get("name"), p.form.get("zone")).await?;
    Ok(p.done())
}

/// Pictures come in a kind of form the usual check can't read, so it's done here.
async fn picture(State(app): State<Arc<App>>, u: User, headers: HeaderMap, mut form: Multipart) -> Res<Response> {
    let bad = |e: axum::extract::multipart::MultipartError| Fail::bad("The picture didn't arrive whole. It can be up to 5 MB.").detail(e);
    let (mut sent, mut body) = (String::new(), vec![]);
    while let Some(f) = form.next_field().await.map_err(bad)? {
        match f.name() {
            Some("csrf") => sent = f.text().await.map_err(bad)?,
            Some("picture") => body = f.bytes().await.map_err(bad)?.to_vec(),
            _ => {}
        }
    }
    check_csrf(&app, &headers, &u, &sent)?;
    app.set_picture(&u, body).await?;
    Ok(Redirect::to("/account").into_response())
}

async fn remove_picture(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.remove_picture(&p.user).await?;
    Ok(p.done())
}

async fn make_key(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let key = app.make_key(&p.user, p.form.get("name"), p.form.has("writes"), p.form.number("days")?).await?;
    let body = html! { (once("Your new key", &key, "Send it as \"Authorization: Bearer …\".")) p { a.btn href="/account" { "Done" } } };
    Ok(page(&app, &p.user, "Your new key", At::Account, "narrow", body))
}

async fn remove_key(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.remove_key(&p.user, p.form.number("id")?).await?;
    Ok(p.done())
}

async fn remove_passkey(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.remove_passkey(&p.user, p.form.get("id")).await?;
    Ok(p.done())
}

async fn end_sessions(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.sign_out_elsewhere(&p.user).await?;
    Ok(p.done())
}

async fn delete(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.delete_person(&p.user, p.user.id).await?;
    Ok(Redirect::to("/login").into_response())
}

async fn serve_picture(State(app): State<Arc<App>>, Path(name): Path<String>) -> Res<Response> {
    let body = app.files.get(&name).await?.ok_or_else(|| Fail::missing("picture"))?;
    Ok(([(header::CONTENT_TYPE, "image/webp"), (header::CACHE_CONTROL, "private, max-age=31536000, immutable")], body).into_response())
}

// ---- Accounts at other services ----

fn service(name: &str) -> Res<Service> {
    Service::parse(name).ok_or_else(|| Fail::missing("service"))
}

async fn links(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    let all = app.links(u.id).await?;
    let busy = |s: Service| app.busy.lock().unwrap_or_else(|e| e.into_inner()).contains(&(u.id, s));
    let body = html! {
        h1 { "Linked accounts" }
        p { "What you've watched is read from here, at most once an hour while you're using Distrakkl. Nothing is changed there, unless you ask below for your watchlist to be kept up to date." }
        @if app.cfg.rehearsal { p.panel { "This is a rehearsal copy, so linked accounts aren't used here." } }
        @if all.is_empty() { div.panel { p { "An administrator hasn't set up Trakt or Simkl here yet." } } }
        @for l in &all {
            section.panel.stack {
                h2 { (l.service.label()) }
                @if l.linked {
                    p {
                        "Linked to " b { (l.name) } ". "
                        @if busy(l.service) { "Reading your history now: " (super::calendar::number(l.plays as usize)) " plays so far." }
                        @else if l.service == Service::Tmdb { "It is used for your watchlist only." }
                        @else if l.read > 0 { (super::calendar::number(l.plays as usize)) " plays, last read " (when(&u, l.read)) "." }
                        @else { "Your history is read when you open Distrakt." }
                    }
                    @if l.broken { p.bad { (l.service.label()) " no longer accepts this login. Link it again to carry on." } a.btn.main href={ "/account/links/start?service=" (l.service.name()) (if l.watchlist { "&lists=yes" } else { "" }) } { "Link again" } }
                    @if l.watchlist {
                        p {
                            "What you mark as watching is added to your " (l.service.label()) " watchlist, usually within five minutes."
                            @if l.service == Service::Simkl { " Only titles that aren't on any of your lists there yet, and nothing is ever removed." }
                            @else { " It comes off when it leaves Distrakt, unless you had put it there yourself." }
                            @if l.waiting > 0 { " " (super::calendar::number(l.waiting as usize)) " waiting." }
                        }
                    }
                    div.row {
                        @if l.watchlist { (act(&u, "/account/links/do", &[("do", "lists-off"), ("service", l.service.name())], "small", "Leave my watchlist alone")) }
                        // Simkl gives permission to change things apart from permission to read.
                        @else if l.service == Service::Simkl { a.btn.small href="/account/links/start?service=simkl&lists=yes" { "Add what I'm watching to my watchlist there" } }
                        @else { (act(&u, "/account/links/do", &[("do", "lists-on"), ("service", l.service.name())], "small", "Add what I'm watching to my watchlist there")) }
                        @if l.service != Service::Tmdb { (act(&u, "/account/links/do", &[("do", "read"), ("service", l.service.name())], "small", "Read everything again")) }
                        (ask(&u, "/account/links/do", &[("do", "unlink"), ("service", l.service.name())], "Unlink", "What was read stays here. You can delete it afterwards.", "Unlink"))
                    }
                } @else {
                    @if l.service == Service::Tmdb { p { "Distrakkl can add what you're watching to your TMDB watchlist." } }
                    @if l.offered { p { a.btn.main href={ "/account/links/start?service=" (l.service.name()) } { "Link " (l.service.label()) } } }
                    @if l.plays > 0 {
                        p { (super::calendar::number(l.plays as usize)) " plays read from there earlier are still here." }
                        (ask(&u, "/account/links/do", &[("do", "forget"), ("service", l.service.name())], "Delete them", "Distrakt will no longer know about these. Nothing changes there.", "Delete them"))
                    }
                }
            }
        }
    };
    Ok(page(&app, &u, "Linked accounts", At::Account, "narrow stack", body))
}

#[derive(Deserialize)]
struct Start {
    service: String,
    #[serde(default)]
    lists: String,
}

async fn start_link(State(app): State<Arc<App>>, u: User, Query(q): Query<Start>) -> Res<Response> {
    if app.cfg.rehearsal {
        return Err(Fail::bad("Accounts can't be linked on a rehearsal copy."));
    }
    let (to, sealed) = app.start_link(&u, service(&q.service)?, q.lists == "yes").await?;
    Ok(([app.set_cookie("linking", &sealed, 900)], Redirect::to(&to)).into_response())
}

#[derive(Deserialize)]
struct Back {
    #[serde(default)]
    code: String,
    #[serde(default)]
    state: String,
}

async fn finish_link(
    State(app): State<Arc<App>>,
    u: User,
    Path(name): Path<String>,
    Query(q): Query<Back>,
    headers: HeaderMap,
) -> Res<Response> {
    let s = service(&name)?;
    let clear = [app.set_cookie("linking", "", 0)];
    if q.code.is_empty() && s != Service::Tmdb {
        // They pressed "no" there, which is an answer and not a fault.
        return Ok((clear, Redirect::to("/account/links")).into_response());
    }
    app.finish_link(&u, s, &cookie(&headers, "linking").unwrap_or_default(), &q.state, &q.code).await?;
    app.read_history_soon(&u).await?;
    Ok((clear, Redirect::to("/account/links")).into_response())
}

async fn change_link(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let s = service(p.form.get("service"))?;
    match p.form.get("do") {
        "read" if !app.cfg.rehearsal => app.read_all_again(p.user.id, s),
        "lists-on" => app.set_watchlist(&p.user, s, true).await?,
        "lists-off" => app.set_watchlist(&p.user, s, false).await?,
        "unlink" => app.unlink(&p.user, s, false).await?,
        "forget" => app.unlink(&p.user, s, true).await?,
        _ => return Err(Fail::bad("That can't be done here.")),
    }
    Ok(p.done())
}

// ---- Their own servers ----

async fn servers(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    let own = app.own_servers(&u).await?;
    let body = html! {
        h1 { "Your servers" }
        p { "Connect a Sonarr, Radarr or Seerr of your own, and every title gets a button to add it there. The address has to be one that can be reached from the internet, unless an administrator has approved it." }
        @if u.admin { p.dim { "The ones shared by administrators are under " a href="/admin/settings/libraries" { "Administration" } ". One you connect here is used instead of it, for you alone." } }
        @for kind in Kind::ALL {
            @let now = own.iter().find(|o| o.kind == kind);
            section.panel.stack {
                h2 { (kind.label()) }
                form.stack method="post" action="/account/servers" {
                    (csrf(&u))
                    input type="hidden" name="kind" value=(kind.name());
                    label { "Address" input type="url" name="url" value=[now.map(|o| &o.url)] placeholder={ "https://" (kind.name()) ".example.com" } required; }
                    label { "Key" input type="password" name="key" autocomplete="off" required[now.is_none()] placeholder=(if now.is_some() { "Saved. Leave empty to keep it" } else { "Under Settings, General" }); }
                    @if kind != Kind::Seerr {
                        div.row {
                            label.grow { "Quality profile" input name="profile" value=[now.map(|o| &o.profile)] placeholder="The first one"; }
                            label.grow { "Folder" input name="folder" value=[now.map(|o| &o.folder)] placeholder="The first one"; }
                        }
                    }
                    p { button.main { @if now.is_some() { "Save" } @else { "Connect" } } }
                }
                @if now.is_some() { (act(&u, "/account/servers", &[("kind", kind.name()), ("do", "remove")], "small risky", "Disconnect")) }
            }
        }
    };
    Ok(page(&app, &u, "Your servers", At::Account, "narrow stack", body))
}

async fn change_server(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let f = &p.form;
    let kind = Kind::parse(f.get("kind"))?;
    if f.get("do") == "remove" {
        app.remove_server(&p.user, kind).await?;
    } else {
        let get = |n: &str| f.get(n).to_string();
        app.save_server(&p.user, kind, Server { url: get("url"), key: get("key"), profile: get("profile"), folder: get("folder") }).await?;
    }
    Ok(p.done())
}
