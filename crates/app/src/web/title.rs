//! One title's details, in a panel over any page or on a page of its own, and searching.

use super::{
    assets,
    calendar::{back_link, buttons, poster, score},
    servers::on_card,
    shell::{At, csrf, page},
};
use crate::{
    App,
    auth::{Posted, User, encode},
    calendar::release_label,
    distrakt::{Details, SeasonDetails},
    error::{Fail, Res},
    libraries::{Kind, Standing},
    names,
    titles::elsewhere,
};
use axum::{
    Router,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::{day, text::number};
use maud::{Html, html};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/title/{id}", get(show))
        .route("/title/{id}/more", get(more))
        .route("/title/{id}/servers", get(servers).post(send_to))
        .route("/title/{id}/season/{number}", get(one_season).post(change_season))
        .route("/title/{id}/viewings/{season}/{number}", get(viewings))
        .route("/search", get(search))
        .route("/search/quick", get(quick))
        .route("/seen", post(seen))
}

async fn show(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, headers: HeaderMap) -> Res<Html> {
    app.watch_proxy();
    app.freshen(id).await;
    let d = app.details(&u, id).await?;
    if headers.contains_key("hx-request") {
        return Ok(panel(&u, &d, true, true, None));
    }
    let body = html! { p { a href=(back_link(&headers, &app)) { "‹ Back" } } div.panel { (panel(&u, &d, false, true, None)) } };
    Ok(page(&app, &u, &d.title.name, At::Elsewhere, "mid stack", body))
}

fn date(d: i64) -> String {
    day::date(d).strftime("%-d %b %Y").to_string()
}

