//! The Ranker: boards of tiers, and the questions that help to fill them.

use super::{
    account::when,
    calendar::{genre_words, poster, words},
    filters::{Sends, asked, fact, stay},
    shell::{self, At, Bar, ask, csrf, page, page_with},
    title,
};
use crate::{
    App, OwnColours,
    auth::{Fields, Posted, User, encode, upload},
    drawing::{Look, dark},
    error::{Fail, Res},
    links::Service,
    names,
    ranker::{Backup, Board, Item, List, Question, Removed, Rules, Turn, colour_of},
};
use axum::{
    Extension, Router,
    extract::{Multipart, Path, RawQuery, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::{
    day,
    place::{Answer, Range},
    text::number,
};
use maud::{Html, html};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/ranker", get(boards).post(make))
        .route("/ranker/start", get(start).post(started))
        .route("/ranker/restore", post(restore))
        .route("/ranker/backup.json", get(backup_all))
        .route("/ranker/{id}", get(show))
        .route("/ranker/{id}/do", post(change))
        .route("/ranker/{id}/sort", post(sort))
        .route("/ranker/{id}/tier/{tier}", get(one_tier))
        .route("/ranker/{id}/tier/{tier}/arrange", get(arrange).post(arranged))
        .route("/ranker/{id}/seasons", get(seasons))
        .route("/ranker/{id}/add", get(add).post(added))
        .route("/ranker/{id}/help", get(help).post(answer))
        .route("/ranker/{id}/ratings", get(ratings).post(seeded))
        .route("/ranker/{id}/share", get(share))
        .route("/ranker/{id}/picture", get(picture))
        .route("/ranker/{id}/ranking.md", get(markdown))
        .route("/ranker/{id}/backup.json", get(backup))
}

/// What part of a board is being looked at, as written in the page's address.
#[derive(Default)]
struct View {
    list: i64,
    rules: Rules,
    small: bool,
    /// What is open beside it.
    side: Side,
    raw: Fields,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Side {
    #[default]
    Nothing,
    Lists,
    History,
    Settings,
}

impl Side {
    const ALL: [(Side, &str, &str, &str); 3] = [
        (Side::Lists, "lists", "Lists", "🗂️"),
        (Side::History, "history", "History", "🕘"),
        (Side::Settings, "settings", "Settings", "⚙️"),
    ];
}

impl View {
    fn parse(raw: Option<String>) -> Self {
        let raw = raw.unwrap_or_default();
        let raw = Fields(url::form_urlencoded::parse(raw.as_bytes()).into_owned().take(500).collect());
        let list = raw.get("list").parse().unwrap_or(0);
        let side = Side::ALL.iter().find(|s| s.1 == raw.get("side")).map_or(Side::Nothing, |s| s.0);
        Self { list, rules: rules(&raw).unwrap_or_default(), small: raw.get("size") == "small", side, raw }
    }

    /// The same view with another list, or something else open beside it.
    fn with(&self, list: i64, side: Side) -> Self {
        Self { list, rules: self.rules.clone(), small: self.small, side, raw: Fields::default() }
    }

    fn at(&self, board: i64) -> String {
        format!("/ranker/{board}?{}", self.write())
    }

    /// The same view in an address.
    fn write(&self) -> String {
        let r = &self.rules;
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("list", &self.list.to_string());
        let kind = r.movie.map_or("", |m| if m { "films" } else { "shows" });
        let (from, to) = (r.from_year.map_or(String::new(), |y| y.to_string()), r.to_year.map_or(String::new(), |y| y.to_string()));
        let size = if self.small { "small" } else { "" };
        let side = Side::ALL.iter().find(|s| s.0 == self.side).map_or("", |s| s.1);
        for (k, v) in
            [("kind", kind), ("genre", &r.genre), ("from", &from), ("to", &to), ("words", &r.words), ("size", size), ("side", side)]
        {
            if !v.is_empty() {
                q.append_pair(k, v);
            }
        }
        q.finish()
    }

    /// What the pool shows: what the list wants, narrowed by what was searched for.
    fn pool<'a>(&self, b: &'a Board, l: &List) -> Vec<&'a Item> {
        self.rules.pick(l.rules.pick(&b.pool))
    }
}

fn rules(f: &Fields) -> Res<Rules> {
    let told = asked(&f.0)?.pairs();
    let list = |n: &str| told.iter().find(|p| p.0 == n).map_or(String::new(), |p| p.1.clone());
    let year = |n: &str| f.get(n).parse().ok().filter(|y| (1800..3000).contains(y));
    Ok(Rules {
        movie: match f.get("kind") {
            "films" => Some(true),
            "shows" => Some(false),
            _ => None,
        },
        genre: list("genre"),
        language: list("language"),
        country: list("country"),
        network: list("network"),
        from_year: year("from"),
        to_year: year("to"),
        words: f.get("words").chars().take(100).collect(),
    })
}

/// `title:season`, the way tiles are named.
fn item_id(s: &str) -> Res<(i64, i64)> {
    s.split_once(':').and_then(|(t, n)| Some((t.parse().ok()?, n.parse().ok()?))).ok_or_else(|| Fail::bad("Choose a title first."))
}

fn hex(s: &str) -> String {
    let (r, g, b) = colour_of(s);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Pages where tiers show the colours people gave them.
fn coloured(body: Html) -> Response {
    (Extension(OwnColours), body).into_response()
}

fn count(n: usize, one: &str) -> String {
    format!("{} {one}{}", number(n), if n == 1 { "" } else { "s" })
}

// ---- Boards ----

async fn boards(State(app): State<Arc<App>>, u: User) -> Res<Response> {
    let all = app.boards(&u).await?;
    if all.is_empty() && !u.prefs.seen.contains("ranker") {
        return Ok(Redirect::to("/ranker/start").into_response());
    }
    let body = html! {
        div.row.between { h1 { "My rankings" } a.btn.main href="/ranker/start" { "New ranking" } }
        @if all.is_empty() { div.panel.empty { p { "No rankings yet." } } }
        @else {
            ul.lines.panel { @for b in &all {
                li {
                    a.grow href={ "/ranker/" (b.id) } { b { (b.name) } } span.faint { (count(b.titles as usize, "title")) }
                    a.btn.small href={ "/ranker/" (b.id) "?side=settings" } { "Settings" }
                }
            } }
        }
        @if !all.is_empty() { p { a.btn.small href="/ranker/backup.json" { "Save all of them to a file" } } }
        details.panel {
            summary { "Start from a saved file" }
            form.stack method="post" action="/ranker/restore" enctype="multipart/form-data" {
                (csrf(&u))
                label { "A board, or all your boards, saved before" input type="file" name="file" accept="application/json,.json" required; }
                p { button { "Read it" } }
            }
        }
    };
    Ok(page(&app, &u, "Ranker", At::Ranker, "mid stack", body).into_response())
}

async fn make(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let id = app.make_board(&p.user, p.form.get("name"), true).await?;
    Ok(Redirect::to(&format!("/ranker/{id}")).into_response())
}

async fn start(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    // Someone's first visit starts here, with nothing to go back to.
    let more = !app.boards(&u).await?.is_empty();
    let body = html! {
        @if more { p { a href="/ranker" { "‹ My rankings" } } }
        h1 { "Start a ranking" }
        p { "Put what you've watched in order, in tiers from best to worst. Titles wait in a pool until you place them: drag them, pick a tier, or answer a few \"which was better?\" questions and let Distrakkl find the spot." }
        form.panel.stack method="post" action="/ranker/start" {
            (csrf(&u))
            label { "What do you want to call it?" input name="name" value="My ranking" maxlength="80" required; }
            fieldset.stack {
                legend { "What are you ranking?" }
                label.check { input type="radio" name="what" value="shows" checked; span { "Shows" } }
                label.check { input type="radio" name="what" value="seasons"; span { "Seasons of shows, each on its own" } }
                label.check { input type="radio" name="what" value="films"; span { "Films" } }
            }
            fieldset.stack {
                legend { "What goes in the pool?" }
                label.check { input type="radio" name="from" value="finished" checked; span { "Everything I've finished" } }
                label.check { input type="radio" name="from" value="seen"; span { "Everything I've watched any of" } }
                label.check { input type="radio" name="from" value="nothing"; span { "Nothing yet. I'll add titles myself" } }
                label { "Only what I last watched in this year (leave empty for all)" input.short type="number" name="year" min="1950" max="2100"; }
            }
            p { button.main { "Make it" } }
        }
        p.faint { "You can mix all three on one board later, and add more lists with their own tiers." }
    };
    app.finish_intro(&u, "ranker").await?;
    Ok(page(&app, &u, "Start a ranking", At::Ranker, "narrow stack", body))
}

async fn started(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    let from = f.get("from");
    let wanted: Vec<(i64, i64)> = match from {
        "finished" | "seen" => {
            let mut seen = app.seen_titles(u, f.get("what"), f.get("year").parse().ok(), from == "finished").await?;
            seen.sort_by_key(|s| -s.last_seen);
            seen.iter().take(crate::ranker::MOST).map(|s| (s.item.title, s.item.season)).collect()
        }
        _ => vec![],
    };
    let id = app.make_board(u, f.get("name"), true).await?;
    if !wanted.is_empty() {
        let b = app.board(u, id).await?;
        app.add_items(u, &b, &wanted).await?;
    }
    Ok(Redirect::to(&format!("/ranker/{id}{}", if from == "nothing" { "/add" } else { "" })).into_response())
}

/// One board, or all of them together.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum Saved {
    One(Box<Backup>),
    All(Vec<Backup>),
}

