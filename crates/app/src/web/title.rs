//! One title's details, in a panel over any page or on a page of its own, and searching.

use super::{
    calendar::{back_link, buttons, number, poster},
    names,
    shell::{At, csrf, page},
};
use crate::{
    App,
    auth::{Posted, User, encode},
    distrakt::{Details, SeasonDetails},
    error::{Fail, Res},
    libraries::Kind,
};
use axum::{
    Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::day;
use maud::{Html, html};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/title/{id}", get(show))
        .route("/title/{id}/more", get(more))
        .route("/title/{id}/servers", get(servers).post(send_to))
        .route("/title/{id}/season/{number}", get(one_season))
        .route("/search", get(search))
        .route("/seen", post(seen))
}

async fn show(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, headers: HeaderMap) -> Res<Html> {
    app.watch_proxy();
    app.freshen(id).await;
    let d = app.details(&u, id).await?;
    if headers.contains_key("hx-request") {
        return Ok(panel(&u, &d, true, true));
    }
    let body = html! { p { a href=(back_link(&headers, &app)) { "‹ Back" } } div.panel { (panel(&u, &d, false, true)) } };
    Ok(page(&app, &u, &d.title.name, At::Elsewhere, "mid stack", body))
}

fn date(d: i64) -> String {
    day::date(d).strftime("%-d %b %Y").to_string()
}

/// The page about a title at a service we have its number for.
pub fn elsewhere(service: &str, movie: bool, id: &str) -> Option<(&'static str, String)> {
    let id = encode(id);
    Some(match (service, movie) {
        ("tmdb", false) => ("TMDB", format!("https://www.themoviedb.org/tv/{id}")),
        ("tmdb", true) => ("TMDB", format!("https://www.themoviedb.org/movie/{id}")),
        ("imdb", _) => ("IMDb", format!("https://www.imdb.com/title/{id}/")),
        ("tvdb", false) => ("TheTVDB", format!("https://www.thetvdb.com/dereferrer/series/{id}")),
        ("trakt", false) => ("Trakt", format!("https://trakt.tv/shows/{id}")),
        ("trakt", true) => ("Trakt", format!("https://trakt.tv/movies/{id}")),
        ("simkl", false) => ("Simkl", format!("https://simkl.com/tv/{id}")),
        ("simkl", true) => ("Simkl", format!("https://simkl.com/movies/{id}")),
        _ => return None,
    })
}

const KINDS: [&str; 7] = ["Release", "Premiere", "Limited release", "In cinemas", "Digital", "On disc", "On TV"];

/// Everything about a title. `over` is set when it opens over another page. A visitor to a shared
/// page isn't a `member`, and gets no buttons and nothing that asks a service.
pub fn panel(u: &User, d: &Details, over: bool, member: bool) -> Html {
    let t = &d.title;
    let today = u.today();
    let next = d
        .seasons
        .iter()
        .flat_map(|s| s.episodes.iter().map(move |e| (s.number, e)))
        .filter(|(n, e)| *n > 0 && e.day.is_some_and(|x| x >= today))
        .min_by_key(|(_, e)| e.day);
    let home: Vec<_> = d.releases.iter().filter(|r| r.region.is_empty() || r.region == "us" || r.region == t.country).collect();
    // The season people most likely came for: one on their list, else the latest that started.
    let open = d
        .seasons
        .iter()
        .rev()
        .find(|s| s.tracked)
        .or_else(|| d.seasons.iter().rev().find(|s| s.number > 0 && s.episodes.first().is_some_and(|e| e.day.is_some_and(|x| x <= today))))
        .or(d.seasons.last())
        .map(|s| s.number);
    let on = if d.mark == crate::calendar::Mark::Hidden || !d.watching { d.mark } else { crate::calendar::Mark::Watching };
    html! {
        div.stack {
            div.row.between.start {
                h2.grow { (t.name) @if let Some(y) = t.year { " " span.dim { "(" (y) ")" } } }
                @if over && member { a.btn.small href={ "/title/" (t.id) } { "Open as a page" } }
                @if over { button.small data-close aria-label="Close" { "✕" } }
            }
            div.title-top {
                (poster(d.picture.as_deref(), &t.name))
                div.stack.tight {
                    div.row.tags {
                        @if !t.network.is_empty() { span.tag.blue { (t.network) } }
                        @if !t.status.is_empty() { span.tag { (names::genre(&t.status)) } }
                        @if let Some(r) = t.runtime { span.tag { (r) " min" } }
                        @if let Some(r) = t.rating { span.tag { "★ " (r / 10) "." (r % 10) } }
                        @if !t.language.is_empty() { span.tag { (names::of(names::LANGUAGES, &t.language)) } }
                        @if !t.country.is_empty() { span.tag { (names::of(names::COUNTRIES, &t.country)) } }
                        @for g in &t.genres { span.tag { (names::genre(g)) } }
                    }
                    @if t.overview.is_empty() { p.faint { "No service has a description yet." } } @else { p { (t.overview) } }
                    @if let Some((s, e)) = next { p { b { "Next: " } "S" (format!("{s:02}")) "E" (format!("{:02}", e.number)) @if !e.name.is_empty() { " · " (e.name) } " · " (date(e.day.unwrap_or(today))) } }
                    @if member { div.marks { (buttons(u, t.id, 0, on)) } }
                    @if t.movie { (film_seen(u, d)) }
                    div.row {
                        @for (service, link) in d.elsewhere.iter().filter_map(|(s, r)| elsewhere(s, t.movie, r)) { a.tag href=(link) rel="noreferrer" target="_blank" { (service) } }
                    }
                }
            }
            @if !home.is_empty() {
                ul.lines { @for r in &home { li { span.grow { (KINDS.get(r.kind as usize).copied().unwrap_or("Release")) @if !r.region.is_empty() { span.faint { " " (r.region.to_uppercase()) } } } (date(r.day)) } } }
            }
            @if member { div hx-get={ "/title/" (t.id) "/servers" } hx-trigger="load" hx-swap="outerHTML" {} }
            @if member { div hx-get={ "/title/" (t.id) "/more" } hx-trigger="load" hx-swap="outerHTML" {} }
            @for s in d.seasons.iter().rev() { (season(u, d, s, Some(s.number) == open, member)) }
        }
    }
}