/// Everything about a title. `over` is set when it opens over another page. A visitor to a shared
/// page isn't a `member`, and gets no buttons and nothing that asks a service. `focus` is a season
/// to show open.
pub fn panel(u: &User, d: &Details, over: bool, member: bool, focus: Option<i64>) -> Html {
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
        .find(|s| Some(s.number) == focus)
        .or_else(|| d.seasons.iter().rev().find(|s| s.tracked))
        .or_else(|| d.seasons.iter().rev().find(|s| s.number > 0 && s.episodes.first().is_some_and(|e| e.day.is_some_and(|x| x <= today))))
        .or(d.seasons.last())
        .map(|s| s.number);
    // Some titles have two numbers at one service. One link to it is enough.
    let mut links: Vec<_> = d.elsewhere.iter().filter_map(|(s, r)| elsewhere(s, t.movie, r)).collect();
    links.dedup_by_key(|l| l.0);
    let real: Vec<_> = d.seasons.iter().filter(|s| s.number > 0).collect();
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
                        @if !t.age.is_empty() { span.tag { (names::of(names::AGES, &t.age)) } }
                        @if let Some(r) = t.runtime { span.tag { (r) " min" } }
                        @if let Some(r) = t.rating { span.tag { "★ " (score(r)) } }
                        @if let Some(r) = t.imdb { span.tag { "IMDb " (score(r)) } }
                        @if !t.form.is_empty() { span.tag { (names::of(names::FORMS, &t.form)) } }
                        @if !t.language.is_empty() { span.tag { (names::of(names::LANGUAGES, &t.language)) } }
                        @if !t.country.is_empty() { span.tag { (names::of(names::COUNTRIES, &t.country)) } }
                        @for g in &t.genres { span.tag { (names::genre(g)) } }
                    }
                    @if t.overview.is_empty() { p.faint { "No service has a description yet." } } @else { p { (t.overview) } }
                    @if !real.is_empty() {
                        p.dim { (real.len()) (if real.len() == 1 { " season" } else { " seasons" }) ", " (number(real.iter().map(|s| s.total as usize).sum())) " episodes" }
                    }
                    @if let Some((s, e)) = next { p { b { "Next: " } "S" (format!("{s:02}")) "E" (format!("{:02}", e.number)) @if !e.name.is_empty() { " · " (e.name) } " · " (date(e.day.unwrap_or(today))) } }
                    @if member { div.marks { (buttons(u, t.id, 0, on)) } }
                    @if t.movie && member { (film_seen(u, d)) (later(u, t.id, 0, d.put_off)) }
                    div.row {
                        @for (service, link) in &links { a.tag href=(link) rel="noreferrer" target="_blank" { (service) } }
                    }
                }
            }
            @if !home.is_empty() {
                ul.lines { @for r in &home { li { span.grow { (release_label(r.kind)) @if !r.region.is_empty() { span.faint { " " (r.region.to_uppercase()) } } } (date(r.day)) } } }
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
        div.row {
            @if d.last_seen.is_none() { (seen_form(u, d.title.id, 0, 0, false, "I've seen it")) }
            (more_views(d.title.id, 0, 0, if d.last_seen.is_some() { "Viewings" } else { "Seen it earlier" }))
        }
        div.views {}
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

/// Opens every time something was seen, right below it.
fn more_views(title: i64, season: i64, number: i64, label: &str) -> Html {
    let to = format!("/title/{title}/viewings/{season}/{number}");
    html! { a.btn.small.plain href=(to) hx-get=(to) hx-target="next .views" hx-swap="innerHTML" aria-label={ (label) @if number > 0 { " of episode " (number) } } { @if number > 0 { "⋯" } @else { (label) } } }
}

fn season(u: &User, d: &Details, s: &SeasonDetails, open: bool, member: bool) -> Html {
    let today = u.today();
    let usual = if s.number == 0 { "Specials".to_string() } else { format!("Season {}", s.number) };
    html! {
        details.panel open[open] {
            summary {
                b { (usual) } " "
                @if !s.name.is_empty() && s.name != usual { span { (s.name) " " } }
                span.dim { @if s.watched > 0 { (s.watched) " of " } (s.total) " episodes" }
                @if s.tracked { " " span.tag.gold { "on your list" } }
                @if s.put_off { " " span.tag { "in your Backlog" } }
            }
            @if !s.overview.is_empty() { p.dim { (s.overview) } }
            @if member && s.number > 0 { (season_acts(u, d, s)) }
            ul.eps {
                @for e in &s.episodes {
                    li {
                        span.dim { "E" (format!("{:02}", e.number)) }
                        span {
                            (e.name)
                            @match e.finale { 1 => { " " span.tag.red { "Mid-season finale" } }, 2 => { " " span.tag.red { "Season finale" } }, 3 => { " " span.tag.red { "Series finale" } }, _ => {} }
                            br;
                            span.faint {
                                @if let Some(day) = e.day { (date(day)) }
                                @if let Some(m) = e.runtime.filter(|m| *m > 0) { " · " (m) " min" }
                                @if let Some(r) = e.rating.filter(|r| *r > 0) { " · ★ " (score(r)) }
                            }
                        }
                        @if member && e.day.is_none_or(|x| x <= today) {
                            div.row {
                                @if d.own_history || e.seen.is_none() { (seen_form(u, d.title.id, s.number, e.number, e.seen.is_some(), "Seen")) }
                                @else if let Some(at) = e.seen { span.good title=(super::account::when(u, at)) { "✓" } }
                                (more_views(d.title.id, s.number, e.number, "Viewings"))
                            }
                            div.views {}
                        }
                        @else if e.seen.is_some() { span.good { "✓" } }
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

/// Puts a season or a film in the Backlog, or takes it out.
fn later(u: &User, title: i64, season: i64, there: bool) -> Html {
    let to = format!("/title/{title}/season/{season}");
    html! {
        form.row method="post" action=(to) hx-post=(to) hx-target="#panel" hx-swap="innerHTML" {
            (csrf(u))
            @if there { button.small name="do" value="bring-back" { "Bring it back from my Backlog" } }
            @else { button.small name="do" value="backlog" { "Put it in my Backlog" } }
        }
    }
}

/// What can be done with a whole season.
fn season_acts(u: &User, d: &Details, s: &SeasonDetails) -> Html {
    let to = format!("/title/{}/season/{}", d.title.id, s.number);
    let form = |inner: Html| html! { form.row method="post" action=(to) hx-post=(to) hx-target="#panel" hx-swap="innerHTML" { (csrf(u)) (inner) } };
    let this = day::month_of(u.today());
    html! {
        div.row {
            @if s.tracked { (form(html! { button.small name="do" value="drop" { "Take it off my list" } })) }
            @else if !s.put_off { (form(html! { button.small name="do" value="track" { "Put this season on my list" } })) }
            (later(u, d.title.id, s.number, s.put_off))
            details.menu {
                summary.btn.small.plain { "More" }
                div.stack {
                    (form(html! { label { "I'm watching it again since" input type="date" name="from" value=(day::date(u.today())) max=(day::date(u.today())) required; } button.small name="do" value="again" { "Start again" } }))
                    (form(html! { label { "I finished it in" input type="month" name="month" value=(day::month_name(this - 1)) max=(day::month_name(this - 1)) required; } button.small name="do" value="finished" { "Write it down" } }))
                    @if s.own > 0 { (form(html! { button.small.risky name="do" value="unsee" { "Remove the " (s.own) " marks I made here" } })) }
                }
            }
        }
    }
}

async fn change_season(State(app): State<Arc<App>>, Path((id, number)): Path<(i64, i64)>, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    match f.get("do") {
        "track" => app.watch(u, id, Some(number), true).await?,
        "drop" => app.drop_season(u, id, number).await?,
        "backlog" => app.put_off(u, id, number).await?,
        "bring-back" => app.bring_back(u, id, number).await?,
        "again" => {
            let from = day::parse(f.get("from")).filter(|d| *d <= u.today()).ok_or_else(|| Fail::bad("Choose the day you started."))?;
            app.watch_again(u, id, number, Some(day::begins(from, &u.zone))).await?
        }
        "finished" => {
            let month = day::parse_month(f.get("month")).ok_or_else(|| Fail::bad("Choose a month."))?;
            app.file_in(u, id, number, month).await?
        }
        "unsee" => app.unsaw(u, id, number, None, None).await?,
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    if !p.part {
        return Ok(p.done());
    }
    Ok(panel(u, &app.details(u, id).await?, true, true, Some(number)).into_response())
}

/// What a field for a day and a time says, where the person is.
pub fn moment(u: &User, s: &str) -> Res<Option<i64>> {
    if s.is_empty() {
        return Ok(None);
    }
    let at = s
        .parse::<jiff::civil::DateTime>()
        .ok()
        .and_then(|d| u.zone.to_ambiguous_zoned_datetime(d).compatible().ok())
        .map(|z| z.timestamp().as_second());
    at.map(Some).ok_or_else(|| Fail::bad("Choose a day and a time."))
}

async fn viewings(
    State(app): State<Arc<App>>,
    u: User,
    Path((id, season, number)): Path<(i64, i64, i64)>,
    headers: HeaderMap,
) -> Res<Html> {
    let all = app.viewings(&u, id, season, number).await?;
    let said = |s: &str| crate::links::Service::parse(s).map_or("here", |s| s.label());
    let at = |t: i64| u.zone.to_datetime(jiff::Timestamp::from_second(t).unwrap_or_default());
    let field = |name: &str, value: &str| html! { input type="hidden" name=(name) value=(value); };
    let which = html! { (csrf(&u)) (field("title", &id.to_string())) (field("season", &season.to_string())) (field("number", &number.to_string())) };
    let body = html! {
        div.stack.tight {
            @if !all.is_empty() {
                ul.lines { @for v in &all {
                    li {
                        span.grow { @if v.at > 0 { (at(v.at).strftime("%-d %b %Y, %-I:%M %p").to_string()) } @else { "Nobody says when" } " " span.faint { "(" (said(&v.service)) ")" } }
                        @if v.service == "here" {
                            form method="post" action="/seen" hx-post="/seen" hx-target="#panel" hx-swap="innerHTML" { (which) (field("at", &v.at.to_string())) button.small.risky name="do" value="unsee" { "Remove" } }
                        }
                    }
                } }
            }
            form.row method="post" action="/seen" hx-post="/seen" hx-target="#panel" hx-swap="innerHTML" {
                (which)
                input type="datetime-local" name="on" value=(at(crate::ids::now()).strftime("%Y-%m-%dT%H:%M").to_string()) aria-label="When you saw it" required;
                button.small name="do" value="see" { "I saw it then" }
                @if number > 1 { button.small.plain name="do" value="upto" { "And all before it" } }
            }
        }
    };
    if headers.contains_key("hx-request") {
        return Ok(body);
    }
    let name = app.title_name(id).await?;
    let body = html! { p { a href={ "/title/" (id) } { "‹ " (name) } } h1 { @if season > 0 { "Season " (season) ", episode " (number) } @else { (name) } } div.panel { (body) } };
    Ok(page(&app, &u, &name, At::Elsewhere, "narrow stack", body))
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
    let kind = Kind::parse(p.form.get("kind"))?;
    let said = app.send_to(&p.user, kind, id).await?;
    // Any cards of it on the page behind say so too.
    let cards = on_card(&p.user, id, &Standing { kind, there: Some(true) }, true);
    Ok(if p.part { html! { span.good { (said) } (cards) }.into_response() } else { p.done() })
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
    let (u, f) = (&p.user, &p.form);
    let (title, season, number) = (f.number("title")?, f.number("season")?, f.get("number").parse::<i64>().ok());
    let mut undo = None;
    match f.get("do") {
        "unsee" => app.unsaw(u, title, season, number, f.get("at").parse().ok()).await?,
        what @ ("see" | "upto") => {
            let number = number.ok_or_else(|| Fail::missing("episode"))?;
            let at = app.saw(u, title, season, number, what == "upto", moment(u, f.get("on"))?).await?;
            // Many at once, or at another time, is where a slip costs the most to put right by hand.
            undo = (what == "upto").then_some(at);
        }
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    if !p.part {
        return Ok(p.done());
    }
    let d = app.details(u, title).await?;
    let body = html! {
        @if let Some(at) = undo {
            form.row method="post" action="/seen" hx-post="/seen" hx-target="#panel" hx-swap="innerHTML" {
                (csrf(u))
                input type="hidden" name="title" value=(title);
                input type="hidden" name="season" value=(season);
                input type="hidden" name="at" value=(at);
                span.good.grow { "Marked as seen, with everything before it." }
                button.small name="do" value="unsee" { "Undo" }
            }
        }
        (panel(u, &d, true, true, Some(season)))
    };
    Ok(body.into_response())
}

/// Suggestions while someone types in the search field, from what is already here.
async fn quick(State(app): State<Arc<App>>, u: User, Query(w): Query<Words>) -> Res<Html> {
    let found = app.quick(&u, &w.q).await?;
    Ok(html! {
        @for x in &found {
            @let t = &x.title;
            @let to = format!("/title/{}", t.id);
            li {
                (poster(app.poster(&t.poster, 60).as_deref(), &t.name))
                a.grow href=(to) hx-get=(to) hx-target="#panel" hx-swap="innerHTML" { (t.name) @if let Some(y) = t.year { " " span.dim { "(" (y) ")" } } @if !t.network.is_empty() { br; span.faint { (t.network) } } }
                @if let Some(d) = x.day {
                    a.btn.small.plain title="See it in the calendar" href={ "/calendar?kind=" (x.calendar.slug()) "&day=" (day::date(d)) "&find=" (t.id) "#found" } { (date(d)) }
                }
            }
        }
        @if !w.q.trim().is_empty() { li { a href={ "/search?q=" (encode(w.q.trim())) } { "Search everywhere for “" (w.q.trim()) "”" } } }
    })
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
                    div.pic {
                        a href=(to) hx-get=(to) tabindex="-1" aria-hidden="true" { img src=(app.poster(&t.poster, 400).unwrap_or_else(|| assets::url("no-poster.webp"))) alt="" loading="lazy" width="200" height="300"; }
                        span.b.ep { @if t.movie { "Movie" } @else { "Show" } }
                        (buttons(&u, t.id, 0, marks.of(t.id)))
                    }
                    div.in {
                        div.head { a.name href=(to) hx-get=(to) { (t.name) } @if let Some(y) = t.year { span { (y) } } }
                        @if !t.network.is_empty() { span.dim { "📡 " (t.network) } }
                    }
                }
            }
        }
    };
    Ok(page(&app, &u, "Search", At::Elsewhere, "stack", body).into_response())
}