async fn restore(State(app): State<Arc<App>>, u: User, headers: HeaderMap, form: Multipart) -> Res<Response> {
    let (_, body) = upload(&app, &headers, &u, form).await?;
    let file: Saved = serde_json::from_slice(&body).map_err(|_| Fail::bad("That isn't a board saved by Distrakkl."))?;
    let file = match file {
        Saved::One(b) => *b,
        Saved::All(all) => {
            for b in &all {
                app.restore(&u, b).await?;
            }
            return Ok(Redirect::to("/ranker").into_response());
        }
    };
    let (id, lost) = app.restore(&u, &file).await?;
    if lost == 0 {
        return Ok(Redirect::to(&format!("/ranker/{id}")).into_response());
    }
    let body = html! {
        h1 { (file.name) }
        p { "The board is back, without " (count(lost, "title")) " that this copy of Distrakkl hasn't heard of yet. Search for them and add them by hand." }
        p { a.btn.main href={ "/ranker/" (id) } { "Open it" } }
    };
    Ok(page(&app, &u, "Board restored", At::Ranker, "narrow stack", body).into_response())
}

// ---- One board ----

async fn show(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Response> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let v = View::parse(raw);
    let list = b.list(v.list).map_or(0, |l| l.id);
    let acts = html! {
        a.pill href={ "/ranker/" (id) "/share?list=" (list) } { (shell::label("🔗", "Share")) }
        @for (side, _, label, emoji) in Side::ALL {
            @let open = v.side == side;
            (stay(&v.with(list, if open { Side::Nothing } else { side }).at(id), shell::label(emoji, label), if open { "pill on" } else { "pill" }))
        }
    };
    let bar =
        Bar { side: beside(&app, &u, &b, &v).await?, acts, lead: html! { a.here href="/ranker" { "‹ My rankings" } }, ..Bar::default() };
    Ok(coloured(page_with(&app, &u, &b.name, At::Ranker, "", bar, board(&app, &u, &b, &v, &[]))))
}

fn tile(app: &App, board: i64, view: &str, i: &Item, chosen: bool) -> Html {
    let name = i.dated();
    html! {
        label.tile data-id={ (i.title) ":" (i.season) } title=(name) {
            input.sr type="checkbox" name="item" form="place" value={ (i.title) ":" (i.season) } aria-label=(name) checked[chosen];
            (poster(app.poster(&i.poster, 116).as_deref(), &i.name))
            @if !i.movie {
                @let to = format!("/ranker/{board}/seasons?{view}&item={}:{}", i.title, i.season);
                a.part href=(to) hx-get=(to) hx-target="#offer" title="Rank another season" { @if i.season > 0 { "S" (i.season) } @else { "All" } }
            }
        }
    }
}

/// A board, which is also what comes back after something on it changed.
fn board(app: &App, u: &User, b: &Board, v: &View, chosen: &[(i64, i64)]) -> Html {
    let Some(l) = b.list(v.list) else { return html! { p { "This board has no list." } } };
    let v = v.with(l.id, v.side);
    let (view, pool) = (v.write(), v.pool(b, l));
    let (to, sort) = (format!("/ranker/{}/do?{view}", b.id), format!("/ranker/{}/sort", b.id));
    let on = |i: &Item| chosen.contains(&(i.title, i.season));
    let resized = View { small: !v.small, ..v.with(l.id, v.side) }.write();
    let one = |what: &str, class: &str, sure: Option<String>, label: &str| {
        html! {
            form method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" hx-confirm=[sure] {
                (csrf(u))
                input type="hidden" name="version" value=(b.version);
                button class={ "small " (class) } name="do" value=(what) { (label) }
            }
        }
    };
    let years: BTreeSet<i64> = b.pool.iter().filter_map(|i| i.year).collect();
    html! {
        div id="board" data-version=(b.version) .small[v.small] {
            div.row.moves {
                h1 { (b.name) }
                @if b.lists.len() > 1 { nav.row aria-label="Lists" { @for x in &b.lists { (stay(&v.with(x.id, v.side).at(b.id), html! { (x.name) " " span.faint { (x.ranked().len()) } }, if x.id == l.id { "btn small on" } else { "btn small" })) } } }
                span.grow {}
                @if !pool.is_empty() { a.btn.small.main href={ "/ranker/" (b.id) "/help?" (view) } { "Help me rank" } }
            }
            form.placing id="place" method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" {
                (csrf(u))
                input type="hidden" name="version" value=(b.version);
                div.row.centre { span.dim { b data-picked {} " Put in" } @for t in &l.tiers {
                    @let (r, g, bl) = colour_of(&t.colour);
                    button.small.colour.light[dark(r, g, bl)] name="to" value=(t.id) style={ "background:" (hex(&t.colour)) } { (t.name) }
                } }
                button.small.single name="do" value="details" { "Details" }
                button.small.single name="do" value="earlier" title="One place better" { "‹ Better" }
                button.small.single name="do" value="later" title="One place worse" { "Worse ›" }
                button.small.single name="do" value="ask" { "Help me rank it" }
                button.small name="do" value="pool" { "Back to the pool" }
                button.small.risky name="do" value="remove" { "Take off" }
                button.small type="reset" title="Esc" { "Clear" }
            }
            div.board {
                div {
                    div data-sort="tiers" data-url=(sort) data-handle="header" {
                        @for t in &l.tiers {
                            @let (r, g, bl) = colour_of(&t.colour);
                            section.tier data-id=(t.id) {
                                header.light[dark(r, g, bl)] style={ "background:" (hex(&t.colour)) } {
                                    div { span { (t.name) } a href={ "/ranker/" (b.id) "/tier/" (t.id) "?" (view) } hx-get={ "/ranker/" (b.id) "/tier/" (t.id) "?" (view) } hx-target="#panel" aria-label={ "Change the tier " (t.name) } { "Edit" }
                                        @if t.items.len() > 1 { a href={ "/ranker/" (b.id) "/tier/" (t.id) "/arrange?" (view) } title="Put this tier in order by answering which is better" aria-label={ "Rank the titles in " (t.name) } { "Rank" } }
                                    }
                                }
                                div.tiles data-sort=(t.id) data-group="tiles" data-url=(sort) { @for i in &t.items { (tile(app, b.id, &view, i, on(i))) } }
                            }
                        }
                    }
                    form.row method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" {
                        (csrf(u))
                        input type="hidden" name="version" value=(b.version);
                        input.short name="name" maxlength="80" placeholder="New tier" aria-label="Name of a new tier" required;
                        button.small name="do" value="add-tier" { "Add a tier" }
                    }
                    div.row {
                        @if l.lacks().next().is_some() {
                            form method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" { (csrf(u)) input type="hidden" name="version" value=(b.version); button.small name="do" value="usual-tiers" { "Add the tiers S to F" } }
                        }
                        a.btn.small href={ "/ranker/" (b.id) "/ratings?list=" (l.id) } { "Fill from my ratings" }
                        a.btn.small href={ "/ranker/" (b.id) "?" (resized) } { @if v.small { "Bigger posters" } @else { "Smaller posters" } }
                    }
                }
                aside.panel.pool {
                    div.row.between {
                        h2 { "Still to rank " span.dim { span data-left { (number(pool.len())) } @if pool.len() < b.pool.len() { " of " (number(b.pool.len())) } } }
                        @if !pool.is_empty() { div.row {
                            (one("choose", "", None, "Pick all"))
                            (one("empty", "risky", Some(format!("Take {} off this board? They can be put back for 30 days, under History.", count(pool.len(), "title"))), "Empty"))
                        } }
                    }
                    p.faint.tip { "Click a poster to pick it, Ctrl+click for more, and Shift+click for everything in between. Dragging one takes the others along." }
                    // Stays as it is when the board around it is drawn again.
                    details.adder id="adder" hx-preserve {
                        summary { "➕ Add titles" }
                        (finder(b.id, u, "", "shows", None, false))
                        div id="found" {}
                        noscript { a.btn.small href={ "/ranker/" (b.id) "/add" } { "Add titles" } }
                    }
                    form.stack.tight method="get" action={ "/ranker/" (b.id) } hx-get={ "/ranker/" (b.id) } hx-trigger="change, submit" hx-target="#board" hx-select="#board" hx-select-oob="#top" hx-swap="outerHTML" hx-push-url="true" {
                        input type="hidden" name="list" value=(l.id);
                        @if v.small { input type="hidden" name="size" value="small"; }
                        @for (_, name, ..) in Side::ALL.iter().filter(|s| s.0 == v.side) { input type="hidden" name="side" value=(name); }
                        input type="search" name="words" value=(v.rules.words) placeholder="Find in the pool" aria-label="Find in the pool" maxlength="100";
                        div.row.halves {
                            select name="kind" aria-label="Shows or films" {
                                option value="" { "Shows and films" }
                                option value="shows" selected[v.rules.movie == Some(false)] { "Shows" }
                                option value="films" selected[v.rules.movie == Some(true)] { "Films" }
                            }
                            select name="genre" aria-label="Genre" {
                                option value="" { "Any genre" }
                                @for (g, label) in genre_words() { option value=(g) selected[g == v.rules.genre] { (label) } }
                            }
                            select name="from" aria-label="From year" { option value="" { "From" } @for y in years.iter().rev() { option selected[v.rules.from_year == Some(*y)] { (y) } } }
                            select name="to" aria-label="To year" { option value="" { "To" } @for y in years.iter().rev() { option selected[v.rules.to_year == Some(*y)] { (y) } } }
                        }
                        noscript { button.small { "Show" } }
                    }
                    div.tiles data-sort="pool" data-group="tiles" data-url=(sort) { @for i in &pool { (tile(app, b.id, &view, i, on(i))) } }
                    @if pool.is_empty() { p.dim { @if b.pool.is_empty() { "Everything here has a place." } @else { "Nothing left that fits this list and these filters." } } }
                }
            }
        }
    }
}

