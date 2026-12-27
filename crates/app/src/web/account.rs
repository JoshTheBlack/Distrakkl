//! Your own account: name, picture, ways to sign in, and keys.

use super::{
    hooks,
    servers::own_pick,
    shell::{self, At, act, ask, csrf, page},
};
use crate::{
    App,
    auth::{Posted, User, cookie},
    error::{Fail, Res},
    letters::Letter,
    libraries::{AVAILABLE, Kind, Server},
    links::{Link, Service},
};
use axum::{
    Router,
    extract::{Multipart, Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use distrakkl_rules::{day, text::number};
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
        .route("/account/picture/from", post(picture_from))
        .route("/account/picture/at/{place}", get(preview))
        .route("/account/picture/discord", post(picture_from_discord))
        .route("/account/passkeys/rename", post(rename_passkey))
        .route("/account/passkeys/remove", post(remove_passkey))
        .route("/account/email", post(offer_email))
        .route("/account/email/{token}", get(confirm_email))
        .route("/account/letters", post(letters))
        .route("/mail/stop/{token}", get(ask_stop).post(stop))
        .route("/account/sessions/end", post(end_sessions))
        .route("/account/delete", post(delete))
        .route("/account/data", get(data))
        .route("/account/data/tracker.json", get(save_tracker))
        .route("/account/data/restore", post(restore_tracker))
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

#[derive(Default, Deserialize)]
#[serde(default)]
struct Tab {
    tab: String,
}

const TABS: [(&str, &str); 5] = [
    ("profile", "Profile"),
    ("sign-in", "Signing in"),
    ("preferences", "Preferences"),
    ("connections", "Connections"),
    ("data", "Your data"),
];

async fn show(State(app): State<Arc<App>>, u: User, Query(t): Query<Tab>) -> Res<Html> {
    let tab = TABS.iter().find(|x| x.0 == t.tab).map_or("profile", |x| x.0);
    let keys = app.keys(&u).await?;
    let passkeys = if app.oidc().is_none() { app.passkeys(&u).await? } else { vec![] };
    let linked: Vec<_> = app.links(u.id).await?.into_iter().filter(|l| l.linked && l.service != Service::Tmdb).collect();
    let at_discord = app.discord_picture_of(&u).await?.is_some();
    let email = app.own_email(&u).await?;
    let page_there = if tab == "sign-in" { app.account_page(&u).await? } else { None };
    let webhooks = if tab == "connections" { app.hooks(&u).await? } else { vec![] };
    let body = html! {
        nav.tabs aria-label="Your account" { @for (name, label) in TABS { a href={ "/account?tab=" (name) } aria-current=[(name == tab).then_some("page")] { (label) } } }
        @match tab {
            "sign-in" => {
            section.panel.stack {
                h2 { "Signing in" }
                @if app.oidc().is_some() {
                    p { "You sign in through your sign-in provider, which also looks after your password and devices." }
                } @else {
                    ul.lines {
                        @for k in &passkeys {
                            li {
                                span.grow { b { (k.name) } br; span.faint { "Added " (when(&u, k.created)) ", last used " (when(&u, k.last_used)) } }
                                details.menu {
                                    summary.btn.small { "Rename" }
                                    form.row method="post" action="/account/passkeys/rename" { (csrf(&u)) input type="hidden" name="id" value=(k.id); input.grow name="name" value=(k.name) maxlength="60" required aria-label="New name"; button { "Save" } }
                                }
                                @if passkeys.len() > 1 { (act(&u, "/account/passkeys/remove", &[("id", &k.id)], "small risky", "Remove")) }
                            }
                        }
                    }
                    div.row { input.grow name="label" placeholder="What to call it, such as Phone" maxlength="60" aria-label="Name for the passkey"; button data-passkey="create" { "Add a passkey" } }
                }
                (act(&u, "/account/sessions/end", &[], "small", "Sign out everywhere else"))
            }
            @if let Some(to) = &page_there {
                section.panel.stack {
                    h2 { "Your sign-in, passkeys and other apps" }
                    p.dim { "Add a passkey, change your name, or open another app you have there." }
                    p { a.btn href=(to) { "Open your guest page" } }
                }
            }
            }
            "preferences" => {
            section.panel.stack {
                h2 { "Time zone" }
                form.stack method="post" action="/account/profile" {
                    (csrf(&u))
                    input type="hidden" name="name" value=(u.name);
                    label { "Time zone" input name="zone" value=(u.zone_name) list="zones" required; }
                    p { button.small type="button" data-here="zone" { "Use this device's time zone" } }
                    (shell::zones())
                    p { button.main { "Save" } }
                }
            }
            section.panel.stack {
                h2 { "The calendar" }
                p.dim { "What it shows and how it looks is set where you see it: under Filters and View at the top of the calendar." }
                p { a.btn href="/calendar" { "To the calendar" } }
            }
            @if app.sends_mail() {
                section.panel.stack #email {
                    h2 { "Emails" }
                    form.stack method="post" action="/account/email" {
                        (csrf(&u))
                        label { "Your address" input type="email" name="email" value=[email.as_deref()] maxlength="190"; }
                        p.faint { "A new address gets an email with a link to confirm it." }
                        p { button { "Save" } }
                    }
                    @if email.is_some() {
                        form.stack method="post" action="/account/letters" {
                            (csrf(&u))
                            @for l in Letter::ALL { (shell::check("which", l.name(), u.prefs.mail.contains(l.name()), shell::text(l.label()))) }
                            div.row { button.main { "Save" } @for (l, label) in [(Letter::Week, "Send me the week now"), (Letter::Posts, "Send me my posts now")] { button.small name="now" value=(l.name()) { (label) } } }
                        }
                    }
                }
            }
            }
            "connections" => {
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
            (hooks::list(&u, &webhooks))
            }
            "data" => {
            section.panel.stack {
                h2 { "Your data" }
                p.dim { "Save your Distrakt and your rankings as files, and put them back." }
                p { a.btn href="/account/data" { "Back up or restore" } }
            }
            section.panel.stack {
                h2 { "Leaving" }
                p.dim { "Deletes your account, watch history, tracker and rankings from here. Nothing at Trakt, Simkl or anywhere else is touched." }
                (ask(&u, "/account/delete", &[], "Delete my account", "This can't be undone.", "Delete everything"))
            }
            }
            _ => {
            section.panel.stack {
                h2 { "You" }
                form.stack method="post" action="/account/profile" {
                    (csrf(&u))
                    label { "Name" input name="name" value=(u.name) maxlength="100" required; }
                    input type="hidden" name="zone" value=(u.zone_name);
                    p { button.main { "Save" } }
                }
                form.stack method="post" action="/account/picture" enctype="multipart/form-data" {
                    (csrf(&u))
                    label { "Picture" input type="file" name="picture" accept="image/png,image/jpeg,image/webp" required; }
                    div.row.faces { (shell::avatar(u.picture.as_deref(), &u.name)) button { "Upload" } }
                    p.faint { "Also shown on ranking pictures you export." }
                }
                @if u.picture.is_some() { (act(&u, "/account/picture/remove", &[], "small", "Remove picture")) }
                // Asking the services takes a moment, so each picture arrives after the page.
                @for l in &linked {
                    @if l.broken { (link_again(l)) }
                    @else { div hx-get={ "/account/picture/at/" (l.service.name()) } hx-trigger="load" hx-swap="outerHTML" { (use_picture(&u, Some(l.service), None)) } }
                }
                @if at_discord { div hx-get="/account/picture/at/discord" hx-trigger="load" hx-swap="outerHTML" { (use_picture(&u, None, None)) } }
            }
            }
        }
    };
    Ok(page(&app, &u, "Your account", At::Account, "narrow stack", body))
}

/// A picture somewhere else, once it is here, and the button that takes it over. No service means Discord.
fn use_picture(u: &User, from: Option<Service>, picture: Option<&[u8]>) -> Html {
    let label = from.map_or("Discord", Service::label);
    html! {
        div.row.faces {
            @match picture {
                Some(p) => img.avatar src={ "data:image/webp;base64," (STANDARD.encode(p)) } alt={ "Your picture at " (label) };,
                None => span.avatar aria-hidden="true" {},
            }
            @let text = format!("Use my {label} picture");
            @match from {
                Some(s) => (act(u, "/account/picture/from", &[("service", s.name())], "small", &text)),
                None => (act(u, "/account/picture/discord", &[], "small", &text)),
            }
        }
    }
}

/// Says that a link has no login that works, with the way to repair it.
fn link_again(l: &Link) -> Html {
    let lists = if l.watchlist { "&lists=yes" } else { "" };
    html! {
        p.bad { (l.service.label()) " no longer accepts this login. Link it again to carry on." }
        p { a.btn.main href={ "/account/links/start?service=" (l.service.name()) (lists) } { "Link " (l.service.label()) " again" } }
    }
}

/// Someone's picture at a service, or else why it isn't there to use.
async fn preview(State(app): State<Arc<App>>, u: User, Path(place): Path<String>) -> Res<Html> {
    let from = if place == "discord" { None } else { Some(service(&place)?) };
    let got = match from {
        Some(s) => app.preview_from(&u, s).await,
        None => app.preview_from_discord(&u).await,
    };
    let f = match got {
        Ok(p) => return Ok(use_picture(&u, from, Some(&p))),
        Err(f) => f,
    };
    f.log();
    // Asking may be what showed that the login has ended.
    let links = app.links(u.id).await?;
    let broken = links.iter().find(|l| Some(l.service) == from && l.linked && l.broken);
    Ok(broken.map_or_else(|| html! { p.faint { (f.message) } }, link_again))
}

/// Which page led to one that several do, so that it can lead back there.
#[derive(Default, Deserialize)]
#[serde(default)]
struct From {
    from: String,
}

impl From {
    fn back(&self) -> Html {
        let (to, label) = if self.from == "distrakt" {
            ("/distrakt/settings", "Distrakt settings")
        } else {
            ("/account?tab=connections", "Your account")
        };
        html! { p { a href=(to) { "‹ " (label) } } }
    }
}

/// Something as a file to keep.
pub fn save(name: &str, what: &impl serde::Serialize) -> Res<Response> {
    let body = serde_json::to_vec(what).map_err(|e| Fail::new(500, "The file couldn't be written.").detail(e))?;
    let about =
        [(header::CONTENT_TYPE, "application/json".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))];
    Ok((about, body).into_response())
}

