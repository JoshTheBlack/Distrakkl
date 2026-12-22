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
    drawing::Preview,
    error::{Fail, Res},
    shares::MOST,
};
use axum::{
    Router,
    extract::{Path, Query, RawQuery, State},
    http::{HeaderMap, header},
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
        .route("/shares/{id}/picture", get(choose).post(chosen))
        .route("/{form}/{name}", get(visit))
        .route("/{form}/{name}/card.jpg", get(visit_card))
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
                label { "Ending of the address, if you want one that's easy to remember" input name="ending" maxlength="40" pattern=r"[A-Za-z0-9\-]{3,40}" placeholder="my-calendar"; }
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
                            a.btn.small href={ "/shares/" (s.id) "/picture" } { "Preview picture" }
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

/// Where the picture of one month of a shared page is. The address differs whenever the picture does.
fn card_address(path: &str, month: i64, p: &Preview) -> String {
    format!("{path}/card.jpg?month={}&v={}", day::month_name(month), p.version())
}

async fn choose(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, Query(q): Query<Of>) -> Res<Html> {
    let c = app.could_feature(&u, id, day::parse_month(&q.month)).await?;
    let at = |m: i64| format!("/shares/{id}/picture?month={}", day::month_name(m));
    // Drawn from what is stored, exactly as a visitor's would be.
    let path = c.share.address.strip_prefix(&app.cfg.link("/")).unwrap_or_default();
    let p = app.preview(&app.shared(path, Some(c.month)).await?).await?;
    let body = html! {
        p { a href="/shares" { "‹ Shared calendars" } }
        div.row.moves {
            a.btn href=(at(c.month - 1)) rel="prev" aria-label="Previous month" { "‹" }
            h1 { "Preview picture, " (day::month_label(c.month)) }
            a.btn href=(at(c.month + 1)) rel="next" aria-label="Next month" { "›" }
        }
        p { "Discord and other sites show this picture when you post " a href=(c.share.address) { (c.share.address) } "." }
        img.preview-card src={ "/" (card_address(path, c.month, &p)) } width="1200" height="630" alt=(format!("{}, {}", day::month_label(c.month), p.count()));
        @if !c.titles.is_empty() {
            form.panel.stack method="post" action={ "/shares/" (id) "/picture" } {
                (csrf(&u))
                input type="hidden" name="month" value=(day::month_name(c.month));
                p { "Choose up to " (MOST) " titles that must be in it. The best known fill the places that are left." @if c.titles.iter().any(|t| t.occasion != Some("New series")) { " A gold edge marks a new series." } }
                div.pick {
                    @for t in &c.titles { (shell::check("title", &t.title.to_string(), t.chosen, html! { (t.name) " " span.faint { (brief(t.day)) @if let Some(o) = t.occasion { ", " (o.to_lowercase()) } } })) }
                }
                p { button.main { "Save" } }
            }
        } @else { div.panel.empty { p { "Nothing this month." } } }
    };
    Ok(page(&app, &u, "Preview picture", At::Calendar, "mid stack", body))
}

async fn chosen(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let month = day::parse_month(p.form.get("month")).ok_or_else(|| Fail::bad("That isn't a month."))?;
    let titles: Vec<i64> = p.form.all("title").filter_map(|t| t.parse().ok()).collect();
    app.feature(&p.user, id, month, &titles).await?;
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
    let preview = app.preview(&s).await?;
    let about = format!("{} on {}'s calendar", preview.count(), u.name);
    let picture = app.cfg.link(&format!("/{}", card_address(&path, s.month, &preview)));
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
    let address = app.cfg.link(&if q.month.is_empty() { format!("/{path}") } else { at(s.month) });
    Ok(shell::public(&what, &about, Some(&picture), &address, body))
}

/// The picture other sites show of a shared page.
async fn visit_card(State(app): State<Arc<App>>, Path((form, name)): Path<(String, String)>, Query(q): Query<Of>) -> Res<Response> {
    let path = path(&form, &name)?;
    app.watch_proxy();
    let p = app.preview(&app.shared(&path, day::parse_month(&q.month)).await?).await?;
    let body = app.draw_card(&p).await?;
    // The address changes with the picture, so whoever has it needn't ask again soon.
    let keep = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=3600")];
    Ok((keep, body.as_ref().clone()).into_response())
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