/// The board as a form's page showed it.
async fn same(app: &App, u: &User, id: i64, f: &Fields) -> Res<Board> {
    let b = app.board(u, id).await?;
    if f.number("version")? == b.version { Ok(b) } else { Err(Fail::stale()) }
}

/// Dragging. The page shows the result already, so it's only told which version that made.
async fn sort(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    let b = same(&app, u, id, f).await?;
    let at = f.number("position")?.max(0) as usize;
    let version = match f.get("to") {
        "tiers" => app.move_tier(u, &b, f.number("id")?, at).await?,
        "lists" => app.move_list(u, &b, f.number("id")?, at).await?,
        to => {
            let which = f.get("id").split(' ').map(item_id).collect::<Res<Vec<_>>>()?;
            let tier = if to == "pool" { None } else { Some(f.number("to")?) };
            app.place_all(u, &b, &which, tier, Some(at)).await?
        }
    };
    Ok(([("hx-trigger", format!("{{\"version\":{version}}}"))], ()).into_response())
}

async fn change(State(app): State<Arc<App>>, Path(id): Path<i64>, RawQuery(raw): RawQuery, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    let b = same(&app, u, id, f).await?;
    let mut v = View::parse(raw);
    let (tier, list) = (|| f.number("tier"), || f.number("list"));
    let item = || item_id(f.get("item"));
    let picked = || -> Res<Vec<(i64, i64)>> {
        let all = f.all("item").map(item_id).collect::<Res<Vec<_>>>()?;
        if all.is_empty() { Err(Fail::bad("Choose a title first.")) } else { Ok(all) }
    };
    // Moves one place within what's ranked, on to the next tier at the edge of one.
    let nudge = |up: bool| -> Res<(i64, i64, i64, usize)> {
        let (t, s) = item()?;
        let l = b
            .lists
            .iter()
            .find(|l| l.ranked().iter().any(|i| (i.title, i.season) == (t, s)))
            .ok_or_else(|| Fail::bad("It isn't ranked yet. Pick a tier for it."))?;
        let n = l.tiers.iter().position(|x| x.items.iter().any(|i| (i.title, i.season) == (t, s))).unwrap_or(0);
        let at = l.tiers[n].items.iter().position(|i| (i.title, i.season) == (t, s)).unwrap_or(0);
        Ok(match up {
            true if at > 0 => (t, s, l.tiers[n].id, at - 1),
            true if n > 0 => (t, s, l.tiers[n - 1].id, usize::MAX),
            false if at + 1 < l.tiers[n].items.len() => (t, s, l.tiers[n].id, at + 1),
            false if n + 1 < l.tiers.len() => (t, s, l.tiers[n + 1].id, 0),
            _ => (t, s, l.tiers[n].id, at),
        })
    };
    let mut chosen = vec![];
    match f.get("do") {
        // A button of a tier says only where to.
        "" => {
            app.place_all(u, &b, &picked()?, Some(f.number("to")?), None).await?;
        }
        what @ ("earlier" | "later") => {
            let (t, s, tier, at) = nudge(what == "earlier")?;
            app.place(u, &b, t, s, Some(tier), Some(at)).await?;
            chosen.push((t, s));
        }
        "pool" => {
            app.place_all(u, &b, &picked()?, None, None).await?;
        }
        "remove" => {
            app.remove_items(u, &b, &picked()?).await?;
        }
        "choose" => {
            let l = b.list(v.list).ok_or_else(|| Fail::missing("list"))?;
            chosen = v.pool(&b, l).iter().map(|i| (i.title, i.season)).collect();
        }
        "empty" => {
            let l = b.list(v.list).ok_or_else(|| Fail::missing("list"))?;
            let all: Vec<_> = v.pool(&b, l).iter().map(|i| (i.title, i.season)).collect();
            app.remove_items(u, &b, &all).await?;
        }
        "usual-tiers" => {
            let l = b.list(v.list).ok_or_else(|| Fail::missing("list"))?;
            app.add_usual_tiers(u, &b, l.id).await?;
        }
        "restore-tier" => {
            app.restore_tier(u, &b, tier()?).await?;
        }
        "as" => {
            let (t, s) = item()?;
            app.rank_as(u, &b, t, s, f.number("season")?).await?;
        }
        "collection" => {
            let all: Vec<_> = app.collection(item()?.0).await?.into_iter().map(|t| (t, 0)).collect();
            if app.add_items(u, &b, &all).await? == 0 {
                return Err(Fail::bad("All of its collection is on this board already."));
            }
        }
        "restore" => {
            let (t, s) = item()?;
            app.restore_item(u, &b, t, s).await?;
        }
        "restore-all" => {
            let at = f.number("at")?;
            let all: Vec<_> =
                app.removed_items(u, id).await?.iter().filter(|r| r.at == at).map(|r| (r.item.title, r.item.season)).collect();
            app.restore_items(u, &b, &all).await?;
        }
        "details" => {
            let (t, s) = item()?;
            if !p.part {
                return Ok(Redirect::to(&format!("/title/{t}")).into_response());
            }
            let d = app.details(u, t).await?;
            let d = html! { (about(u, &b, &d, s)) (title::panel(u, &d, true, true, (s > 0).then_some(s))) };
            return Ok(([("hx-retarget", "#panel"), ("hx-reswap", "innerHTML")], d).into_response());
        }
        "ask" => {
            let to = format!("/ranker/{id}/help?{}&item={}", v.write(), encode(f.get("item")));
            return Ok(if p.part { ([("hx-redirect", to)], ()).into_response() } else { Redirect::to(&to).into_response() });
        }
        "add-tier" => {
            app.add_tier(u, &b, if v.list > 0 { v.list } else { b.lists.first().map_or(0, |l| l.id) }, f.get("name")).await?;
        }
        "save-tier" => {
            app.save_tier(u, &b, tier()?, f.get("name"), f.get("colour")).await?;
        }
        "remove-tier" => {
            app.remove_tier(u, &b, tier()?).await?;
        }
        "move-tier" => {
            app.move_tier(u, &b, tier()?, f.number("position")?.max(0) as usize).await?;
        }
        "add-list" => v.list = app.add_list(u, &b, f.get("name")).await?,
        "save-list" => {
            let rules = if f.has("clear") { Rules::default() } else { rules(f)? };
            app.save_list(u, &b, list()?, f.get("name"), &rules).await?;
        }
        "remove-list" => {
            app.remove_list(u, &b, list()?).await?;
        }
        "rename" => {
            app.rename_board(u, &b, f.get("name")).await?;
        }
        "copy" => {
            let id = app.copy_board(u, &b, f.get("name")).await?;
            return Ok(Redirect::to(&format!("/ranker/{id}")).into_response());
        }
        "delete" => {
            app.remove_board(u, id).await?;
            return Ok(Redirect::to("/ranker").into_response());
        }
        _ => return Err(Fail::bad("Say what to do.")),
    }
    if !p.part {
        return Ok(p.done());
    }
    let kept = f.get("do") == "save-list";
    Ok(([("hx-replace-url", v.at(id))], redrawn(&app, u, id, &v, &chosen, !kept).await?).into_response())
}

