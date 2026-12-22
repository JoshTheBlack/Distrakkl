//! Your own account: name, picture, ways to sign in, and keys.

use super::shell::{self, At, act, ask, csrf, page};
use crate::{
    App,
    auth::{Posted, User, check_csrf},
    error::{Fail, Res},
};
use axum::{
    Router,
    extract::{Multipart, Path, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::day;
use maud::{Html, html};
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
