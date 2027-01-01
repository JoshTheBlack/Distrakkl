//! Distrakt: the monthly tracker and the posts made from it.

use super::{
    assets,
    calendar::poster,
    shell::{self, At, Bar, act, csrf, page, page_with},
};
use crate::{
    App,
    auth::{Posted, User},
    distrakt::{Line, Moment, Month, Standing, When, Written, message_limit},
    error::{Fail, Res},
};
use axum::{
    Router,
    extract::{Query, State},
    http::header,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::{
    day,
    post::{FIELDS, Layout, Post, Section, Sort, length},
    season::Part,
    text::number,
};
use maud::{Html, html};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/distrakt", get(show))
        .route("/distrakt/do", post(change))
        .route("/distrakt/when", get(ask_when))
        .route("/distrakt/emoji", get(emoji_picture).post(save_emoji))
        .route("/distrakt/start", get(start).post(started))
        .route("/distrakt/posts", get(posts))
        .route("/distrakt/layout", get(layout).post(save_layout))
        .route("/distrakt/layout/preview", post(preview))
        .route("/distrakt/layout/import", post(import_layout))
        .route("/distrakt/fill", post(fill))
        .route("/distrakt/settings", get(settings).post(save_settings))
}

#[derive(Deserialize)]
struct Which {
    #[serde(default)]
    month: String,
    #[serde(default)]
    nitro: String,
}

impl Which {
    fn number(&self, u: &User) -> i64 {
        day::parse_month(&self.month).unwrap_or(day::month_of(u.today()))
    }
}

async fn show(State(app): State<Arc<App>>, u: User, Query(w): Query<Which>) -> Res<Response> {
    if !u.prefs.seen.contains("distrakt") {
        return Ok(Redirect::to("/distrakt/start").into_response());
    }
    app.watch_proxy();
    app.read_history_soon(&u).await?;
    let m = app.month(&u, w.number(&u)).await?;
    let body = html! {
        (tabs(&m, "list"))
        // What is open beside the month. Outside of it, so that it stays open while the month is drawn again.
        @for (id, label) in [("show-nothing", "Nothing open beside the month"), ("show-upcoming", "Upcoming"), ("show-backlog", "Backlog")] {
            input.opens type="radio" name="beside" id=(id) aria-label=(label) checked[id == "show-nothing"];
        }
        div id="month" { (month(&u, &m)) }
    };
    Ok(page_with(&app, &u, &format!("Distrakt, {}", m.name), At::Distrakt, "", bar(&u, &m, "/distrakt"), body).into_response())
}

/// The month being looked at, with the way to the ones beside it.
fn bar(u: &User, m: &Month, here: &str) -> Bar {
    let at = |n: i64| format!("{here}?month={}", day::month_name(n));
    let title = html! { h1 { span.words { (m.name) } span.short aria-hidden="true" { (m.month) } } };
    Bar {
        lead: html! {
            (shell::steps(&at(m.number - 1), title, &at(m.number + 1), "month"))
            @if !m.current { a.pill href=(at(day::month_of(u.today()))) { (shell::label("📅", "This month")) } }
        },
        acts: html! { button.pill type="button" popovertarget="find" { (shell::label("➕", "Add")) } },
        ..Bar::default()
    }
}

/// The parts of Distrakt. The settings have no month, and lead back to the current one.
fn tabs(m: &Month, on: &str) -> Html {
    let of = if m.current { String::new() } else { format!("?month={}", m.month) };
    html! {
        nav.tabs aria-label="Distrakt" {
            @for (name, to, label) in [("list", format!("/distrakt{of}"), "This month's shows"), ("posts", format!("/distrakt/posts{of}"), "Posts"), ("look", "/distrakt/layout".into(), "How posts look"), ("settings", "/distrakt/settings".into(), "Settings")] {
                a href=(to) aria-current=[(name == on).then_some("page")] { (if name == "list" && !m.current { "Shows" } else { label }) }
            }
        }
    }
}

/// A button that changes something about one line.
fn button(u: &User, m: &Month, l: &Line, what: &str, class: &str, label: &str) -> Html {
    html! {
        form method="post" action="/distrakt/do" hx-post="/distrakt/do" hx-target="#month" hx-swap="innerHTML" {
            (csrf(u))
            input type="hidden" name="month" value=(m.month);
            input type="hidden" name="title" value=(l.title);
            input type="hidden" name="season" value=(l.season);
            button class=(class) name="do" value=(what) { (label) }
        }
    }
}