/// The board after a change, and what is open beside it. While someone is choosing rules there,
/// that part says itself which of its parts to draw again.
async fn redrawn(app: &App, u: &User, id: i64, v: &View, chosen: &[(i64, i64)], side: bool) -> Res<Response> {
    let b = app.board(u, id).await?;
    let v = v.with(b.list(v.list).map_or(0, |l| l.id), v.side);
    Ok(coloured(html! {
        (board(app, u, &b, &v, chosen))
        aside id="side" aria-label="Options" hx-swap-oob=[side.then_some("innerHTML")] { (beside(app, u, &b, &v).await?) }
    }))
}

/// What a board has to say about one of its titles, above its details.
fn about(u: &User, b: &Board, d: &crate::distrakt::Details, season: i64) -> Html {
    let t = &d.title;
    let form = |inner: Html| {
        html! { form.row method="post" action=(to_plain(b.id)) { (csrf(u)) input type="hidden" name="version" value=(b.version); input type="hidden" name="item" value={ (t.id) ":" (season) }; (inner) } }
    };
    html! {
        div.row.between {
            @if let Some((n, tier)) = b.standing(t.id, season) { span { "Number " (n) ", in " b { (tier.name) } } } @else { span.dim { "Still to rank" } }
            @if t.movie { (form(html! { button.small name="do" value="collection" { "Add the rest of its collection" } })) }
            @else {
                (form(html! {
                    select.short name="season" aria-label="What to rank" {
                        option value="0" { "The whole show" }
                        @for s in d.seasons.iter().filter(|s| s.number > 0) { option value=(s.number) selected[s.number == season] { "Season " (s.number) } }
                    }
                    button.small name="do" value="as" { "Rank this instead" }
                }))
            }
        }
    }
}

/// The seasons a show on a board could stand for instead, to choose from beside it.
async fn seasons(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery, headers: HeaderMap) -> Res<Html> {
    let b = app.board(&u, id).await?;
    let v = View::parse(raw);
    let (t, now) = item_id(v.raw.get("item"))?;
    let i = b.item(t, now).ok_or_else(|| Fail::missing("title on this board"))?;
    let d = app.details(&u, t).await?;
    let to = format!("/ranker/{id}/do?{}", v.write());
    let all = std::iter::once(0).chain(d.seasons.iter().map(|s| s.number).filter(|n| *n > 0));
    let body = html! {
        h3 { (i.show) }
        form method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" {
            (csrf(&u))
            input type="hidden" name="version" value=(b.version);
            input type="hidden" name="item" value={ (t) ":" (now) };
            input type="hidden" name="do" value="as";
            @for n in all {
                button.on[n == now] name="season" value=(n) disabled[n != now && b.item(t, n).is_some()] {
                    @if n == 0 { "The whole show" } @else { "Season " (n) }
                    @if n != now && b.item(t, n).is_some() { " · on the board" }
                }
            }
        }
    };
    if headers.contains_key("hx-request") {
        return Ok(body);
    }
    Ok(page(&app, &u, "Choose a season", At::Ranker, "narrow stack", body))
}

async fn one_tier(
    State(app): State<Arc<App>>,
    u: User,
    Path((id, tier)): Path<(i64, i64)>,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Res<Html> {
    let b = app.board(&u, id).await?;
    let (l, at) =
        b.lists.iter().find_map(|l| Some((l, l.tiers.iter().position(|t| t.id == tier)?))).ok_or_else(|| Fail::missing("tier"))?;
    let t = &l.tiers[at];
    let to = format!("/ranker/{id}/do?{}", View::parse(raw).write());
    let over = headers.contains_key("hx-request");
    let hidden = |more: Html| html! { (csrf(&u)) input type="hidden" name="version" value=(b.version); input type="hidden" name="tier" value=(tier); (more) };
    let go = |to: usize, label: &str| html! { form method="post" action=(to_plain(id)) { (hidden(html! { input type="hidden" name="position" value=(to); })) button.small name="do" value="move-tier" { (label) } } };
    let body = html! {
        div.stack {
            div.row.between { h2 { "Tier " (t.name) } @if over { button.small data-close aria-label="Close" { "✕" } } }
            form.stack method="post" action=(to) {
                (hidden(html! {}))
                div.row { label.grow { "Name" input name="name" value=(t.name) maxlength="80" required; } label { "Colour" input type="color" name="colour" value=(hex(&t.colour)); } }
                p { button.main name="do" value="save-tier" { "Save" } }
            }
            div.row {
                @if at > 0 { (go(at - 1, "Move up")) }
                @if at + 1 < l.tiers.len() { (go(at + 1, "Move down")) }
                form method="post" action=(to) { (hidden(html! {})) button.small.risky name="do" value="remove-tier" { "Remove it" @if !t.items.is_empty() { ", and put " (count(t.items.len(), "title")) " back in the pool" } } }
            }
        }
    };
    if over {
        return Ok(body);
    }
    Ok(page(&app, &u, &t.name, At::Ranker, "narrow", html! { div.panel { (body) } p { a href={ "/ranker/" (id) } { "‹ Back" } } }))
}

fn to_plain(id: i64) -> String {
    format!("/ranker/{id}/do")
}

// ---- Beside a board ----

/// The parts of the lists' panel that change with every press.
const LIVE: &str = "#lists-all,#rules-now,#rules-end,#sum-genre,#sum-language,#sum-country,#sum-network,#sum-more";

async fn beside(app: &App, u: &User, b: &Board, v: &View) -> Res<Html> {
    let Some(l) = b.list(v.list) else { return Ok(html! {}) };
    let v = v.with(l.id, v.side);
    let (title, body) = match v.side {
        Side::Nothing => return Ok(html! {}),
        Side::Lists => ("Lists", lists(u, b, l, &v)),
        Side::History => ("History", history(app, u, b, &v).await?),
        Side::Settings => ("Settings", settings(u, b)),
    };
    Ok(html! {
        header { h2 { (title) } span.grow {} (stay(&v.with(l.id, Side::Nothing).at(b.id), html! { "✕" span.sr { "Close" } }, "btn small plain")) }
        (body)
    })
}

/// A form beside a board, which changes the board without leaving the page.
fn does(u: &User, b: &Board, v: &View, class: &str, body: Html) -> Html {
    let to = format!("/ranker/{}/do?{}", b.id, v.write());
    html! {
        form class=(class) method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" {
            (csrf(u))
            input type="hidden" name="version" value=(b.version);
            (body)
        }
    }
}