async fn data(State(app): State<Arc<App>>, u: User, Query(f): Query<From>) -> Res<Html> {
    let body = html! {
        (f.back())
        h1 { "Your data" }
        section.panel.stack {
            h2 { "Distrakt" }
            p { "Your list, every month's record, what you've watched, what you've hidden, and how your posts look." }
            p { a.btn.main href="/account/data/tracker.json" { "Save it to a file" } }
            details {
                summary { "Put it back from a file" }
                form.stack method="post" action="/account/data/restore" enctype="multipart/form-data" {
                    (csrf(&u))
                    p { "This replaces everything Distrakt has for you now, except what is read from your linked accounts." }
                    label { "The file" input type="file" name="file" accept="application/json,.json" required; }
                    label { "Write REPLACE to go ahead" input.short name="sure" autocomplete="off" required; }
                    p { button.risky { "Replace my Distrakt" } }
                }
            }
        }
        section.panel.stack {
            h2 { "Rankings" }
            p { "All your boards in one file. Putting them back adds them beside the ones you have." }
            div.row { a.btn.main href="/ranker/backup.json" { "Save them to a file" } a.btn href="/ranker" { "Put them back" } }
        }
    };
    Ok(page(&app, &u, "Your data", At::Account, "mid stack", body))
}

async fn save_tracker(State(app): State<Arc<App>>, u: User) -> Res<Response> {
    save("distrakkl-distrakt.json", &app.back_up_tracker(&u).await?)
}