fn month(u: &User, m: &Month) -> Html {
    let empty = m.groups.iter().all(|g| g.lines.is_empty()) && m.later.is_empty();
    html! {
        @if !empty { (sections(m)) }
        @if m.reading {
            p.panel { "Your watch history is being read for the first time. That takes a minute or two for a long one. Reload the page to see how it's going; nothing is decided until it's done." }
        }
        @if !m.questions.is_empty() || !m.returning.is_empty() { div.pair.asked {
        @if !m.questions.is_empty() {
            section.panel {
                h2 { "You watched something that isn't on your list" }
                ul.lines.keep id="in-questions" {
                    @for q in &m.questions {
                        li {
                            (poster(q.line.poster.as_deref(), &q.line.name))
                            span.grow { span.titled { (name(&q.line)) } span.under.dim { @if q.again { "Finished before. Are you watching it again?" } @else { (q.line.watched) " of " (q.line.total) " seen" } } }
                            (button(u, m, &q.line, if q.again { "again" } else { "track" }, "small main", if q.again { "Watching again" } else { "Add to my list" }))
                            (button(u, m, &q.line, "later", "small", "Not this month"))
                            (button(u, m, &q.line, "drop", "small", "No"))
                        }
                    }
                }
            }
        }
        @if !m.returning.is_empty() {
            section.panel {
                div.row.between { h2 { "Back with a new season" } (act(u, "/distrakt/do", &[("do", "track-all"), ("month", &m.month)], "small", "Add all")) }
                ul.lines.keep id="in-offers" {
                    @for l in &m.returning {
                        li {
                            (poster(l.poster.as_deref(), &l.name))
                            span.grow { span.titled { (name(l)) } span.under.dim { "Starts " (l.first.map_or("soon".into(), words)) } }
                            (button(u, m, l, "track", "small main", "Add"))
                            (button(u, m, l, "later", "small", "Not this month"))
                            (button(u, m, l, "drop", "small", "No"))
                        }
                    }
                }
            }
        }
        } }
        @if empty && !m.reading {
            div.panel.empty {
                h2 { "Nothing here yet" }
                @if m.current { p { "Press Watching on a show in the calendar and it shows up here. " } a.btn.main href="/calendar?kind=premieres" { "Find a show" } }
                @else if m.number < day::month_of(u.today()) { p { "There is no record of this month. It can be made from your watch history." } (fill_form(u, m, "Fill it in")) }
                @else { p { "Nothing starts here yet." } }
            }
        }
        @if !m.current && m.number < day::month_of(u.today()) && m.groups.iter().any(|g| !g.lines.is_empty()) {
            div.row { span.dim { "Missing something?" } (fill_form(u, m, "Add what my watch history has")) span.faint { "Or open a show, and write down the month you finished a season in." } }
        }
        @if !empty {
            div.pair.running { @for p in [Part::Cleanup, Part::Keepup] { @if m.current { (section(u, m, p)) } } }
            div.cols.rest { (section(u, m, Part::New)) (section(u, m, Part::Returning)) }
            div.rest.three { (section(u, m, Part::Completed)) (section(u, m, Part::Movies)) (section(u, m, Part::Abandoned)) }
        }
        @if m.current { (beside(u, m)) }
    }
}

/// Links to every list, always in reach.
fn sections(m: &Month) -> Html {
    let parts = [Part::Cleanup, Part::Keepup, Part::New, Part::Returning, Part::Completed, Part::Movies, Part::Abandoned];
    html! {
        nav.sections aria-label="Lists" {
            @for p in parts.into_iter().filter(|p| m.current || !matches!(p, Part::Cleanup | Part::Keepup)) {
                a href={ "#" (p.name()) } { (if p == Part::New { "New" } else { p.label() }) " " span.faint { (number(m.lines(p).len())) } }
            }
            @if m.current {
                label for="show-upcoming" { "Upcoming " span.faint { (number(m.later.len())) } }
                label for="show-backlog" { "Backlog " span.faint { (number(m.backlog.len())) } }
            }
        }
    }
}

/// A list whose lines can be dragged to others, when it is this month's. `takes` names the lists it takes lines from.
fn lines(u: &User, m: &Month, p: Option<Part>, name: &str, takes: &str, some: &[&Line]) -> Html {
    html! {
        ul.lines data-lane=[m.current.then_some(name)] data-takes=[m.current.then_some(takes)] { @for l in some { (line(u, m, p, l)) } }
    }
}

/// What can be given up or put off. The app decides itself where on the list something belongs, so
/// these take only what comes back to it.
const BACK: &str = "backlog abandoned";

fn section(u: &User, m: &Month, p: Part) -> Html {
    let all: Vec<&Line> = m.lines(p).iter().collect();
    let takes = match p {
        Part::Abandoned => "cleanup keepup new returning upcoming backlog",
        Part::Completed if m.current => "cleanup keepup new returning backlog",
        Part::Completed | Part::Movies => "",
        _ => BACK,
    };
    let plan: Vec<&Line> = if p == Part::Movies { m.lines(Part::ToWatch).iter().collect() } else { vec![] };
    html! {
        section.panel id=(p.name()) {
            h2 { (p.label()) " " span.faint { (number(all.len())) @if !plan.is_empty() { " seen, " (number(plan.len())) " to watch" } } }
            div.keep id={ "in-" (p.name()) } {
                // What is still airing goes by the day it airs on, as in the posts.
                @if p == Part::Keepup && !all.is_empty() {
                    @for d in 0..=7 {
                        @let some: Vec<&Line> = all.iter().filter(|l| l.shape.weekday.filter(|w| *w < 7).unwrap_or(7) == d).copied().collect();
                        @if !some.is_empty() { h3 { (day::WEEKDAYS.get(d).copied().unwrap_or("Any day")) } (lines(u, m, Some(p), p.name(), takes, &some)) }
                    }
                }
                @else { (lines(u, m, Some(p), p.name(), takes, &all)) }
                @if !plan.is_empty() { h3 { "Intend to watch" } (lines(u, m, Some(Part::ToWatch), Part::ToWatch.name(), "backlog", &plan)) }
            }
        }
    }
}