/// What was taken off, with what went together as one line.
async fn history(app: &App, u: &User, b: &Board, v: &View) -> Res<Html> {
    let (removed, tiers) = (app.removed_items(u, b.id).await?, app.removed_tiers(u, b.id).await?);
    let one = |r: &Removed| {
        let key = format!("{}:{}", r.item.title, r.item.season);
        does(
            u,
            b,
            v,
            "",
            html! { input type="hidden" name="item" value=(key); button.small name="do" value="restore" aria-label={ "Put back " (r.item.dated()) } { "Put back" } },
        )
    };
    let mut rows: Vec<(i64, Html)> = tiers
        .iter()
        .map(|t| {
            let back = html! { input type="hidden" name="tier" value=(t.id); button.small name="do" value="restore-tier" { "Put back" } };
            let row = html! { li { span.grow { "The tier " b { (t.name) } @if b.lists.len() > 1 { " of " (t.list) } br; span.faint { (when(u, t.at)) ", with " (count(t.titles, "title")) } } (does(u, b, v, "", back)) } };
            (t.at, row)
        })
        .collect();
    for some in removed.chunk_by(|a, b| a.at == b.at) {
        let (first, at) = (&some[0], some[0].at);
        let row = if some.len() == 1 {
            html! { li { span.grow { (first.item.dated()) br; span.faint { (when(u, at)) } } (one(first)) } }
        } else {
            html! {
                li.batch {
                    details {
                        summary id={ "gone-" (at) } { b { (count(some.len(), "title")) } br; span.faint { (when(u, at)) ": " (first.item.name) ", " (some[1].item.name) @if some.len() > 2 { " and more" } } }
                        ul { @for r in some { li { span.grow { (r.item.dated()) } (one(r)) } } }
                    }
                    (does(u, b, v, "", html! { input type="hidden" name="at" value=(at); button.small name="do" value="restore-all" { "Put all back" } }))
                }
            }
        };
        rows.push((at, row));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    Ok(html! {
        p.dim { @if rows.is_empty() { "Nothing was taken off in the last 30 days." } @else { "What you took off this board, newest first. It's kept for 30 days." } }
        div.values.history {
            @if removed.len() > 12 { input type="search" data-narrow placeholder="Find" aria-label="Find in what was taken off" autocomplete="off"; }
            ul { @for (_, row) in &rows { (row) } }
        }
    })
}

fn settings(u: &User, b: &Board) -> Html {
    let to = to_plain(b.id);
    let version = b.version.to_string();
    let hidden = html! { (csrf(u)) input type="hidden" name="version" value=(version); };
    html! {
        div.stack {
            form.stack.tight method="post" action=(to) { (hidden) label { "Name" input name="name" value=(b.name) maxlength="80" required; } p { button.small name="do" value="rename" { "Rename" } } }
            form.stack.tight method="post" action=(to) { (hidden) label { "Make a copy called" input name="name" value={ "Copy of " (b.name) } maxlength="80" required; } p { button.small name="do" value="copy" { "Make a copy" } } }
            div.row {
                a.btn.small href={ "/ranker/" (b.id) "/share" } { "Share as a picture or text" }
                a.btn.small href={ "/ranker/" (b.id) "/backup.json" } { "Save a backup" }
            }
            (ask(u, &to, &[("do", "delete"), ("version", &version)], "Delete this board", "The board and its ranking are gone for good.", "Delete it"))
        }
    }
}

/// In a few words, which titles a list offers.
fn offers(r: &Rules) -> String {
    let what = r.movie.map_or("Shows and films", |m| if m { "Films" } else { "Shows" });
    let years = match (r.from_year, r.to_year) {
        (Some(a), Some(b)) if a == b => format!(" from {a}"),
        (Some(a), Some(b)) => format!(" from {a} to {b}"),
        (Some(a), None) => format!(" since {a}"),
        (None, Some(b)) => format!(" until {b}"),
        _ => String::new(),
    };
    let more = if r.filter().is_empty() && r.words.is_empty() { "" } else { ", with rules" };
    format!("{what}{years}{more}")
}

/// The lists of a board, and what the one being looked at offers from the pool.
fn lists(u: &User, b: &Board, l: &List, v: &View) -> Html {
    let (r, f) = (&l.rules, l.rules.filter());
    let to = format!("/ranker/{}/do?{}", b.id, v.write());
    let sends = Sends { to: &to, live: LIVE };
    let mut counts: HashMap<&str, HashMap<String, usize>> = HashMap::new();
    let mut networks = BTreeMap::new();
    for i in &b.pool {
        let one = [("language", i.language.as_str()), ("country", &i.country), ("network", &i.network)];
        for (n, v) in one.into_iter().chain(i.genres.split('|').map(|g| ("genre", g))).filter(|x| !x.1.is_empty()) {
            *counts.entry(n).or_default().entry(v.to_lowercase()).or_default() += 1;
        }
    }
    for i in b.items().filter(|i| !i.network.is_empty()) {
        networks.insert(i.network.to_lowercase(), i.network.clone());
    }
    let none = HashMap::new();
    let one = |title: &str, name: &'static str, r, list| fact(&sends, title, name, r, &list, Some(counts.get(name).unwrap_or(&none)), 0);
    let some = !r.words.is_empty() || r.from_year.is_some() || r.to_year.is_some();
    html! {
        p.dim { "Each list has tiers of its own and takes its titles from the same pool." }
        ul.lines.lists id="lists-all" data-sort="lists" data-handle=".grip" data-url={ "/ranker/" (b.id) "/sort" } { @for x in &b.lists {
            li.on[x.id == l.id] data-id=(x.id) {
                @if b.lists.len() > 1 { span.grip title="Drag to change the order" { "⠿" } }
                (stay(&v.with(x.id, Side::Lists).at(b.id), html! { b { (x.name) } span.faint { (offers(&x.rules)) ". " (number(x.ranked().len())) " ranked in " (count(x.tiers.len(), "tier")) } }, "grow"))
            }
        } }
        (does(u, b, v, "row", html! { input.grow name="name" placeholder="New list" aria-label="Name of a new list" maxlength="80" required; button.small name="do" value="add-list" { "Add a list" } }))
        form.rules id="rules" method="post" action=(to) hx-post=(to) hx-trigger="change" hx-target="#board" hx-select="#board" hx-select-oob=(LIVE) hx-swap="outerHTML" hx-sync="this:queue last" {
            (csrf(u))
            input type="hidden" name="version" value=(b.version);
            input type="hidden" name="do" value="save-list";
            input type="hidden" name="list" value=(l.id);
            // The first button is the one Enter presses.
            button.noscript { "Save this list" }
            label { "Name of this list" input name="name" value=(l.name) maxlength="80" required; }
            fieldset.seg {
                legend { "It offers" }
                @for (value, label, on) in [("", "Everything", r.movie.is_none()), ("shows", "Shows", r.movie == Some(false)), ("films", "Films", r.movie == Some(true))] {
                    label { input type="radio" name="kind" value=(value) checked[on]; (label) }
                }
            }
            p.now id="rules-now" role="status" { b { (number(r.pick(&b.pool).len())) } " of " b { (number(b.pool.len())) } " titles in the pool. What's ranked already stays." }
            (one("Genres", "genre", &f.genre, genre_words()))
            (one("Languages", "language", &f.language, words(names::LANGUAGES)))
            (one("Countries", "country", &f.country, words(names::COUNTRIES)))
            (one("Networks", "network", &f.network, networks.into_iter().collect()))
            details.fact name="fact" {
                summary { span.grow id="sum-more" { b { "Years and words" } span.says { @if some { span.only { (offers(&Rules { from_year: r.from_year, to_year: r.to_year, ..Rules::default() }).trim_start_matches("Shows and films").trim_start()) @if !r.words.is_empty() { " “" (r.words) "”" } } } @else { span.faint { "Everything" } } } } }
                div.values {
                    div.halves {
                        label { "From year" input type="number" name="from" min="1870" max="2100" value=[r.from_year]; }
                        label { "To year" input type="number" name="to" min="1870" max="2100" value=[r.to_year]; }
                    }
                    label { "With these words in the title" input name="words" value=(r.words) maxlength="100"; }
                }
            }
            footer id="rules-end" {
                span.grow.faint { "Saved as you go." }
                @if !r.is_empty() { button.small.plain type="submit" name="clear" value="yes" hx-post=(to) hx-select-oob="#side" { "Clear the rules" } }
            }
        }
        @if b.lists.len() > 1 {
            details.menu {
                summary.btn.small.risky { "Remove this list" }
                (does(u, b, v, "stack", html! { p { "Its tiers go, and its titles return to the pool." } input type="hidden" name="list" value=(l.id); button.risky name="do" value="remove-list" { "Remove it" } }))
            }
        }
    }
}

// ---- Adding titles ----

/// Finds titles to add. On a board it fills the list under it as things are chosen.
fn finder(id: i64, u: &User, q: &str, what: &str, year: Option<&str>, all: bool) -> Html {
    let to = format!("/ranker/{id}/add");
    let this = (day::month_of(u.today()) / 12).to_string();
    let kinds = [("shows", "Shows"), ("seasons", "Seasons"), ("films", "Films")];
    html! {
        form.stack.tight method="get" action=(to) hx-get=(to) hx-target="#found" hx-select="#found" hx-swap="outerHTML" hx-sync="this:replace"
            hx-trigger="submit, change, input changed delay:400ms from:find [name=q], added from:body, toggle from:#adder once" {
            input type="search" name="q" value=(q) maxlength="100" placeholder="Any show or film" aria-label="Any show or film" autocomplete="off";
            span.dim { "Or what you've watched:" }
            div.halves {
                select name="what" aria-label="What" { @for (k, label) in kinds { option value=(k) selected[k == what] { (label) } } }
                input type="number" name="year" min="1950" max="2100" value=(year.unwrap_or(&this)) placeholder="Any year" aria-label="Last watched in";
            }
            (shell::check("all", "yes", all, shell::text("Also unfinished ones")))
            noscript { button { "Show" } }
        }
    }
}

async fn add(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Html> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let f = View::parse(raw).raw;
    let (q, what) = (f.get("q"), if f.get("what").is_empty() { "shows" } else { f.get("what") });
    // The page starts with this year. Someone who empties the field wants them all.
    let this = (day::month_of(u.today()) / 12).to_string();
    let year = if f.has("year") { f.get("year") } else { &this };
    // Each choice: its identity, picture, name, and a word about it.
    let mut found: Vec<((i64, i64), String, String, String)> = vec![];
    let mut note = None;
    if q.is_empty() {
        for s in app.seen_titles(&u, what, year.parse().ok(), f.get("all").is_empty()).await? {
            found.push(((s.item.title, s.item.season), s.item.poster.clone(), s.item.dated(), when(&u, s.last_seen)));
        }
    } else {
        let (titles, problem) = app.search(q).await?;
        note = problem;
        let ids: Vec<i64> = titles.iter().map(|t| t.id).collect();
        let seasons = app.season_numbers(&ids).await?;
        for t in &titles {
            let name = t.year.map_or(t.name.clone(), |y| format!("{} ({y})", t.name));
            found.push(((t.id, 0), t.poster.clone(), name, if t.movie { "Film" } else { "Whole show" }.into()));
            for n in seasons.get(&t.id).into_iter().flatten() {
                found.push(((t.id, *n), t.poster.clone(), t.name.clone(), format!("Season {n}")));
            }
        }
    }
    let known = found.len();
    // Someone who searches wants to know where it is. The long list of what they've seen leaves it out.
    let there = |(t, s): (i64, i64)| {
        let i = b.item(t, s).or_else(|| b.items().find(|i| i.title == t && s == 0))?;
        let season = if i.season > s { format!("Season {} is ", i.season) } else { "Is ".into() };
        Some(b.standing(t, i.season).map_or(format!("{season}in the pool"), |(n, tier)| format!("{season}number {n}, in {}", tier.name)))
    };
    if q.is_empty() {
        found.retain(|x| !b.has(x.0.0, x.0.1));
    }
    let body = html! {
        p { a href={ "/ranker/" (id) } { "‹ " (b.name) } }
        h1 { "Add titles" }
        (finder(id, &u, q, what, Some(year), !f.get("all").is_empty()))
        div id="found" {
        @if let Some(n) = note { p.bad { (n) } }
        @if found.is_empty() { p.panel.dim { @if known > 0 { "All of those are on the board already." } @else if q.is_empty() && !year.is_empty() { "Nothing you finished in " (year) "." } @else { "Nothing found." } } }
        @else {
            form.stack method="post" action={ "/ranker/" (id) "/add" } hx-post={ "/ranker/" (id) "/add" } hx-target="#board" hx-swap="outerHTML" {
                (csrf(&u))
                input type="hidden" name="version" value=(b.version);
                div.row { button.small.main name="do" value="some" { "Add the ticked ones" } @if q.is_empty() { button.small name="do" value="all" { "Add all " (number(found.len())) } } }
                ul.lines.panel { @for ((t, s), p, name, about) in &found {
                    @let key = format!("{t}:{s}");
                    @let place = there((*t, *s));
                    li.held[place.is_some()] {
                        input type="checkbox" name="pick" value=(key) id={ "p" (key) } disabled[place.is_some()];
                        (poster(app.poster(p, 84).as_deref(), name))
                        label.grow for={ "p" (key) } {
                            span { (name) }
                            span.faint {
                                (about)
                                @if let Some(place) = &place { ". " (place) }
                                @else if *s > 0 && b.item(*t, 0).is_some() { ". Takes the place of the whole show" }
                            }
                        }
                        @if place.is_none() {
                            button.small name="pick" value=(key) aria-label={ "Add " (name) } title="Add it" { "＋" }
                        }
                    }
                    @if q.is_empty() { input type="hidden" name="every" value=(key); }
                } }
            }
        }
        }
    };
    Ok(page(&app, &u, "Add titles", At::Ranker, "mid stack", body))
}

async fn added(State(app): State<Arc<App>>, Path(id): Path<i64>, headers: HeaderMap, p: Posted) -> Res<Response> {
    let b = same(&app, &p.user, id, &p.form).await?;
    let which = if p.form.get("do") == "all" { "every" } else { "pick" };
    let picks = p.form.all(which).map(item_id).collect::<Res<Vec<_>>>()?;
    if picks.is_empty() {
        return Err(Fail::bad("Tick at least one title."));
    }
    app.add_items(&p.user, &b, &picks).await?;
    if p.part {
        // The board as it was being looked at, which only the page's address says.
        let from = headers.get("hx-current-url").and_then(|v| v.to_str().ok()).and_then(|v| v.split_once('?')).map(|v| v.1.to_string());
        let body = redrawn(&app, &p.user, id, &View::parse(from), &[], true).await?;
        return Ok(([("hx-trigger-after-settle", "added")], body).into_response());
    }
    Ok(Redirect::to(&format!("/ranker/{id}")).into_response())
}

// ---- Help me rank ----

/// The ranges so far, oldest first, so that going back is only dropping the last.
fn trail(s: &str) -> Vec<Range> {
    s.split('.')
        .filter_map(|p| p.split_once('-'))
        .filter_map(|(a, b)| Some(Range { low: a.parse().ok()?, high: b.parse().ok()? }))
        .take(20)
        .collect()
}

fn write_trail(t: &[Range]) -> String {
    t.iter().map(|r| format!("{}-{}", r.low, r.high)).collect::<Vec<_>>().join(".")
}

/// Two titles to choose between. With room they stand beside each other. On a phone the one that is
/// being ranked stays on top, and the other is a card to swipe. There the buttons are pictures of
/// what they do, because "better" leaves open which of the two is meant. `show` has the card move
/// once by itself, for someone who hasn't seen this before.
fn duel(app: &App, q: &Question, other: &Item, show: bool, note: &str) -> Html {
    let small = |i: &Item| poster(app.poster(&i.poster, 440).as_deref(), &i.name);
    let pick = |won: &Item, lost: &Item, a: &str, key: &str| {
        html! {
            button.main name="do" value=(a) data-key=(key) aria-label={ (won.name) " was better" } {
                span.wide { "This one" }
                span.phone.outcome aria-hidden="true" { span.lost { (small(lost)) } span.won { (small(won)) } }
            }
        }
    };
    html! {
        h1.centre { "Which was better?" }
        div.duel data-show[show] {
            div.stack.mine { (side(app, &q.item)) (pick(&q.item, other, "better", "ArrowLeft")) }
            div.stack { span.dim.wide { "or" } button.small name="do" value="same" data-key="ArrowDown" { "Too close to call" } }
            div.stack.other { (side(app, other)) (pick(other, &q.item, "worse", "ArrowRight")) }
        }
        p.dim.centre { (note) span.wide { " The arrow keys work too." } }
    }
}

fn side(app: &App, i: &Item) -> Html {
    html! {
        a.stack.tight href={ "/title/" (i.title) } hx-get={ "/title/" (i.title) } hx-target="#panel" title="See its details" draggable="false" { (poster(app.poster(&i.poster, 440).as_deref(), &i.name)) h2 { (i.name) } span.faint { @if let Some(y) = i.year { (y) } } }
    }
}

/// A form with a question, which the next question takes the place of.
fn asking(to: &str, class: &str, body: Html) -> Html {
    html! {
        form class=(class) method="post" action=(to) hx-post=(to) hx-target="#duel" hx-select="#duel" hx-swap="outerHTML show:none" hx-replace-url="true" hx-sync="this:drop" hx-disinherit="*" { (body) }
    }
}

async fn help(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Response> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let v = View::parse(raw);
    let l = b.list(v.list).ok_or_else(|| Fail::missing("list"))?;
    let v = View { list: l.id, ..v };
    let pool = v.pool(&b, l);
    let me = item_id(v.raw.get("item")).ok().filter(|(t, s)| b.item(*t, *s).is_some()).or(pool.first().map(|i| (i.title, i.season)));
    let placed = item_id(v.raw.get("placed")).ok().and_then(|(t, s)| Some((b.item(t, s)?, b.standing(t, s)?)));
    let (view, to) = (v.write(), format!("/ranker/{id}/help"));
    let hidden = html! {
        (csrf(&u))
        input type="hidden" name="version" value=(b.version);
        input type="hidden" name="view" value=(view);
    };
    let done = html! {
        @if let Some((i, (n, t))) = placed {
            (asking(&to, "panel row", html! {
                (hidden)
                input type="hidden" name="item" value={ (i.title) ":" (i.season) };
                input type="hidden" name="was" value=(v.raw.get("was"));
                span.grow { b { (i.name) } " is number " (n) ", in " (t.name) "." }
                button.small name="do" value="undo" { "Undo" }
            }))
        }
    };
    let back = html! { p { a href={ "/ranker/" (id) "?" (view) } { "‹ " (b.name) } } };
    let Some((title, season)) = me else {
        let body = html! { div.stack id="duel" { (back) (done) div.panel.empty { h2 { "That's all of them" } a.btn.main href={ "/ranker/" (id) "?" (view) } { "See the ranking" } } } };
        return Ok(page(&app, &u, "Help me rank", At::Ranker, "mid stack", body).into_response());
    };
    let tier: Option<i64> = v.raw.get("tier").parse().ok().filter(|t| l.tiers.iter().any(|x| x.id == *t));
    let mut ranges = trail(v.raw.get("so"));
    if ranges.is_empty() {
        let all = l.ranked().iter().filter(|i| (i.title, i.season) != (title, season)).count();
        ranges.push(tier.map_or(Range::all(all), |t| App::span(l, t, (title, season))));
    }
    let q = app.question(&b, l.id, title, season, ranges.last().copied())?;
    let key = format!("{title}:{season}");
    let after = pool.iter().position(|i| (i.title, i.season) == (title, season)).map_or(0, |n| n + 1);
    let next = pool.get(after).or(pool.first()).filter(|i| (i.title, i.season) != (title, season));
    let here = |more: &str| format!("{to}?{view}&item={}{more}", encode(&key));
    let start = |t: i64| here(&format!("&tier={t}"));
    let note = if q.left == 1 { "Last question for this one.".into() } else { format!("At most {} questions for this one.", q.left) };
    let body = html! { div.stack id="duel" {
        (back)
        (done)
        (asking(&to, "panel stack", html! {
            (hidden)
            input type="hidden" name="item" value=(key);
            input type="hidden" name="so" value=(write_trail(&ranges));
            @if let Some(t) = tier { input type="hidden" name="tier" value=(t); }
            @if let Some(other) = &q.against {
                (duel(&app, &q, other, placed.is_none() && ranges.len() == 1, &note))
            } @else {
                h1.centre { "Where does it go?" }
                div.duel.one { (side(&app, &q.item)) }
                @if l.tiers.is_empty() { p { "This list has no tiers yet. Add one on the board first." } }
                @else if tier.is_none() { p.centre { "There's nothing to compare it with yet, so pick a tier:" } }
                @else { p.centre { button.main name="do" value="place" { "Put it here" } } }
            }
            @if ranges.len() == 1 && !l.tiers.is_empty() {
                div.row.centre { span.dim { "Know roughly where?" }
                    @for t in &l.tiers {
                        // An empty tier leaves nothing to ask.
                        @if t.items.iter().all(|i| (i.title, i.season) == (title, season)) { button.small name="into" value=(t.id) { (t.name) } }
                        @else { a.btn.small.on[tier == Some(t.id)] href=(start(t.id)) { (t.name) } }
                    }
                }
            }
            div.row.centre {
                @if ranges.len() > 1 { a.btn.small data-key="Backspace" href=(here(&format!("&so={}{}", write_trail(&ranges[..ranges.len() - 1]), tier.map_or(String::new(), |t| format!("&tier={t}"))))) { "‹ Last question again" } }
                @if let Some(n) = next { a.btn.small href={ (to) "?" (view) "&item=" (n.title) ":" (n.season) } { "Skip it for now" } }
                button.small.risky name="do" value="remove" { "Take it off the board" }
            }
        }))
        p.faint.centre { (count(pool.len(), "title")) " left in the pool." }
    } };
    Ok(page(&app, &u, "Help me rank", At::Ranker, "mid stack", body).into_response())
}

async fn answer(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    let b = same(&app, u, id, f).await?;
    let v = View::parse(Some(f.get("view").into()));
    let (title, season) = item_id(f.get("item"))?;
    let here = |more: String| Ok(Redirect::to(&format!("/ranker/{id}/help?{}{more}", v.write())).into_response());
    let key = encode(f.get("item"));
    // Where it is now, so that this step can be undone. Empty for the pool.
    let was = b.spot(title, season).map_or(String::new(), |(t, n)| format!("{t}:{n}"));
    if let Ok(tier) = f.number("into") {
        app.place(u, &b, title, season, Some(tier), None).await?;
        return here(format!("&placed={key}&was={was}"));
    }
    let say = match f.get("do") {
        "undo" => {
            let back: Option<(i64, usize)> = f.get("was").split_once(':').and_then(|(t, n)| Some((t.parse().ok()?, n.parse().ok()?)));
            app.place(u, &b, title, season, back.map(|b| b.0), back.map(|b| b.1)).await?;
            return here(format!("&item={key}"));
        }
        "remove" => {
            app.remove_item(u, &b, title, season).await?;
            return here(String::new());
        }
        "better" => Some(Answer::Better),
        "worse" => Some(Answer::Worse),
        "same" => Some(Answer::Same),
        "place" => None,
        _ => return Err(Fail::bad("Choose one of the two.")),
    };
    let mut ranges = trail(f.get("so"));
    let tier = f.number("tier").ok();
    let q = app.question(&b, v.list, title, season, ranges.last().copied())?;
    match app.answer(u, &b, v.list, &q, tier, say).await? {
        None => here(format!("&placed={key}&was={was}")),
        Some(r) => {
            ranges.push(r);
            here(format!("&item={key}&so={}{}", write_trail(&ranges), tier.map_or(String::new(), |t| format!("&tier={t}"))))
        }
    }
}

// ---- Putting one tier in order ----

async fn arrange(State(app): State<Arc<App>>, u: User, Path((id, tier)): Path<(i64, i64)>, RawQuery(raw): RawQuery) -> Res<Html> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let v = View::parse(raw);
    let t = b.lists.iter().flat_map(|l| &l.tiers).find(|t| t.id == tier).ok_or_else(|| Fail::missing("tier"))?;
    let (view, to) = (v.write(), format!("/ranker/{id}/tier/{tier}/arrange"));
    let mut ranges = trail(v.raw.get("so"));
    let now = app.arranging(&b, tier, ranges.last().copied())?;
    if let (true, Some(q)) = (ranges.is_empty(), &now.question) {
        ranges.push(Range { low: q.low, high: q.high });
    }
    let hidden = html! {
        (csrf(&u))
        input type="hidden" name="version" value=(b.version);
        input type="hidden" name="view" value=(view);
    };
    let placed = item_id(v.raw.get("placed")).ok().and_then(|k| Some((k, t.items.iter().find(|i| i.key() == k)?, b.spot(k.0, k.1)?.1 + 1)));
    let body = html! { div.stack id="duel" {
        p { a href={ "/ranker/" (id) "?" (view) } { "‹ " (b.name) } }
        @if let Some((k, i, n)) = placed {
            (asking(&to, "panel row", html! {
                (hidden)
                input type="hidden" name="item" value={ (k.0) ":" (k.1) };
                span.grow { b { (i.name) } " is number " (n) " in " (t.name) "." }
                button.small name="do" value="undo" { "Undo" }
            }))
        }
        @if let Some((q, other)) = now.question.as_ref().and_then(|q| Some((q, q.against.as_ref()?))) {
            (asking(&to, "panel stack", html! {
                (hidden)
                input type="hidden" name="item" value={ (q.item.title) ":" (q.item.season) };
                input type="hidden" name="so" value=(write_trail(&ranges));
                (duel(&app, q, other, placed.is_none() && ranges.len() == 1, ""))
                div.row.centre {
                    @if ranges.len() > 1 { a.btn.small data-key="Backspace" href={ (to) "?" (view) "&so=" (write_trail(&ranges[..ranges.len() - 1])) } { "‹ Last question again" } }
                    @if now.done + 1 < now.of { button.small name="do" value="later" { "Skip it for now" } }
                }
            }))
            div.stack.tight.centre {
                p { progress max=(now.of) value=(now.done) {} " " (now.done) " of " (now.of) " in order in " (t.name) }
                p.faint { "At most " (count(now.left as usize, "question")) " to go. Stop whenever you like: what is in order stays that way." }
            }
        } @else {
            div.panel.empty {
                h2 { (t.name) " is in order" }
                a.btn.main href={ "/ranker/" (id) "?" (view) } { "See the ranking" }
                @if now.of > 1 { (asking(&to, "", html! { (hidden) button.small name="do" value="again" { "Start over" } })) }
            }
        }
    } };
    Ok(page(&app, &u, &format!("Rank {}", t.name), At::Ranker, "mid stack", body))
}