async fn restore_tracker(State(app): State<Arc<App>>, u: User, headers: HeaderMap, form: Multipart) -> Res<Response> {
    let (fields, body) = crate::auth::upload(&app, &headers, &u, form).await?;
    if fields.get("sure").trim() != "REPLACE" {
        return Err(Fail::bad("Write REPLACE to go ahead. Nothing was changed."));
    }
    let file = serde_json::from_slice(&body).map_err(|_| Fail::bad("That isn't a Distrakt backup."))?;
    let lost = app.restore_tracker(&u, &file).await?;
    if lost.is_empty() {
        return Ok(Redirect::to("/distrakt").into_response());
    }
    let body = html! {
        h1 { "Your Distrakt is back" }
        p { "These titles couldn't be found, so what the file says about them was left out:" }
        ul.lines.panel { @for l in &lost { li { (l) } } }
        p { a.btn.main href="/distrakt" { "Go to Distrakt" } }
    };
    Ok(page(&app, &u, "Restored", At::Account, "narrow stack", body).into_response())
}

async fn profile(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.save_profile(&p.user, p.form.get("name"), p.form.get("zone")).await?;
    Ok(p.done())
}

async fn picture(State(app): State<Arc<App>>, u: User, headers: HeaderMap, form: Multipart) -> Res<Response> {
    let (_, body) = crate::auth::upload(&app, &headers, &u, form).await?;
    app.set_picture(&u, body).await?;
    Ok(Redirect::to("/account").into_response())
}

