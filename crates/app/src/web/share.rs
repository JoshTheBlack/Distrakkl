//! Shared pages: making them, and what visitors see.

use super::{
    calendar::{brief, card},
    shell::{self, At, act, csrf, page},
    title,
};
use crate::{
    App,
    auth::{Posted, User},
    calendar::{Kind, Mark, parse_query, write_query},
    error::{Fail, Res},
};
use axum::{
    Router,
    extract::{Path, Query, RawQuery, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use distrakkl_rules::day;
use maud::{Html, html};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/shares", get(list).post(make))
        .route("/shares/do", post(change))
        .route("/{form}/{name}", get(visit))
        .route("/{form}/{name}/title/{id}", get(visit_title))
}

async fn list(State(app): State<Arc<App>>, u: User, RawQuery(raw): RawQuery) -> Res<Html> {
    let chosen = parse_query(&raw.unwrap_or_default()).ok();
    let all = app.shares(&u).await?;
    let body = html! {
        h1 { "Shared calendars" }
        p { "A shared page shows one of your calendars to anyone who has its address. They don't need an account, and can't change anything." }
        section.panel.stack {
            h2 { "Share a calendar" }
            form.stack method="post" action="/shares" {
                (csrf(&u))
                label { "What it shows" select name="query" {
                    @if let Some((k, f)) = &chosen { option value=(write_query(*k, f)) { "What you were just looking at: " (k.label()) } }
                    @for (k, _, label) in Kind::EVERY.iter().filter(|k| k.0 != Kind::Watching && k.0 != Kind::All) { option value=(write_query(*k, &u.prefs.filter())) { (label) ", with your usual filter" } }
                } }
                (shell::check("mine", "yes", false, shell::text("Only what I'm watching")))
                label { "Ending of the address, if you want one that's easy to remember" input name="ending" maxlength="40" pattern="[A-Za-z0-9-]{3,40}" placeholder="my-calendar"; }
                p { button.main { "Share it" } }
            }
        }
        @if !all.is_empty() {
            section.panel.stack {
                h2 { "Yours" }
                ul.lines {
                    @for s in &all {
                        li {
                            span.grow { a href=(s.address) { (s.address) } br; span.faint { (s.shows) @if s.only_mine { ", only what you're watching" } @if s.in_posts { ", written under your posts" } } }
                            input.sr id={ "s" (s.id) } value=(s.address) readonly tabindex="-1" aria-hidden="true";
                            button.small data-copy={ "#s" (s.id) } { "Copy" }
                            (act(&u, "/shares/do", &[("do", "post"), ("id", &if s.in_posts { 0 } else { s.id }.to_string())], "small", if s.in_posts { "Take off my posts" } else { "Put under my posts" }))
                            (shell::ask(&u, "/shares/do", &[("do", "remove"), ("id", &s.id.to_string())], "Remove", "The address will stop working.", "Remove it"))
                        }
                    }
                }
            }
        }
    };
    Ok(page(&app, &u, "Shared calendars", At::Calendar, "mid stack", body))
}

async fn make(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.make_share(&p.user, p.form.get("query"), p.form.get("ending"), p.form.has("mine")).await?;
    Ok(axum::response::Redirect::to("/shares").into_response())
}

async fn change(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let id = p.form.number("id")?;
    match p.form.get("do") {
        "post" => app.share_in_posts(&p.user, id).await?,
        "remove" => app.remove_share(&p.user, id).await?,
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    Ok(p.done())
}

#[derive(Deserialize)]
struct Of {
    #[serde(default)]
    month: String,
}

/// The three forms an address can have: random, a user name from the previous version, and chosen.
fn path(form: &str, name: &str) -> Res<String> {
    if !["s", "u", "c"].contains(&form) {
        return Err(Fail::new(404, "There's nothing at this address."));
    }
    Ok(format!("{form}/{}", if form == "s" { name.to_string() } else { name.to_lowercase() }))
}

async fn visit(State(app): State<Arc<App>>, Path((form, name)): Path<(String, String)>, Query(q): Query<Of>) -> Res<Html> {
    let path = path(&form, &name)?;
    app.watch_proxy();
    let s = app.shared(&path, day::parse_month(&q.month)).await?;
    let (u, today) = (&s.owner, s.owner.today());
    let at = |m: i64| format!("/{path}?month={}", day::month_name(m));
    let what = format!("{}, {}", s.kind.label(), day::month_label(s.month));
    let about = format!("{} titles on {}'s calendar", s.cards.len(), u.name);
    let picture = s.cards.iter().find(|c| c.day >= today).or(s.cards.first()).and_then(|c| app.poster(&c.poster, 300));
    let body = html! {
        div.row.moves {
            a.btn href=(at(s.month - 1)) rel="prev" aria-label="Previous month" { "‹" }
            h1 { (what) }
            a.btn href=(at(s.month + 1)) rel="next" aria-label="Next month" { "›" }
        }
        p.dim { (u.name) "'s calendar. Times are for " (u.zone_name.replace('_', " ")) "." }
        div hx-target="#panel" hx-swap="innerHTML" {
            @for group in s.cards.chunk_by(|a, b| a.day == b.day) {
                section.day.today[group[0].day == today] { h2 { (brief(group[0].day)) } div.cards { @for c in group { (card(u, c, false, &format!("/{path}/title/{}", c.title))) } } }
            }
        }
        @if s.cards.is_empty() { div.panel.empty { p { "Nothing this month." } } }
    };
    Ok(shell::public(&what, &about, picture.as_deref(), &app.cfg.link(&format!("/{path}")), body))
}

/// Details for a visitor, and only of titles the shared page itself lists.
async fn visit_title(State(app): State<Arc<App>>, Path((form, name, id)): Path<(String, String, i64)>, headers: HeaderMap) -> Res<Html> {
    let path = path(&form, &name)?;
    let mut s = app.shared(&path, None).await?;
    if !s.cards.iter().any(|c| c.title == id) {
        let this = s.month;
        // Another month of the same page, when the visitor had moved on.
        let from = headers.get("referer").and_then(|v| v.to_str().ok()).and_then(|r| r.split("month=").nth(1)).and_then(day::parse_month);
        s = app.shared(&path, from.or(Some(this))).await?;
        if !s.cards.iter().any(|c| c.title == id) {
            return Err(Fail::missing("title on this page"));
        }
    }
    let mut d = app.details(&s.owner, id).await?;
    // What the owner has seen and marked is theirs to tell.
    (d.mark, d.watching, d.own_history, d.last_seen) = (Mark::None, false, false, None);
    d.seasons.iter_mut().for_each(|x| {
        (x.watched, x.tracked) = (0, false);
        x.episodes.iter_mut().for_each(|e| e.seen = None);
    });
    let over = headers.contains_key("hx-request");
    let panel = title::panel(&s.owner, &d, over, false);
    if over {
        return Ok(panel);
    }
    Ok(shell::public(
        &d.title.name,
        "",
        None,
        &app.cfg.link(&format!("/{path}/title/{id}")),
        html! { p { a href={ "/" (path) } { "‹ Back" } } div.panel { (panel) } },
    ))
}