async fn arranged(State(app): State<Arc<App>>, Path((id, tier)): Path<(i64, i64)>, p: Posted) -> Res<Response> {
    let (u, f) = (&p.user, &p.form);
    let b = same(&app, u, id, f).await?;
    let turn = match f.get("do") {
        "better" => Turn::Better,
        "worse" => Turn::Worse,
        "same" => Turn::Same,
        "later" => Turn::Later,
        "undo" => Turn::Undo,
        "again" => Turn::Again,
        _ => return Err(Fail::bad("Choose one of the two.")),
    };
    let mut ranges = trail(f.get("so"));
    let more = app.arrange(u, &b, tier, item_id(f.get("item")).ok(), ranges.last().copied(), turn).await?;
    let then = match (more, turn) {
        (Some(r), _) => {
            ranges.push(r);
            format!("&so={}", write_trail(&ranges))
        }
        (None, Turn::Better | Turn::Worse | Turn::Same) => format!("&placed={}", encode(f.get("item"))),
        _ => String::new(),
    };
    let view = View::parse(Some(f.get("view").into())).write();
    Ok(Redirect::to(&format!("/ranker/{id}/tier/{tier}/arrange?{view}{then}")).into_response())
}

// ---- Taking it elsewhere ----

/// A name that is safe in a header and on any disk.
fn file(name: &str, ending: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(60).collect();
    let plain = plain.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    format!("filename=\"{}.{ending}\"", if plain.is_empty() { "ranking" } else { &plain })
}