async fn picture_from(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.picture_from(&p.user, service(p.form.get("service"))?).await?;
    Ok(p.done())
}

async fn picture_from_discord(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.picture_from_discord(&p.user).await?;
    Ok(p.done())
}

async fn offer_email(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let to = p.form.get("email").trim();
    app.offer_email(&p.user, to).await?;
    if to.is_empty() {
        return Ok(p.done());
    }
    let body = html! { h1 { "Check your email" } p { "A link is on its way to " (to) ". Open it in this browser to finish." } p { a.btn href="/account" { "Back to your account" } } };
    Ok(page(&app, &p.user, "Check your email", At::Account, "narrow stack", body).into_response())
}

async fn confirm_email(State(app): State<Arc<App>>, u: User, Path(token): Path<String>) -> Res<Response> {
    app.confirm_email(&u, &token).await?;
    Ok(Redirect::to("/account?tab=preferences").into_response())
}

async fn letters(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    if p.form.has("now") {
        let sent = app.send_letter_now(&p.user, Letter::parse(p.form.get("now"))?).await?;
        let body = html! { h1 { "Email" } p { @if sent { "It's on its way." } @else { "There's nothing to write about just now." } } p { a.btn href="/account" { "Back to your account" } } };
        return Ok(page(&app, &p.user, "Email", At::Account, "narrow stack", body).into_response());
    }
    let which = p.form.all("which").map(Letter::parse).collect::<Res<Vec<_>>>()?;
    app.choose_letters(&p.user, &which).await?;
    Ok(p.done())
}

/// Asks first, because some mail programs open every link in a message to look for harm.
async fn ask_stop(State(app): State<Arc<App>>, Path(token): Path<String>) -> Res<Html> {
    let (_, l) = app.letter_of(&token)?;
    let body = html! {
        h1 { "Stop this email?" }
        p { (l.label()) "." }
        form method="post" { button.main { "Stop it" } }
    };
    Ok(shell::outside("Emails", body))
}

/// The link itself is the permission: it was only ever sent to that person, and can do nothing else.
async fn stop(State(app): State<Arc<App>>, Path(token): Path<String>) -> Res<Html> {
    app.stop_letter(&token).await?;
    Ok(shell::message("Done", "You won't get this email any more. You can ask for it again on your account page."))
}

async fn rename_passkey(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.rename_passkey(&p.user, p.form.get("id"), p.form.get("name")).await?;
    Ok(p.done())
}

async fn remove_picture(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.remove_picture(&p.user).await?;
    Ok(p.done())
}

