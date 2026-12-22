//! Distrakt: the monthly tracker and the posts made from it.

use super::{
    calendar::{number, poster},
    shell::{self, At, act, csrf, page},
};
use crate::{
    App,
    auth::{Posted, User},
    distrakt::{Line, Month, Written},
    error::{Fail, Res},
};
use axum::{
    Router,
    extract::{Query, State},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::{
    day,
    post::{FIELDS, Layout, Post, Section, Sort, length},
    season::Part,
};
use maud::{Html, html};
use serde::Deserialize;
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/distrakt", get(show))
        .route("/distrakt/do", post(change))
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
    let own = app.keeps_own_history(u.id).await?;
    Ok(page(&app, &u, &format!("Distrakt, {}", m.name), At::Distrakt, "", html! { div id="month" { (month(&u, &m, own)) } })
        .into_response())
}

fn heading(u: &User, m: &Month, posts: bool) -> Html {
    let at = |n: i64| format!("/distrakt{}?month={}", if posts { "/posts" } else { "" }, day::month_name(n));
    html! {
        div.row.moves {
            a.btn href=(at(m.number - 1)) rel="prev" aria-label="Previous month" { "‹" }
            h1 { (m.name) }
            a.btn href=(at(m.number + 1)) rel="next" aria-label="Next month" { "›" }
            @if !m.current { a.btn.small href=(at(day::month_of(u.today()))) { "This month" } }
            span.grow {}
            a.btn.small.on[!posts] href={ "/distrakt?month=" (m.month) } { "List" }
            a.btn.small.on[posts] href={ "/distrakt/posts?month=" (m.month) } { "Posts" }
            a.btn.small href="/distrakt/settings" { "Settings" }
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

fn month(u: &User, m: &Month, own: bool) -> Html {
    let wide = |p: Part| !m.lines(p).is_empty();
    html! {
        (heading(u, m, false))
        @if m.reading {
            p.panel { "Your watch history is being read for the first time. That takes a minute or two for a long one. Reload the page to see how it's going; nothing is decided until it's done." }
        }
        @if !m.questions.is_empty() {
            section.panel.stack {
                h2 { "You watched something that isn't on your list" }
                ul.lines {
                    @for q in &m.questions {
                        li {
                            (poster(q.line.poster.as_deref(), &q.line.name))
                            span.grow { (name(&q.line)) br; span.dim { @if q.again { "Finished before. Are you watching it again?" } @else { (q.line.watched) " of " (q.line.total) " seen" } } }
                            (button(u, m, &q.line, if q.again { "again" } else { "track" }, "small main", if q.again { "Watching again" } else { "Add to my list" }))
                            (button(u, m, &q.line, "later", "small", "Not this month"))
                            (button(u, m, &q.line, "drop", "small", "No"))
                        }
                    }
                }
            }
        }
        @if !m.returning.is_empty() {
            section.panel.stack {
                div.row.between { h2 { "Back with a new season" } (act(u, "/distrakt/do", &[("do", "track-all"), ("month", &m.month)], "small", "Add all")) }
                ul.lines {
                    @for l in &m.returning {
                        li {
                            (poster(l.poster.as_deref(), &l.name))
                            span.grow { (name(l)) br; span.dim { "Starts " (l.first.map_or("soon".into(), words)) } }
                            (button(u, m, l, "track", "small main", "Add"))
                            (button(u, m, l, "later", "small", "Not this month"))
                            (button(u, m, l, "drop", "small", "No"))
                        }
                    }
                }
            }
        }
        @if m.groups.iter().all(|g| g.lines.is_empty()) && m.later.is_empty() && !m.reading {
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
        div.cols {
            @for g in m.groups.iter().filter(|g| wide(g.part)) {
                section.panel.stack.tight {
                    h2 { (g.part.label()) " " span.faint { (number(g.lines.len())) } }
                    ul.lines { @for l in &g.lines { (line(u, m, g.part, l, own)) } }
                }
            }
            @if !m.later.is_empty() {
                section.panel.stack.tight {
                    h2 { "Starting later " span.faint { (number(m.later.len())) } }
                    ul.lines { @for l in &m.later { (line(u, m, if l.season == 1 { Part::New } else { Part::Returning }, l, own)) } }
                }
            }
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
    html! { a.name href=(to) hx-get=(to) hx-target="#panel" hx-swap="innerHTML" { (l.name) } " " span.dim { (l.code()) @if l.season == 0 { @if let Some(y) = l.year { "(" (y) ")" } } } }
}

fn line(u: &User, m: &Month, part: Part, l: &Line, own: bool) -> Html {
    let film = l.season == 0;
    let running = matches!(part, Part::Cleanup | Part::Keepup);
    let when = match (part, l.first, l.next) {
        (Part::New | Part::Returning, Some(d), _) => Some(format!("Starts {}", words(d))),
        (Part::Keepup, _, Some(n)) if n.day > u.today() => Some(format!("Caught up. Next {}", words(n.day))),
        (Part::Keepup, _, Some(n)) => Some(format!("Next is E{:02}, from {}", n.number, words(n.day))),
        _ => None,
    };
    html! {
        li {
            (poster(l.poster.as_deref(), &l.name))
            span.grow {
                (name(l)) @if l.again { " " span.tag { "again" } }
                @if !film {
                    br;
                    span.row.count {
                        @if l.total > 0 && !matches!(part, Part::Completed) { progress max=(l.total) value=(l.watched) {} }
                        span.dim { (l.watched) "/" (l.total) @if let Some(w) = &when { " · " (w) } }
                        @if let Some(x) = &l.logo { img.logo src=(x) alt=(l.network) title=(l.network) loading="lazy" height="16"; }
                    }
                }
                @if let Some(why) = &l.unfiled { br; span.faint { (why) } }
            }
            @if running && own && let Some(n) = l.next.filter(|n| n.day <= u.today()) { (button(u, m, l, "next", "small", &format!("Saw E{:02}", n.number))) }
            details.menu {
                summary.btn.small.plain aria-label={ "More for " (l.name) } { "⋯" }
                div {
                    @match part {
                        Part::Completed => { (button(u, m, l, "again", "", "Watch it again")) (button(u, m, l, "drop-completed", "", "Remove from this month")) }
                        Part::Abandoned => { (button(u, m, l, "resume", "", "Carry on with it")) (button(u, m, l, "drop-abandoned", "", "Remove from this month")) }
                        Part::Movies => (button(u, m, l, "drop-movies", "", "Remove from this month")),
                        Part::ToWatch => { @if own { (button(u, m, l, "saw", "", "I've seen it")) } (button(u, m, l, "unwatch", "", "Take off my list")) }
                        Part::New | Part::Returning if !m.current && m.number < day::month_of(u.today()) => (button(u, m, l, if part == Part::New { "drop-new" } else { "drop-returning" }, "", "Remove from this month")),
                        _ => {
                            @if l.unfiled.is_some() { (button(u, m, l, "file", "", "File it in that month")) }
                            (button(u, m, l, "abandon", "", "Give up on it"))
                            (button(u, m, l, "drop", "", "Take off my list"))
                        }
                    }
                }
            }
        }
    }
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
        "resume" => app.resume(u, shown, title, season).await?,
        "file" => app.file(u, title, season).await?,
        "saw" => {
            app.saw(u, title, 0, 0, false, None).await?;
        }
        "next" => app.saw_next(u, title, season).await?,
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
    let (m, own) = (app.month(u, shown).await?, app.keeps_own_history(u.id).await?);
    Ok(month(u, &m, own).into_response())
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
                li { b { "Movies" } ": the films you saw. Films you mark Watching wait under Intend to watch." }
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
    let limit = if nitro { 4_000 } else { 2_000 };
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
    let link = app.post_link(&u).await?;
    let all = app.posts(&u, &m, &u.prefs.layout.clone().unwrap_or_default(), nitro, link.as_deref())?;
    let body = html! {
        (heading(&u, &m, true))
        div.row {
            form.row method="get" action="/distrakt/posts" {
                input type="hidden" name="month" value=(m.month);
                input type="hidden" name="nitro" value=(if nitro { "no" } else { "yes" });
                button.small.on[nitro] aria-pressed=(nitro) { "I have Nitro: " @if nitro { "on" } @else { "off" } }
            }
            a.btn.small href="/distrakt/layout" { "Change how posts look" }
        }
        p.dim { "Discord takes 2,000 characters in one message, or 4,000 with Nitro. Longer posts are cut between lines." }
        div.cols { (messages(&all, nitro)) }
    };
    Ok(page(&app, &u, "Posts", At::Distrakt, "stack", body))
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
    let body = html! {
        h1 { "How your posts look" }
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
    let link = app.post_link(&p.user).await?;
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
    let body = html! {
        h1 { "Distrakt settings" }
        section.panel.stack { h2 { "Where your viewing comes from" } div.row { a.btn href="/account/links" { "Linked accounts" } a.btn href="/distrakt/layout" { "How posts look" } a.btn href="/account/data" { "Back up or restore" } } }
        form.stack method="post" action="/distrakt/settings" {
            (csrf(&u))
            section.panel.stack {
                h2 { "Posts" }
                (shell::check("nitro", "yes", u.prefs.nitro, shell::text("I have Discord Nitro, so messages can be 4,000 characters long")))
                label { "Emoji for networks without one of their own" input.short name="default" value=(u.prefs.default_emoji) maxlength="80"; }
                p.faint { "Write an emoji the way you type it in Discord, such as :tv: or one from your own server. To make one, press a network's logo: it opens in the size Discord asks for, ready to save." }
                div.emoji { @for n in &networks {
                    @let logo = logos.get(n).and_then(|l| Some((app.logo(l)?, app.emoji_picture(l)?)));
                    label { span { (n) @if let Some((small, large)) = &logo { " " a href=(large) target="_blank" rel="noreferrer" { img.logo src=(small) alt={ "Logo of " (n) } loading="lazy" height="16"; } } } input name={ "e:" (n) } value=(u.prefs.emoji.get(n).map_or("", |e| e)) maxlength="80"; }
                } }
            }
            p { button.main { "Save" } }
        }
    };
    Ok(page(&app, &u, "Distrakt settings", At::Distrakt, "mid stack", body))
}

async fn save_settings(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let mut prefs = p.user.prefs.clone();
    prefs.nitro = p.form.has("nitro");
    prefs.set_emoji(Some(p.form.get("default")), p.form.0.iter().filter_map(|(n, v)| Some((n.strip_prefix("e:")?, v.as_str()))));
    app.save_prefs(&p.user, &prefs).await?;
    Ok(p.done())
}