async fn picture(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery, headers: HeaderMap) -> Res<Response> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let look = look(raw.as_deref().unwrap_or(""))?;
    let body = app.draw_board(&u, &b, View::parse(raw).list, &look).await?;
    let (kind, ending, _) = look.kind();
    // In the page it is looked at; a link to it saves it.
    let how = if headers.get("sec-fetch-dest").is_some_and(|d| d == "image") { "inline" } else { "attachment" };
    Ok(([(header::CONTENT_TYPE, kind.to_string()), (header::CONTENT_DISPOSITION, format!("{how}; {}", file(&b.name, ending)))], body)
        .into_response())
}

/// Empty fields of a form count as left out, but the words above a picture can be left empty.
fn look(raw: &str) -> Res<Look> {
    let some: Vec<(String, String)> =
        url::form_urlencoded::parse(raw.as_bytes()).into_owned().filter(|p| !p.1.is_empty() || p.0 == "title" || p.0 == "name").collect();
    let plain = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(some).finish();
    let address = format!("/?{plain}").parse().map_err(|_| Fail::missing("such picture"))?;
    let look = axum::extract::Query::try_from_uri(&address).map_err(|_| Fail::bad("Write whole numbers for the top and the columns."))?;
    Ok(look.0)
}

/// The same address with one field changed.
fn with(raw: &str, name: &str, value: &str) -> String {
    let rest = url::form_urlencoded::parse(raw.as_bytes()).filter(|p| p.0 != name);
    url::form_urlencoded::Serializer::new(String::new()).extend_pairs(rest).append_pair(name, value).finish()
}