async fn make_key(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let key = app.make_key(&p.user, p.form.get("name"), p.form.has("writes"), p.form.number("days")?).await?;
    let body = html! { (once("Your new key", &key, "Send it as \"Authorization: Bearer …\".")) p { a.btn href="/account?tab=connections" { "Done" } } };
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

async fn links(State(app): State<Arc<App>>, u: User, Query(f): Query<From>) -> Res<Html> {
    let all = app.links(u.id).await?;
    let body = html! {
        (f.back())
        h1 { "Linked accounts" }
        p { "What you've watched is read from here, at most once an hour while you're using Distrakkl. Nothing is changed there, unless you ask below for your watchlist to be kept up to date." }
        @if app.cfg.rehearsal { p.panel { "This is a rehearsal copy, so linked accounts aren't used here." } }
        @if all.is_empty() { div.panel { p { "An administrator hasn't set up Trakt or Simkl here yet." } } }
        @for l in &all {
            // While something is being read this asks for itself again, until there is an outcome.
            @let me = format!("link-{}", l.service.name());
            section.panel.stack id=(me) hx-get=[l.busy.then_some("/account/links")] hx-trigger=[l.busy.then_some("every 2s")] hx-select=[l.busy.then(|| format!("#{me}"))] hx-swap=[l.busy.then_some("outerHTML")] {
                h2 { (l.service.label()) }
                @if l.linked {
                    p {
                        "Linked to " b { (l.name) } ". "
                        @if l.service == Service::Tmdb { "It is used for your watchlist only." }
                        @else if l.read > 0 { (number(l.plays as usize)) " plays, last read " (when(&u, l.read)) "." }
                        @else { "Your history is read when you open Distrakt." }
                    }
                    @if let Some(says) = &l.reading { p role="status" { @if l.busy { span.spin aria-hidden="true" {} " " (says) "…" } @else { (says) } } }
                    @if l.broken { (link_again(l)) }
                    @if l.watchlist {
                        p {
                            "What you mark as watching is added to your " (l.service.label()) " watchlist, usually within five minutes."
                            @if l.service == Service::Simkl { " Only titles that aren't on any of your lists there yet, and nothing is ever removed." }
                            @else { " It comes off when it leaves Distrakt, unless you had put it there yourself." }
                            @if l.waiting > 0 { " " (number(l.waiting as usize)) " waiting." }
                        }
                    }
                    div.row {
                        @if l.watchlist { (act(&u, "/account/links/do", &[("do", "lists-off"), ("service", l.service.name())], "small", "Leave my watchlist alone")) }
                        // Simkl gives permission to change things apart from permission to read.
                        @else if l.service == Service::Simkl { a.btn.small href="/account/links/start?service=simkl&lists=yes" { "Add what I'm watching to my watchlist there" } }
                        @else { (act(&u, "/account/links/do", &[("do", "lists-on"), ("service", l.service.name())], "small", "Add what I'm watching to my watchlist there")) }
                        @if l.service != Service::Tmdb && !l.busy { (act(&u, "/account/links/do", &[("do", "read"), ("service", l.service.name())], "small", "Read everything again")) }
                        (ask(&u, "/account/links/do", &[("do", "unlink"), ("service", l.service.name())], "Unlink", "What was read stays here. You can delete it afterwards.", "Unlink"))
                    }
                } @else {
                    @if l.service == Service::Tmdb { p { "Distrakkl can add what you're watching to your TMDB watchlist." } }
                    @if l.offered { p { a.btn.main href={ "/account/links/start?service=" (l.service.name()) } { "Link " (l.service.label()) } } }
                    @if l.plays > 0 {
                        p { (number(l.plays as usize)) " plays read from there earlier are still here." }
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
        "read" if !app.cfg.rehearsal => app.read_all_again(p.user.id, s).await?,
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
        (From::default().back())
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
                        (own_pick(kind, now.map_or(("", ""), |o| (&o.profile, &o.folder)), now.is_some()).draw(None))
                        @if kind == Kind::Radarr {
                            label { "When it may look for a film" select name="available" {
                                @for (v, label) in AVAILABLE { option value=(v) selected[now.is_some_and(|o| o.available == *v)] { (label) } }
                            } }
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
        app.save_server(
            &p.user,
            kind,
            Server { url: get("url"), key: get("key"), profile: get("profile"), folder: get("folder"), available: get("available") },
        )
        .await?;
    }
    Ok(p.done())
}