/// The tabs at the edge of the screen, and the two lists they open there.
fn beside(u: &User, m: &Month) -> Html {
    let tabs = [("backlog", "Backlog", m.backlog.len()), ("upcoming", "Upcoming", m.later.len())];
    let close = |what: &str| html! { label.btn.small.plain for="show-nothing" title={ "Close " (what) } { "✕" span.sr { "Close" } } };
    html! {
        nav.edge aria-label="Beside the month" {
            @for (name, label, n) in tabs {
                label.tab for={ "show-" (name) } data-opens { (assets::icon(name)) span.n { (number(n)) } span.words { (label) } }
            }
        }
        aside.drawer.keep id="upcoming" aria-label="Upcoming" {
            header { h2 { "Upcoming " span.faint { (number(m.later.len())) } } span.grow {} (close("Upcoming")) }
            p.faint { "On your list, and starting after this month or on a day nobody has said yet." }
            // The first season is a new show, and any other one is returning.
            ul.lines data-lane="upcoming" data-takes=(BACK) { @for l in &m.later { (line(u, m, Some(if l.season == 1 { Part::New } else { Part::Returning }), l)) } }
        }
        aside.drawer.keep id="backlog" aria-label="Backlog" {
            header { h2 { "Backlog " span.faint { (number(m.backlog.len())) } } span.grow {} (close("Backlog")) }
            p.faint { "For later. Nothing here is in your posts. Drag titles in and out, or use Manage. Watching an episode brings a show back by itself." }
            (lines(u, m, None, "backlog", "cleanup keepup new returning upcoming towatch abandoned", &m.backlog.iter().collect::<Vec<_>>()))
        }
    }
}

fn fill_form(u: &User, m: &Month, label: &str) -> Html {
    act(u, "/distrakt/fill", &[("month", &m.month)], "small", label)
}

async fn fill(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let month = day::parse_month(p.form.get("month")).ok_or_else(|| Fail::missing("month"))?;
    if app.fill(&p.user, month).await? == 0 {
        return Err(Fail::bad("Your watch history has nothing to add to that month."));
    }
    Ok(p.done())
}

fn words(d: i64) -> String {
    day::date(d).strftime("%a %-d %b").to_string()
}

fn name(l: &Line) -> Html {
    let to = format!("/title/{}", l.title);
    html! { a.name href=(to) title=(l.name) hx-get=(to) hx-target="#panel" hx-swap="innerHTML" { (l.name) } " " span.dim { (l.code()) @if l.season == 0 { @if let Some(y) = l.year { "(" (y) ")" } } } }
}

/// Whether a line's count can be relied on: a colour, and what it means.
fn trust(u: &User, l: &Line) -> Option<(&'static str, String)> {
    if l.reads.is_empty() {
        return None;
    }
    let of = |s: Standing| l.reads.iter().filter(move |r| r.standing == s);
    let names = |s: Standing| of(s).map(|r| r.service.label()).collect::<Vec<_>>().join(" and ");
    let mut said = vec![];
    if of(Standing::Reads).count() > 0 {
        let at = of(Standing::Reads).map(|r| r.at).min().unwrap_or(0);
        said.push(if at == 0 {
            format!("{} has yet to be read.", names(Standing::Reads))
        } else {
            format!("Counted from {}, last read {}.", names(Standing::Reads), super::account::when(u, at))
        });
    }
    if of(Standing::Unknown).count() > 0 {
        said.push(format!("{} hasn't been asked about this show yet.", names(Standing::Unknown)));
    }
    if of(Standing::Unlisted).count() > 0 {
        said.push(format!("{} doesn't have this show, so what you watch there can't count.", names(Standing::Unlisted)));
    }
    if of(Standing::Broken).count() > 0 {
        said.push(format!("{} refused your login. Link it again to read what's new.", names(Standing::Broken)));
    }
    let good = of(Standing::Reads).count() + of(Standing::Unknown).count();
    Some((
        if good == l.reads.len() {
            "all"
        } else if good > 0 {
            "some"
        } else {
            "none"
        },
        said.join(" "),
    ))
}

/// What each service counts, when they don't agree.
fn split(l: &Line) -> Option<String> {
    let reads: Vec<_> = l.reads.iter().filter(|r| r.standing == Standing::Reads).collect();
    let differ = reads.windows(2).any(|w| w[0].watched != w[1].watched);
    differ.then(|| reads.iter().map(|r| format!("{}: {} of {}", r.service.label(), r.watched, l.total)).collect::<Vec<_>>().join(", "))
}