/// Making a picture or a text of a ranking.
async fn share(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Html> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let raw = raw.unwrap_or_default();
    let (l, look) = (b.list(View::parse(Some(raw.clone())).list).ok_or_else(|| Fail::missing("list"))?, look(&raw)?);
    // The board's version is only there so that browsers don't show one from before a change.
    let to = format!("/ranker/{id}/picture?{raw}&v={}", b.version);
    let choice = |name: &str, label: &str, now: &str, all: &[(&str, &str)]| html! { label { (label) select name=(name) { @for (v, text) in all { option value=(v) selected[*v == now] { (text) } } } } };
    let plan = look.plan(&b, l.id, u.today()).map(|p| p.size());
    let most = look.kind().2;
    // Offered where the picture is taller than it is wide.
    let wider = match plan {
        Ok((w, h)) if h > w => look.fitting(&b, l.id, u.today()).filter(|n| *n > look.across()),
        _ => None,
    };
    let body = html! {
        p { a href={ "/ranker/" (id) "?list=" (l.id) } { "‹ " (b.name) } }
        h1 { "Export a poster grid" }
        div.export {
            form.panel.stack method="get" action={ "/ranker/" (id) "/share" } hx-get={ "/ranker/" (id) "/share" } hx-trigger="input delay:450ms, submit" hx-target="#export" hx-select="#export" hx-select-oob="#best" hx-swap="outerHTML" hx-sync="this:queue last" {
                @if b.lists.len() > 1 { label { "List" select name="list" { @for x in &b.lists { option value=(x.id) selected[x.id == l.id] { (x.name) } } } } }
                label { "Title" input name="title" value=(look.heading(&b, l, u.today())) maxlength=(Look::WORDS) autocomplete="off"; }
                label { "Name" input name="name" value=(look.by(&u)) maxlength=(Look::WORDS) autocomplete="off"; }
                div.halves {
                    label { "Top" input type="number" name="top" min="1" max=(Look::MOST) value=(look.top.unwrap_or(25)); }
                    label { "Columns" input type="number" name="columns" min=(Look::ACROSS.start()) max=(Look::ACROSS.end()) value=(look.across()); }
                    label { "Tiers" select name="tier" { option value="" { "All tiers" } @for t in &l.tiers { option value=(t.id) selected[look.tier == Some(t.id)] { "Only " (t.name) } } } }
                    (choice("size", "Size", &look.size, &[("", "Full"), ("half", "Half, for attachment limits")]))
                }
                (choice("format", "Format", &look.format, &[("", "WebP, the smallest"), ("jpeg", "JPEG, which opens anywhere"), ("png", "PNG, lossless and the largest")]))
                div.halves {
                    (shell::check("names", "yes", look.names == "yes", shell::text("Show titles")))
                    (shell::check("podium", "yes", look.podium == "yes", html! { "Podium top " span id="best" { (look.best()) } }))
                    @if u.picture.is_some() { (shell::check("face", "yes", look.face == "yes", shell::text("My picture beside the title"))) }
                }
                noscript { button { "Show it" } }
            }
            div.panel.stack id="export" {
                @match &plan {
                    Ok((w, h)) if *w.max(h) <= most => {
                        div.row.between { span.dim { (number(*w as usize)) " × " (number(*h as usize)) " px" } a.btn.main href=(to) { "Download" } }
                        a.grid.wide[w > h] href=(to) { img src={ (to) "&preview=yes" } width="600" height=(u64::from(*h) * 600 / u64::from(*w)) alt="The ranking as a picture"; }
                    }
                    Ok((w, h)) => { p.bad { (number(*w as usize)) " × " (number(*h as usize)) " px is too tall for this kind of file, which ends at " (number(most as usize)) ". Try more columns, half the size, or PNG." } }
                    Err(e) => { p.dim { (e.message) } }
                }
                @if let Some(n) = wider {
                    p.dim { "Discord shrinks a picture until all of it fits on the screen, so a tall one gets hard to read. " a href={ "/ranker/" (id) "/share?" (with(&raw, "columns", &n.to_string())) } { "Use " (n) " columns" } " for one shaped like a screen." }
                }
            }
        }
        section.panel.stack {
            h2 { "As text" }
            p.dim { "With Markdown, which Discord, Reddit and GitHub show as headings and lists." }
            textarea.code id="text" rows="10" readonly aria-label="The ranking as text" { (b.markdown()) }
            div.row { button.main data-copy="#text" { "Copy" } a.btn href={ "/ranker/" (id) "/ranking.md" } { "Save it" } }
        }
    };
    Ok(page(&app, &u, "Export a ranking", At::Ranker, "stack", body))
}

// ---- Starting from ratings ----

async fn ratings(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Html> {
    let b = app.board(&u, id).await?;
    let v = View::parse(raw);
    let l = b.list(v.list).ok_or_else(|| Fail::missing("list"))?;
    let services = app.rating_services(&u).await?;
    let from = Service::parse(v.raw.get("from")).filter(|s| services.contains(s));
    let would = match from {
        Some(s) => Some((s, app.seed(&u, &b, l.id, s, false).await?)),
        None => None,
    };
    let body = html! {
        p { a href={ "/ranker/" (id) "?list=" (l.id) } { "‹ " (b.name) } }
        h1 { "Fill it from your ratings" }
        p { "Titles you rated go in the tiers of " b { (l.name) } ": a 10 in S, a 9 in A, an 8 in B, a 7 in C, a 6 in D, and the rest in F. What you ranked already stays where it is, and you can move everything afterwards." }
        @if services.is_empty() { div.panel.stack { p { "Link Trakt, Simkl or TMDB first, so that your ratings can be read." } p { a.btn.main href="/account/links" { "Linked accounts" } } } }
        @else {
            div.row { span.dim { "Ratings from" } @for s in &services { a.btn.on[from == Some(*s)] href={ "/ranker/" (id) "/ratings?list=" (l.id) "&from=" (s.name()) } { (s.label()) } } }
        }
        @if let Some((s, w)) = &would {
            section.panel.stack {
                @if w.placed() == 0 { p { @if w.rated == 0 { "You haven't rated anything at " (s.label()) "." } @else { "Everything you rated at " (s.label()) " is ranked here already." } } }
                @else {
                    h2 { (count(w.placed(), "title")) " to put in place" }
                    ul.lines { @for (t, n) in &w.tiers { li { b.grow { (t) } (number(*n)) } } }
                    p.dim { (count(w.added, "title")) " of these would be new on this board. " @if w.left > 0 { (number(w.left)) " are ranked or were taken off already, and are left alone." } }
                    form method="post" action={ "/ranker/" (id) "/ratings" } {
                        (csrf(&u))
                        input type="hidden" name="version" value=(b.version);
                        input type="hidden" name="list" value=(l.id);
                        input type="hidden" name="from" value=(s.name());
                        button.main { "Put them in place" }
                    }
                }
            }
        }
    };
    Ok(page(&app, &u, "From your ratings", At::Ranker, "narrow stack", body))
}

async fn seeded(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let b = same(&app, &p.user, id, &p.form).await?;
    let from = Service::parse(p.form.get("from")).ok_or_else(|| Fail::missing("service"))?;
    let list = p.form.number("list")?;
    app.seed(&p.user, &b, list, from, true).await?;
    Ok(Redirect::to(&format!("/ranker/{id}?list={list}")).into_response())
}

async fn markdown(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>) -> Res<Response> {
    let b = app.board(&u, id).await?;
    let kind = "text/markdown; charset=utf-8".to_string();
    Ok(([(header::CONTENT_TYPE, kind), (header::CONTENT_DISPOSITION, format!("attachment; {}", file(&b.name, "md")))], b.markdown())
        .into_response())
}

async fn backup_all(State(app): State<Arc<App>>, u: User) -> Res<Response> {
    super::account::save("distrakkl-rankings.json", &app.back_up_boards(&u).await?)
}

async fn backup(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>) -> Res<Response> {
    let b = app.board(&u, id).await?;
    let body =
        serde_json::to_vec_pretty(&app.back_up(&b).await?).map_err(|e| Fail::new(500, "The backup couldn't be written.").detail(e))?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; {}", file(&b.name, "json"))),
        ],
        body,
    )
        .into_response())
}
