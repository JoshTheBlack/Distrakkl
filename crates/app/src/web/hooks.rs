//! Someone's webhooks: the list on their account page, and the page to set one up.

use super::{
    account::when,
    shell::{self, At, act, ask, csrf, page},
};
use crate::{
    App,
    auth::{Posted, User},
    calendar::View,
    error::{Fail, Res},
    hooks::{Event, Hook, USUAL, WORDS, Wish},
};
use axum::{
    Router,
    extract::{Path, State},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use maud::{Html, html};
use std::sync::Arc;

const LIST: &str = "/account?tab=connections";

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/account/webhooks/{id}", get(show).post(change))
}

/// The part of the account page with all of them.
pub fn list(u: &User, hooks: &[Hook]) -> Html {
    html! {
        section.panel.stack id="webhooks" {
            h2 { "Webhooks" }
            p.dim { "Tell another app when something happens here, such as when you mark a show as watching. The other app gives you an address to paste in." }
            @if !hooks.is_empty() {
                ul.lines {
                    @for h in hooks {
                        li {
                            span.grow {
                                b { (h.name) } " " span.tag { (h.site) } @if h.paused { " " span.tag { "Paused" } }
                                br;
                                span.faint { (h.events.iter().map(|e| e.label()).collect::<Vec<_>>().join(" · ")) }
                                br;
                                (state(u, h))
                            }
                            a.btn.small href={ "/account/webhooks/" (h.id) } { "Change" }
                        }
                    }
                }
            }
            p { a.btn href="/account/webhooks/new" { "+ New webhook" } }
        }
    }
}

fn state(u: &User, h: &Hook) -> Html {
    html! {
        span.faint { "Last sent " (when(u, h.sent)) @if h.waiting > 0 { ", " (h.waiting) " waiting" } }
        @if !h.note.is_empty() { br; span.bad { (h.note) } }
    }
}

/// The calendars something can be new on. One that was set some other way stays a choice.
fn calendars(chosen: &str, views: &[View]) -> Html {
    let chosen = if chosen.is_empty() { USUAL[1].0 } else { chosen };
    let ours = USUAL.iter().any(|c| c.0 == chosen) || views.iter().any(|v| v.query == chosen);
    html! {
        label { "Which calendar, for new titles"
            select name="query" {
                optgroup label="With your usual filter" { @for (query, label) in USUAL { option value=(query) selected[query == chosen] { (label) } } }
                @if !views.is_empty() { optgroup label="Your saved views" { @for v in views { option value=(v.query) selected[v.query == chosen] { (v.name) } } } }
                @if !ours { option value=(chosen) selected { "As it is set now" } }
            }
        }
    }
}

async fn show(State(app): State<Arc<App>>, u: User, Path(id): Path<String>) -> Res<Html> {
    let h = match id.as_str() {
        "new" => None,
        id => Some(app.hook(&u, number(id)?).await?),
    };
    let views = app.views(&u).await?;
    let on = |e: Event| h.as_ref().map_or(e == Event::Watching, |h| h.events.contains(&e));
    let body = h.as_ref().map_or("", |h| h.body.as_str());
    let to = format!("/account/webhooks/{id}");
    let title = if h.is_some() { "Webhook" } else { "New webhook" };
    let page_body = html! {
        p { a href=(LIST) { "← Your account" } }
        h1 { (title) }
        @if let Some(h) = &h {
            section.panel.stack {
                p { "Sends to " b { (h.site) } @if h.paused { ". It is paused, so nothing is sent." } @else { "." } }
                p { (state(&u, h)) }
                div.row {
                    (act(&u, &to, &[("do", "test")], "small", "Send a test"))
                    (act(&u, &to, &[("do", if h.paused { "resume" } else { "pause" })], "small", if h.paused { "Resume" } else { "Pause" }))
                    (ask(&u, &to, &[("do", "remove")], "Remove", "Nothing is sent there any more.", "Remove it"))
                }
            }
        }
        form.panel.stack method="post" action=(to) {
            (csrf(&u))
            label { "Name" input name="name" value=(h.as_ref().map_or("", |h| &h.name)) maxlength="60" placeholder="Where it goes, such as Discord" required; }
            label { "Address"
                input name="url" type="url" maxlength="2000" autocomplete="off" required[h.is_none()] placeholder=(if h.is_some() { "Leave empty to keep the one it has" } else { "https://" });
            }
            p.faint { "Make the webhook in the other app and paste its address here. It is kept encrypted and not shown again, because whoever has it can use it." }
            fieldset.stack.tight { legend { "Send something when" } @for (e, name, label) in Event::EVERY { (shell::check("events", name, on(e), shell::text(label))) } }
            (calendars(h.as_ref().map_or("", |h| &h.query), &views))
            details open[!body.is_empty()] {
                summary { "Write what it sends yourself" }
                div.stack {
                    p.dim { "Leave this empty unless the other app asks for something in particular. The usual message works for Discord and Slack as it is, and has everything below for apps that read it." }
                    label { "JSON to send" textarea name="body" rows="8" maxlength="8000" spellcheck="false" placeholder="{\n  \"message\": \"{text}\",\n  \"id\": \"{tmdb_id}\"\n}" { "\n" (body) } }
                    p.dim { "These are filled in, wherever they are in a text:" }
                    dl.facts-list { @for (word, example) in WORDS { dt { code { "{" (word) "}" } } dd { (example) } } }
                }
            }
            p { button.main { "Save" } }
        }
        p.faint { "What you press can be taken back for a minute before it is sent. When the other app doesn't answer, it is tried again for about a day." }
    };
    Ok(page(&app, &u, title, At::Account, "narrow stack", page_body))
}

async fn change(State(app): State<Arc<App>>, Path(id): Path<String>, p: Posted) -> Res<Response> {
    let id = if id == "new" { None } else { Some(number(&id)?) };
    let (f, u) = (&p.form, &p.user);
    let rest = match (f.get("do"), id) {
        ("test", Some(id)) => {
            let (title, text) = match app.test_hook(u, id).await {
                Ok(said) => ("It works", said),
                Err(f) if f.status.is_client_error() => ("It didn't arrive", f.message.clone()),
                Err(f) => return Err(f),
            };
            let body = html! { h1 { (title) } p role="status" { (text) } p { a.btn.main href={ "/account/webhooks/" (id) } { "Back to the webhook" } } };
            return Ok(page(&app, u, title, At::Account, "narrow stack", body).into_response());
        }
        ("remove", Some(id)) => {
            app.remove_hook(u, id).await?;
            None
        }
        (d @ ("pause" | "resume"), Some(id)) => {
            let h = app.hook(u, id).await?;
            let w = Wish { name: h.name, url: String::new(), events: h.events, query: h.query, body: h.body, paused: d == "pause" };
            Some(app.save_hook(u, Some(id), &w).await?)
        }
        _ => {
            let paused = match id {
                Some(id) => app.hook(u, id).await?.paused,
                None => false,
            };
            let text = |name: &str| f.get(name).to_string();
            let w = Wish {
                name: text("name"),
                url: text("url"),
                events: f.all("events").filter_map(Event::parse).collect(),
                query: text("query"),
                body: text("body"),
                paused,
            };
            Some(app.save_hook(u, id, &w).await?)
        }
    };
    let to = rest.map_or(LIST.to_string(), |id| format!("/account/webhooks/{id}"));
    Ok(Redirect::to(&to).into_response())
}

fn number(id: &str) -> Res<i64> {
    id.parse().map_err(|_| Fail::missing("webhook"))
}