fn film_seen(u: &User, d: &Details) -> Html {
    html! {
        @if let Some(at) = d.last_seen { p.good { "Seen " @if at > 0 { (super::account::when(u, at)) } @if d.times > 1 { ", " (d.times) " times" } } }
        @if d.own_history { (seen_form(u, d.title.id, 0, 0, d.last_seen.is_some(), "I've seen it")) }
    }
}

/// Marks something as seen, or takes that back.
fn seen_form(u: &User, title: i64, season: i64, number: i64, seen: bool, label: &str) -> Html {
    html! {
        form.row method="post" action="/seen" hx-post="/seen" hx-target="#panel" hx-swap="innerHTML" {
            (csrf(u))
            input type="hidden" name="title" value=(title);
            input type="hidden" name="season" value=(season);
            input type="hidden" name="number" value=(number);
            @if seen { button.small.done name="do" value="unsee" aria-label="Seen. Take it back" { "✓" } }
            @else { button.small name="do" value="see" { (label) } }
            @if !seen && number > 1 { button.small.plain name="do" value="upto" { "up to here" } }
        }
    }
}

fn season(u: &User, d: &Details, s: &SeasonDetails, open: bool, member: bool) -> Html {
    let today = u.today();
    let name = if s.number == 0 { "Specials".to_string() } else { format!("Season {}", s.number) };
    html! {
        details.panel open[open] {
            summary {
                b { (name) } " "
                span.dim { @if s.watched > 0 { (s.watched) " of " } (s.total) " episodes" }
                @if s.tracked { " " span.tag.gold { "on your list" } }
            }
            ul.eps {
                @for e in &s.episodes {
                    li {
                        span.dim { "E" (format!("{:02}", e.number)) }
                        span {
                            (e.name)
                            @match e.finale { 1 => { " " span.tag.red { "Mid-season finale" } }, 2 => { " " span.tag.red { "Season finale" } }, 3 => { " " span.tag.red { "Series finale" } }, _ => {} }
                            @if let Some(day) = e.day { br; span.faint { (date(day)) } }
                        }
                        @if d.own_history && e.day.is_none_or(|x| x <= today) { (seen_form(u, d.title.id, s.number, e.number, e.seen.is_some(), "Seen")) }
                        @else if let Some(at) = e.seen { span.good title=(super::account::when(u, at)) { "✓" } }
                        @else { span {} }
                    }
                }
            }
            @if member && s.episodes.len() < s.total as usize {
                button.small hx-get={ "/title/" (d.title.id) "/season/" (s.number) } hx-target="closest details" hx-swap="outerHTML" { "Look for the other episodes" }
            }
        }
    }
}