/// Names a network in a way that fits a class.
fn class_of(network: &str) -> String {
    format!("e{}", &crate::crypto::hash_bytes(network.as_bytes())[..10])
}

/// The emoji a network is posted with, to change where it stands. Every line of that network has
/// one, and `swap` makes a copy that replaces them all.
fn emoji(u: &User, network: &str, swap: bool) -> Html {
    let class = class_of(network);
    let own = u.prefs.emoji.get(network).is_some_and(|e| !e.is_empty());
    let code = u.prefs.emoji_for(network);
    html! {
        form class={ "emoji " (class) @if !own { " usual" } } method="post" action="/distrakt/emoji" hx-post="/distrakt/emoji" hx-trigger="change" hx-swap="none" hx-swap-oob=[swap.then(|| format!("outerHTML:.{class}"))] {
            (csrf(u))
            input type="hidden" name="network" value=(network);
            input name="code" value=(code) maxlength="80" spellcheck="false" autocomplete="off" aria-label={ "Discord emoji for " (network) } title={ "Discord emoji for " (network) @if !own { ". It has none of its own yet" } };
        }
    }
}

/// What can be done with a line besides the usual, behind one button.
fn manage(u: &User, m: &Month, l: &Line, place: &str, can: &[(&str, &str)]) -> Html {
    let id = format!("m-{place}-{}-{}", l.title, l.season);
    html! {
        button.small type="button" popovertarget=(id) { "Manage" }
        form.pop.choices id=(id) popover="auto" method="post" action="/distrakt/do" hx-post="/distrakt/do" hx-target="#month" hx-swap="innerHTML" {
            (csrf(u))
            input type="hidden" name="month" value=(m.month);
            input type="hidden" name="title" value=(l.title);
            input type="hidden" name="season" value=(l.season);
            @for (what, label) in can { button name="do" value=(what) { (label) } }
        }
    }
}

