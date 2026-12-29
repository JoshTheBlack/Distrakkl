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
    hooks::{Event, GRACE, Hook, LONGEST, Listener, USUAL, WORDS, Wish},
};
use axum::{
    Router,
    extract::{Path, Query, State},
    response::{IntoResponse, Redirect, Response},
    routing::get,
};
use maud::{Html, html};
use serde::Deserialize;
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
            p.dim { "Tell another app when something happens here, such as when you mark a show as watching. Discord and Slack get a message with the poster and everything on the card." }
            @if !hooks.is_empty() {
                ul.lines {
                    @for h in hooks {
                        li {
                            span.grow {
                                b { (h.name) } " " span.tag { @if h.app == Listener::Other { (h.site) } @else { (h.app.label()) } } @if h.paused { " " span.tag { "Off" } }
                                br;
                                span.faint { (h.events.iter().map(|e| e.label()).collect::<Vec<_>>().join(" · ")) }
                                br;
                                (state(u, h))
                            }
                            (switch(u, h, true))
                            a.btn.small href={ "/account/webhooks/" (h.id) } { "Change" }
                        }
                    }
                }
            }
            div.row { @for (_, name, label) in Listener::EVERY { a.btn href={ "/account/webhooks/new?for=" (name) } { "+ " (label) } } }
        }
    }
}

/// Turns a webhook on and off, on the list or on its own page.
fn switch(u: &User, h: &Hook, listed: bool) -> Html {
    let to = format!("/account/webhooks/{}", h.id);
    let part = if listed { "#webhooks" } else { "#hook" };
    html! {
        form method="post" action=(to) hx-post=(to) hx-target=(part) hx-select=(part) hx-swap="outerHTML show:none" {
            (csrf(u))
            input type="hidden" name="do" value=(if h.paused { "resume" } else { "pause" });
            @if listed { input type="hidden" name="listed" value="yes"; }
            button.toggle id={ "on-" (h.id) } role="switch" aria-checked=(if h.paused { "false" } else { "true" }) title=(if h.paused { "Turn it on" } else { "Turn it off for now" }) {
                span.grow.sr[listed] { @if listed { (h.name) } @else { "Send to " b { (h.site) } } }
                i {}
            }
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

/// Which app a new webhook is for.
#[derive(Deserialize)]
struct New {
    #[serde(default, rename = "for")]
    app: String,
}

/// Where the other app hands out its address.
fn steps(l: Listener) -> Html {
    match l {
        Listener::Discord => {
            html! { "In Discord, open the channel's settings, then " b { "Integrations" } ", " b { "Webhooks" } ", " b { "New Webhook" } ". Press " b { "Copy Webhook URL" } " and paste it here." }
        }
        Listener::Slack => {
            html! { "At " a href="https://api.slack.com/apps" target="_blank" rel="noreferrer" { "api.slack.com/apps" } ", make an app for your workspace and switch on " b { "Incoming Webhooks" } ". Press " b { "Add New Webhook" } ", choose the channel, and paste the address here." }
        }
        Listener::Other => html! { "Make the webhook in the other app and paste its address here." },
    }
}

async fn show(State(app): State<Arc<App>>, u: User, Path(id): Path<String>, Query(new): Query<New>) -> Res<Html> {
    let h = match id.as_str() {
        "new" => None,
        id => Some(app.hook(&u, number(id)?).await?),
    };
    let views = app.views(&u).await?;
    let on = |e: Event| h.as_ref().map_or(e == Event::Watching, |h| h.events.contains(&e));
    let body = h.as_ref().map_or("", |h| h.body.as_str());
    let to = format!("/account/webhooks/{id}");
    let whose = h.as_ref().map(|h| h.app).or(Listener::parse(&new.app)).unwrap_or(Listener::Other);
    let title = match (&h, whose) {
        (Some(_), Listener::Other) => "Webhook".to_string(),
        (Some(_), l) => format!("{} webhook", l.label()),
        (None, Listener::Other) => "New webhook".into(),
        (None, l) => format!("New {} webhook", l.label()),
    };
    let page_body = html! {
        p { a href=(LIST) { "← Your account" } }
        h1 { (title) }
        @if let Some(h) = &h {
            section.panel.stack id="hook" {
                (switch(&u, h, false))
                @if h.paused { p.dim { "It is off. What happens in the meantime isn't sent later." } }
                p { (state(&u, h)) }
                div.row {
                    (act(&u, &to, &[("do", "test")], "small", "Send a test"))
                    (ask(&u, &to, &[("do", "remove")], "Remove", "Nothing is sent there any more.", "Remove it"))
                }
            }
        }
        form.panel.stack method="post" action=(to) {
            (csrf(&u))
            input type="hidden" name="app" value=(whose.name());
            label { "Name" input name="name" value=(h.as_ref().map_or("", |h| &h.name)) maxlength="60" placeholder="Where it goes, such as the TV channel" required; }
            label { "Address"
                input name="url" type="url" maxlength="2000" autocomplete="off" required[h.is_none()] placeholder=(if h.is_some() { "Leave empty to keep the one it has" } else { "https://" });
            }
            p.faint { (steps(whose)) " It is kept encrypted and not shown again, because whoever has it can use it." }
            fieldset.stack.tight { legend { "Send something when" } @for (e, name, label) in Event::EVERY { (shell::check("events", name, on(e), shell::text(label))) } }
            (calendars(h.as_ref().map_or("", |h| &h.query), &views))
            label { "Seconds to wait before sending"
                input name="delay" type="number" min="0" max=(LONGEST) step="1" required value=(h.as_ref().map_or(GRACE, |h| h.delay));
            }
            p.faint { "So that you can take back what you pressed by mistake. What you finish and what is new is sent at once." }
            @if whose == Listener::Other { details open[!body.is_empty()] {
                summary { "Write what it sends yourself" }
                div.stack {
                    p.dim { "Leave this empty unless the other app asks for something in particular. The usual message has everything below." }
                    label { "JSON to send" textarea name="body" rows="8" maxlength="8000" spellcheck="false" placeholder="{\n  \"message\": \"{text}\",\n  \"id\": \"{tmdb_id}\"\n}" { "\n" (body) } }
                    p.dim { "These are filled in, wherever they are in a text:" }
                    dl.facts-list { @for (word, example) in WORDS { dt { code { "{" (word) "}" } } dd { (example) } } }
                }
            } }
            p { button.main { "Save" } }
        }
        p.faint { "When the other app doesn't answer, it is tried again for about a day." }
    };
    Ok(page(&app, &u, &title, At::Account, "narrow stack", page_body))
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
            let w = Wish {
                name: h.name,
                url: String::new(),
                events: h.events,
                query: h.query,
                body: h.body,
                paused: d == "pause",
                app: None,
                delay: None,
            };
            app.save_hook(u, Some(id), &w).await?;
            f.get("listed").is_empty().then_some(id)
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
                app: Listener::parse(f.get("app")),
                delay: Some(f.number("delay")?),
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