async fn one_season(State(app): State<Arc<App>>, u: User, Path((id, number)): Path<(i64, i64)>) -> Res<Html> {
    app.fetch_seasons(id, &[number]).await?;
    let d = app.details(&u, id).await?;
    let s = d.seasons.iter().find(|s| s.number == number).ok_or_else(|| Fail::missing("season"))?;
    Ok(season(&u, &d, s, true, true))
}

/// Which of the person's own servers could take this title. Asked for after the panel is open,
/// because a server at home may be asleep.
async fn servers(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>) -> Res<Html> {
    let all = app.standings(&u, id).await?;
    let to = format!("/title/{id}/servers");
    Ok(html! {
        @if !all.is_empty() {
            div.row {
                @for s in &all {
                    @match s.there {
                        Some(true) => span.tag.green { "On " (s.kind.label()) },
                        None => span.tag { (s.kind.label()) " isn't answering" },
                        Some(false) => form method="post" action=(to) hx-post=(to) hx-swap="outerHTML" {
                            (csrf(&u))
                            input type="hidden" name="kind" value=(s.kind.name());
                            button.small { @if s.kind == Kind::Seerr { "Ask Seerr for it" } @else { "Add to " (s.kind.label()) } }
                        },
                    }
                }
            }
        }
    })
}

async fn send_to(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let said = app.send_to(&p.user, Kind::parse(p.form.get("kind"))?, id).await?;
    Ok(if p.part { html! { span.good { (said) } }.into_response() } else { p.done() })
}

/// Cast and videos: nice to have, not kept, and fetched after the panel is already open.
async fn more(State(app): State<Arc<App>>, _: User, Path(id): Path<i64>) -> Res<Html> {
    let Some(m) = app.extras(id).await? else { return Ok(html! {}) };
    Ok(html! {
        @if !m.cast.is_empty() {
            details { summary { "Cast" } ul.cast { @for c in &m.cast { li { (poster(c.picture.as_deref(), &c.name)) b { (c.name) } span.faint { (c.role) } } } } }
        }
        @if let Some(first) = m.videos.first() {
            details {
                summary { (first.kind) @if m.videos.len() > 1 { "s and more" } }
                // Each link loads its video in the same frame, so only one can ever play.
                iframe.video name="video" src={ "https://www.youtube-nocookie.com/embed/" (first.key) } title=(first.name) loading="lazy" allowfullscreen referrerpolicy="strict-origin-when-cross-origin" {}
                @if m.videos.len() > 1 { ul.row { @for v in &m.videos { li { a.tag href={ "https://www.youtube-nocookie.com/embed/" (v.key) } target="video" { (v.name) } } } } }
            }
        }
    })
}

async fn seen(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let f = &p.form;
    let (title, season, number) = (f.number("title")?, f.number("season")?, f.number("number")?);
    match f.get("do") {
        "unsee" => app.unsaw(&p.user, title, season, number).await?,
        what => app.saw(&p.user, title, season, number, what == "upto", day::parse(f.get("on"))).await?,
    }
    if !p.part {
        return Ok(p.done());
    }
    Ok(panel(&p.user, &app.details(&p.user, title).await?, true, true).into_response())
}

#[derive(Deserialize)]
pub struct Words {
    #[serde(default)]
    q: String,
}

async fn search(State(app): State<Arc<App>>, u: User, Query(w): Query<Words>) -> Res<Response> {
    app.watch_proxy();
    let q = w.q.trim();
    if q.is_empty() {
        return Ok(Redirect::to("/calendar").into_response());
    }
    let (found, note) = app.search(q).await?;
    let marks = app.marks(u.id).await?;
    let body = html! {
        h1 { "“" (q) "”" }
        @if let Some(n) = note { p.bad { (n) } }
        p.dim { (number(found.len())) (if found.len() == 1 { " title" } else { " titles" }) }
        div.cards hx-target="#panel" hx-swap="innerHTML" {
            @for t in &found {
                @let to = format!("/title/{}", t.id);
                article.card {
                    a href=(to) hx-get=(to) tabindex="-1" aria-hidden="true" { (poster(app.poster(&t.poster, 168).as_deref(), &t.name)) }
                    div.in {
                        a.name href=(to) hx-get=(to) { (t.name) }
                        span.dim { @if t.movie { "Film" } @else { "Show" } @if let Some(y) = t.year { " · " (y) } }
                        @if !t.network.is_empty() { span.faint { (t.network) } }
                    }
                    (buttons(&u, t.id, 0, marks.of(t.id)))
                }
            }
        }
    };
    Ok(page(&app, &u, "Search", At::Elsewhere, "stack", body).into_response())
}