/// One line of a list, or of the Backlog when it is in no part of the month.
fn line(u: &User, m: &Month, part: Option<Part>, l: &Line) -> Html {
    let film = l.season == 0;
    let running = matches!(part, Some(Part::Cleanup | Part::Keepup));
    let premiere = matches!(part, Some(Part::New | Part::Returning));
    let short = |d: i64| day::date(d).strftime("%-d %b").to_string();
    let dates = match (part, l.first, l.last) {
        (Some(Part::New | Part::Returning), Some(a), Some(b)) if a != b => {
            Some((format!("{} – {}", short(a), short(b)), "Its first and last episode".to_string()))
        }
        (Some(Part::New | Part::Returning), Some(a), _) => Some((short(a), "Its first episode".into())),
        (Some(Part::Keepup), _, Some(b)) => Some((short(b), "Its last episode".into())),
        _ => None,
    };
    let trust = trust(u, l).filter(|_| running || premiere && m.number >= day::month_of(u.today()));
    let split = split(l).filter(|_| trust.is_some());
    let next = l.next.filter(|n| running && n.day <= u.today());
    let past = !m.current && m.number < day::month_of(u.today());
    let off = |what: &str, question: &str| html! { div.x hx-confirm=(question) { (button(u, m, l, what, "small plain", "✕")) } };
    html! {
        li data-id=[m.current.then(|| format!("{}-{}", l.title, l.season))] {
            @if let Some((state, said)) = &trust { span class={ "dot " (state) } role="img" title=(said) aria-label=(said) {} }
            (poster(l.poster.as_deref(), &l.name))
            span.grow {
                span.titled {
                    (name(l))
                    @if l.again { " " span.tag { "again" } }
                    @if trust.as_ref().is_some_and(|t| t.0 == "none") { " " span.tag.red title=(trust.as_ref().map_or("", |t| &t.1)) { "not counted" } }
                }
                @if let Some(why) = &l.unfiled { span.under.faint { (why) } }
            }
            span.about {
                @if let Some((d, what)) = &dates { span.dates title=(what) { (d) } }
                @if !film {
                    span.net title=(l.network) { @if let Some(x) = &l.logo { img.logo.light[x.light] src=(x.address) alt=(l.network) loading="lazy" width="26" height="26"; } @else { (l.network) } }
                    @if !l.network.is_empty() { (emoji(u, &l.network, false)) }
                    span.count.bad[split.is_some()] title=[split.as_ref()] { (l.watched) "/" (l.total) }
                }
            }
            div.do {
                @if let Some(n) = next {
                    @let to = format!("/distrakt/when?month={}&title={}&season={}", m.month, l.title, l.season);
                    button.small type="button" popovertarget={ "w" (l.title) "-" (l.season) } hx-get=(to) hx-trigger="click once" hx-target="next .pop" hx-swap="innerHTML" title={ "Mark episode " (n.number) " as seen" } { "＋ E" (format!("{:02}", n.number)) }
                    div.pop id={ "w" (l.title) "-" (l.season) } popover="auto" {}
                }
                @match part {
                    Some(Part::Completed) if m.current && l.by_hand => (manage(u, m, l, "completed", &[("not-finished", "Not finished after all"), ("again", "Watch it again"), ("drop-completed", "Remove from this month")])),
                    Some(Part::Completed) => (manage(u, m, l, "completed", &[("again", "Watch it again"), ("drop-completed", "Remove from this month")])),
                    Some(Part::Abandoned) if m.current => (manage(u, m, l, "abandoned", &[("resume", "Un-abandon"), ("backlog", "Move to Backlog"), ("drop-abandoned", "Remove from this month")])),
                    Some(Part::Abandoned) => (manage(u, m, l, "abandoned", &[("resume", "Un-abandon"), ("drop-abandoned", "Remove from this month")])),
                    Some(Part::Movies) => (off("drop-movies", "Remove it from this month?")),
                    Some(Part::ToWatch) => { (button(u, m, l, "saw", "small", "Seen")) (manage(u, m, l, "towatch", &[("backlog", "Move to Backlog"), ("unwatch", "Remove")])) }
                    Some(Part::New | Part::Returning) if past => (off(if part == Some(Part::New) { "drop-new" } else { "drop-returning" }, "Remove it from this month?")),
                    Some(p) => {
                        @if l.unfiled.is_some() { (button(u, m, l, "file", "small", "File it")) }
                        @let acts = [("finished", "Mark completed"), ("backlog", "Move to Backlog"), ("abandon", "Abandon"), ("drop", "Remove")];
                        // What hasn't begun can't be finished, and what is finished needn't be marked.
                        @let open = l.first.is_some_and(|d| d <= u.today()) && (l.total == 0 || l.watched < l.total);
                        (manage(u, m, l, p.name(), if open { &acts } else { &acts[1..] }))
                    }
                    None => {
                        (button(u, m, l, "bring-back", "small", "Bring back"))
                        (manage(u, m, l, "backlog", if film { &[("drop", "Remove")] } else { &[("finished", "Mark completed"), ("abandon", "Abandon"), ("drop", "Remove")] }))
                    }
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct Of {
    month: String,
    title: i64,
    season: i64,
}

/// The ways to say when the next episode was seen.
async fn ask_when(u: User, Query(q): Query<Of>) -> Html {
    let now = u.zone.to_datetime(jiff::Timestamp::now()).strftime("%Y-%m-%dT%H:%M").to_string();
    html! {
        form.stack.tight method="post" action="/distrakt/do" hx-post="/distrakt/do" hx-target="#month" hx-swap="innerHTML" {
            (csrf(&u))
            input type="hidden" name="month" value=(q.month);
            input type="hidden" name="title" value=(q.title);
            input type="hidden" name="season" value=(q.season);
            input type="hidden" name="do" value="next";
            b { "When did you see it?" }
            button.small name="when" value="now" { "Just now" }
            button.small name="when" value="aired" { "When it aired" }
            button.small name="when" value="unknown" { "I don't remember" }
            div.row { input.grow type="datetime-local" name="on" value=(now) max=(now) aria-label="Another time"; button.small name="when" value="on" { "Then" } }
        }
    }
}

#[derive(Deserialize)]
struct Net {
    network: String,
}

/// A network's logo as a file that Discord takes as an emoji.
async fn emoji_picture(State(app): State<Arc<App>>, _: User, Query(q): Query<Net>) -> Res<Response> {
    let body = app.emoji_picture(&q.network).await?;
    let name: String = q.network.to_lowercase().chars().filter(char::is_ascii_alphanumeric).take(30).collect();
    let about =
        [(header::CONTENT_TYPE, "image/png".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}.png\""))];
    Ok((about, body).into_response())
}

async fn save_emoji(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let network = p.form.get("network");
    if network.is_empty() {
        return Err(Fail::bad("Say which network it is for."));
    }
    let mut u = p.user.clone();
    u.prefs.set_emoji(None, std::iter::once((network, p.form.get("code"))));
    app.save_prefs(&p.user, &u.prefs).await?;
    if !p.part {
        return Ok(p.done());
    }
    Ok(emoji(&u, network, true).into_response())
}

async fn change(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    let shown = day::parse_month(f.get("month")).unwrap_or(day::month_of(u.today()));
    let what = f.get("do");
    if what == "track-all" {
        for l in app.month(u, shown).await?.returning {
            app.watch(u, l.title, Some(l.season), true).await?;
        }
        return Ok(p.done());
    }
    let (title, season) = (f.number("title")?, f.number("season")?);
    match what {
        "track" => app.watch(u, title, Some(season), true).await?,
        "again" => app.watch_again(u, title, season, None).await?,
        "unwatch" => app.watch(u, title, None, false).await?,
        "drop" => app.drop_season(u, title, season).await?,
        "later" => app.not_now(u, title, season).await?,
        "abandon" => app.abandon(u, title, season).await?,
        "backlog" => app.put_off(u, title, season).await?,
        "bring-back" => app.bring_back(u, title, season).await?,
        // Dragged from one list to another.
        "move" => match (f.get("from"), f.get("to")) {
            (_, "backlog") => app.put_off(u, title, season).await?,
            (_, "completed") => app.file_in(u, title, season, day::month_of(u.today())).await?,
            (_, "abandoned") => app.abandon(u, title, season).await?,
            ("backlog", _) => app.bring_back(u, title, season).await?,
            ("abandoned", _) => app.resume(u, shown, title, season).await?,
            _ => return Err(Fail::bad("It can't go there.")),
        },
        "resume" => app.resume(u, shown, title, season).await?,
        "finished" => app.file_in(u, title, season, day::month_of(u.today())).await?,
        "not-finished" => app.not_finished(u, shown, title, season).await?,
        "file" => app.file(u, title, season).await?,
        "saw" => {
            app.saw(u, title, 0, 0, false, None).await?;
        }
        "next" => match f.get("when") {
            "on" => {
                let at = super::title::moment(u, f.get("on"))?.unwrap_or(crate::ids::now());
                app.saw_next(u, title, season, Moment::At(at)).await?
            }
            w => {
                app.saw_next(
                    u,
                    title,
                    season,
                    Moment::When(match w {
                        "aired" => When::Aired,
                        "unknown" => When::Unknown,
                        _ => When::Now,
                    }),
                )
                .await?
            }
        },
        _ => match what.strip_prefix("drop-") {
            Some(kind @ ("completed" | "abandoned" | "movies" | "new" | "returning")) => {
                app.drop_line(u, shown, title, season, kind).await?
            }
            _ => return Err(Fail::bad("Say what to do with it.")),
        },
    }
    if !p.part {
        return Ok(p.done());
    }
    Ok(month(u, &app.month(u, shown).await?).into_response())
}

// ---- The first visit ----

async fn start(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    let linked = !app.keeps_own_history(u.id).await?;
    let body = html! {
        h1 { "Distrakt" }
        p { "Distrakt keeps track of what you're watching, month by month, and writes it up as posts for Discord." }
        section.panel.stack {
            h2 { "How a month goes" }
            ul.stack.tight {
                li { b { "New Shows and Returning" } ": what starts this month." }
                li { b { "Keepup" } ": what is still airing, one episode at a time." }
                li { b { "Cleanup" } ": what has aired in full, for you to finish." }
                li { b { "Completed and Abandoned" } ": seasons go here as you finish them or give up." }
                li { b { "Backlog" } ": what you put off for later. It stays out of your posts." }
                li { b { "Movies" } ": the films you saw. Films you mark Watching wait below them, under Intend to watch." }
            }
            p.dim { "When a month ends its lists are kept as they were, and you can always look back." }
        }
        section.panel.stack {
            h2 { "How it knows what you've seen" }
            @if linked { p { "You've linked an account, so what you watch is read from there. Nothing is ever changed there." } }
            @else {
                p { "Link your Trakt or Simkl account and Distrakt follows along by itself. It only reads, and never changes anything there. Or link nothing, and press a button here for each episode you've seen." }
                div.row { a.btn.main href="/account/links" { "Link an account" } }
            }
        }
        form method="post" action="/distrakt/start" { (csrf(&u)) button.main { "Show me this month" } }
    };
    Ok(page(&app, &u, "Distrakt", At::Distrakt, "mid stack", body))
}

async fn started(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let mut prefs = p.user.prefs.clone();
    prefs.seen.insert("distrakt".into());
    app.save_prefs(&p.user, &prefs).await?;
    Ok(Redirect::to("/distrakt").into_response())
}

// ---- Posts ----

/// Each message with its own copy button and length.
fn messages(all: &[Written], nitro: bool) -> Html {
    let limit = message_limit(nitro);
    html! {
        @for (i, w) in all.iter().enumerate() {
            section.stack {
                h2 { (w.name) }
                @for (j, text) in w.messages.iter().enumerate() {
                    @let id = format!("m{i}-{j}");
                    div.panel.stack.tight {
                        div.row {
                            button.small.main data-copy={ "#" (id) } { "Copy" @if w.messages.len() > 1 { " part " (j + 1) } }
                            span.faint { (number(length(text))) " of " (number(limit)) " characters" }
                        }
                        pre.post id=(id) { (text) }
                    }
                }
            }
        }
    }
}

async fn posts(State(app): State<Arc<App>>, u: User, Query(w): Query<Which>) -> Res<Html> {
    let nitro = match w.nitro.as_str() {
        "yes" => true,
        "no" => false,
        _ => u.prefs.nitro,
    };
    let m = app.month(&u, w.number(&u)).await?;
    let link = app.post_link(&u, m.number).await?;
    let all = app.posts(&u, &m, &u.prefs.layout.clone().unwrap_or_default(), nitro, link.as_deref())?;
    let body = html! {
        (tabs(&m, "posts"))
        div.row {
            form.row method="get" action="/distrakt/posts" {
                input type="hidden" name="month" value=(m.month);
                input type="hidden" name="nitro" value=(if nitro { "no" } else { "yes" });
                button.small.on[nitro] aria-pressed=(nitro) { "I have Nitro: " @if nitro { "on" } @else { "off" } }
            }
        }
        p.dim { "Discord takes 2,000 characters in one message, or 4,000 with Nitro. Longer posts are cut between lines." }
        div.cols { (messages(&all, nitro)) }
    };
    Ok(page_with(&app, &u, "Posts", At::Distrakt, "stack", bar(&u, &m, "/distrakt/posts"), body))
}

const PARTS: [Part; 8] =
    [Part::New, Part::Returning, Part::Cleanup, Part::Keepup, Part::Completed, Part::Abandoned, Part::Movies, Part::ToWatch];
const SORTS: [(Sort, &str, &str); 3] =
    [(Sort::Title, "title", "By title"), (Sort::Premiere, "premiere", "By first episode"), (Sort::Network, "network", "By network")];

/// Fields are named for their place: `p0`, then `p0s1.line`.
fn read_layout(p: &Posted) -> Res<Layout> {
    let f = &p.form;
    let mut layout = Layout { posts: vec![] };
    for i in 0..5 {
        if !f.has(&format!("p{i}")) {
            break;
        }
        let mut sections = vec![];
        for j in 0..20 {
            let get = |n: &str| f.get(&format!("p{i}s{j}.{n}")).to_string();
            let Some(part) = PARTS.into_iter().find(|x| x.name() == get("part")) else { break };
            let sort = SORTS.iter().find(|s| s.1 == get("sort")).map_or(Sort::Title, |s| s.0);
            sections.push((
                get("place").parse::<i64>().unwrap_or(j),
                Section {
                    part,
                    on: get("on") == "yes",
                    heading: get("heading"),
                    by_day: get("by_day"),
                    line: get("line"),
                    sort,
                    when_empty: get("empty") == "yes",
                },
            ));
        }
        sections.sort_by_key(|s| s.0);
        layout.posts.push(Post {
            name: f.get(&format!("p{i}")).chars().take(60).collect(),
            sections: sections.into_iter().map(|s| s.1).collect(),
            footer: f.get(&format!("p{i}.footer")).to_string(),
        });
    }
    layout.check().map_err(Fail::bad)?;
    Ok(layout)
}

async fn layout(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    let l = u.prefs.layout.clone().unwrap_or_default();
    let m = app.month(&u, day::month_of(u.today())).await?;
    let body = html! {
        (tabs(&m, "look"))
        details.panel {
            summary { "Share this look, or use someone else's" }
            div.stack {
                p { "This text is the whole look. Send it to a friend, or keep it as a backup." }
                textarea.code id="look" rows="4" readonly aria-label="This look as text" { (serde_json::to_string(&l).unwrap_or_default()) }
                p { button.small data-copy="#look" { "Copy" } }
                form.stack method="post" action="/distrakt/layout/import" {
                    (csrf(&u))
                    label { "Someone else's look" textarea.code name="look" rows="4" required placeholder="Paste it here" {} }
                    p.faint { "It replaces yours." }
                    p { button.small { "Use it" } }
                }
            }
        }
        details.panel {
            summary { "What you can write" }
            p { "Words in curly brackets are filled in for each show. A part in square brackets is left out when there is nothing to fill in. Everything else is written as it is, so Discord's own formatting works." }
            table.table { @for (f, what) in FIELDS { tr { td { code { "{" (f) "}" } } td { (what) } } } }
        }
        form.stack method="post" action="/distrakt/layout" hx-post="/distrakt/layout/preview" hx-trigger="load, input delay:400ms, change" hx-target="#preview" {
            (csrf(&u))
            div.row {
                button.main { "Save" }
                button name="reset" value="yes" { "Back to the usual look" }
                a.btn href="/distrakt/posts" { "Cancel" }
            }
            div.cols {
                div.stack {
                    @for (i, p) in l.posts.iter().enumerate() {
                        section.panel.stack {
                            label { "Post" input name={ "p" (i) } value=(p.name) maxlength="60" required; }
                            @for (j, s) in p.sections.iter().enumerate() { (section_form(&format!("p{i}s{j}"), j, s)) }
                            label { "Last line, when you share your calendar" input.code name={ "p" (i) ".footer" } value=(p.footer); }
                        }
                    }
                }
                div.stack.preview { h2 { "This month" } div id="preview" {} }
            }
        }
    };
    Ok(page(&app, &u, "How your posts look", At::Distrakt, "stack", body))
}

fn section_form(at: &str, place: usize, s: &Section) -> Html {
    let n = |x: &str| format!("{at}.{x}");
    html! {
        details {
            summary { (s.part.label()) @if !s.on { " " span.tag { "off" } } }
            div.stack.tight {
                input type="hidden" name=(n("part")) value=(s.part.name());
                (shell::check(&n("on"), "yes", s.on, shell::text("Include it")))
                label { "Heading" input.code name=(n("heading")) value=(s.heading); }
                label { "Each line" textarea.code name=(n("line")) rows="2" { (s.line) } }
                label { "Heading for each weekday, if you want them" input.code name=(n("by_day")) value=(s.by_day); }
                div.row {
                    label.grow { "Order" select name=(n("sort")) { @for (v, name, label) in SORTS { option value=(name) selected[v == s.sort] { (label) } } } }
                    label { "Place in the post" input type="number" name=(n("place")) value=(place) min="0" max="20"; }
                }
                (shell::check(&n("empty"), "yes", s.when_empty, shell::text("Write the heading even when there's nothing under it")))
            }
        }
    }
}

async fn preview(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let l = match read_layout(&p) {
        Ok(l) => l,
        // A half-typed pattern isn't worth a notice; the reason goes where the preview would be.
        Err(f) => return Ok(html! { p.bad { (f.message) } }),
    };
    let m = app.month(&p.user, day::month_of(p.user.today())).await?;
    let link = app.post_link(&p.user, m.number).await?;
    Ok(messages(&app.posts(&p.user, &m, &l, p.user.prefs.nitro, link.as_deref())?, p.user.prefs.nitro))
}

async fn save_layout(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.save_layout(&p.user, if p.form.has("reset") { Layout::default() } else { read_layout(&p)? }).await?;
    Ok(Redirect::to("/distrakt/posts").into_response())
}

async fn import_layout(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let l: Layout =
        serde_json::from_str(p.form.get("look").trim()).map_err(|_| Fail::bad("That isn't a whole look. Copy all of the text."))?;
    app.save_layout(&p.user, l).await?;
    Ok(Redirect::to("/distrakt/layout").into_response())
}

async fn settings(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    app.watch_proxy();
    let logos = app.logos().await?;
    let mut networks = app.own_networks(u.id).await?;
    networks.extend(u.prefs.emoji.keys().filter(|k| !networks.contains(k)).cloned().collect::<Vec<_>>());
    networks.sort_by_key(|n| n.to_lowercase());
    let links: Vec<_> = app.links(u.id).await?.into_iter().filter(|l| l.linked && l.service != crate::links::Service::Tmdb).collect();
    let m = app.month(&u, day::month_of(u.today())).await?;
    let body = html! {
        (tabs(&m, "settings"))
        section.panel.stack {
            h2 { "Where your viewing comes from" }
            @if links.is_empty() { p { "Nothing is linked, so you mark what you've seen here." } }
            ul.lines { @for l in &links {
                li {
                    span class=(if l.broken { "dot none" } else { "dot all" }) {}
                    span.grow { b { (l.service.label()) } " " span.dim { (l.name) } br; span.faint { @if l.broken { "Refuses your login. Link it again." } @else if l.read > 0 { "Last read " (super::account::when(&u, l.read)) } @else { "Not read yet" } } }
                }
            } }
            div.row { a.btn href="/account/links?from=distrakt" { "Linked accounts" } a.btn href="/account/data?from=distrakt" { "Back up or restore" } }
        }
        form.stack method="post" action="/distrakt/settings" {
            (csrf(&u))
            section.panel.stack {
                h2 { "Emoji" }
                p.dim { "Write an emoji the way you type it in Discord, such as :tv: or one from your own server. The arrow saves a network's logo as a square picture that Discord takes as an emoji." }
                label { "For networks without one of their own" input.short name="default" value=(u.prefs.default_emoji) maxlength="80"; }
                div.emojis { @for n in &networks {
                    @let logo = logos.get(n).and_then(|l| app.logo(l));
                    div.row {
                        span.net { @if let Some(l) = &logo { img.logo.light[l.light] src=(l.address) alt="" loading="lazy" width="26" height="26"; } }
                        label.grow { (n) input name={ "e:" (n) } value=(u.prefs.emoji.get(n).map_or("", |e| e)) placeholder=(u.prefs.emoji_for(n)) maxlength="80"; }
                        @if logo.is_some() { a.btn.small.plain href={ "/distrakt/emoji?network=" (crate::auth::encode(n)) } download title={ "Save the logo of " (n) } aria-label={ "Save the logo of " (n) } { "⬇" } }
                    }
                } }
                (shell::check("nitro", "yes", u.prefs.nitro, shell::text("I have Discord Nitro, so messages can be 4,000 characters long")))
            }
            p { button.main { "Save" } }
        }
    };
    Ok(page_with(&app, &u, "Distrakt settings", At::Distrakt, "mid stack", Bar::titled("Settings"), body))
}

async fn save_settings(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let mut prefs = p.user.prefs.clone();
    prefs.nitro = p.form.has("nitro");
    prefs.set_emoji(Some(p.form.get("default")), p.form.0.iter().filter_map(|(n, v)| Some((n.strip_prefix("e:")?, v.as_str()))));
    app.save_prefs(&p.user, &prefs).await?;
    Ok(p.done())
}
