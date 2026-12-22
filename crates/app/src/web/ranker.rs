//! The Ranker: boards of tiers, and the questions that help to fill them.

use super::{
    account::when,
    calendar::{genre_words, group, number, poster, words},
    names,
    shell::{self, At, act, ask, csrf, page},
    title,
};
use crate::{
    App, OwnColours,
    auth::{Fields, Posted, User, check_csrf, encode},
    drawing::dark,
    error::{Fail, Res},
    ranker::{Backup, Board, Item, List, Rules, colour_of},
};
use axum::{
    Extension, Router,
    extract::{Multipart, Path, RawQuery, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::place::{Answer, Range};
use maud::{Html, html};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/ranker", get(boards).post(make))
        .route("/ranker/start", get(start).post(started))
        .route("/ranker/restore", post(restore))
        .route("/ranker/{id}", get(show))
        .route("/ranker/{id}/do", post(change))
        .route("/ranker/{id}/sort", post(sort))
        .route("/ranker/{id}/tier/{tier}", get(one_tier))
        .route("/ranker/{id}/settings", get(settings))
        .route("/ranker/{id}/add", get(add).post(added))
        .route("/ranker/{id}/help", get(help).post(answer))
        .route("/ranker/{id}/picture.jpg", get(picture))
        .route("/ranker/{id}/ranking.md", get(markdown))
        .route("/ranker/{id}/backup.json", get(backup))
}

/// What part of a board is being looked at, as written in the page's address.
#[derive(Default)]
struct View {
    list: i64,
    rules: Rules,
    small: bool,
    raw: Fields,
}

impl View {
    fn parse(raw: Option<String>) -> Self {
        let raw = raw.unwrap_or_default();
        let raw = Fields(url::form_urlencoded::parse(raw.as_bytes()).into_owned().take(500).collect());
        let list = raw.get("list").parse().unwrap_or(0);
        Self { list, rules: rules(&raw), small: raw.get("size") == "small", raw }
    }

    /// The same view in an address.
    fn write(&self) -> String {
        let r = &self.rules;
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("list", &self.list.to_string());
        let kind = r.movie.map_or("", |m| if m { "films" } else { "shows" });
        let (from, to) = (r.from_year.map_or(String::new(), |y| y.to_string()), r.to_year.map_or(String::new(), |y| y.to_string()));
        let size = if self.small { "small" } else { "" };
        for (k, v) in [("kind", kind), ("genre", &r.genre), ("from", &from), ("to", &to), ("words", &r.words), ("size", size)] {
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

fn rules(f: &Fields) -> Rules {
    // Several boxes with one name are one choice.
    let list = |n: &str| f.all(n).map(str::trim).filter(|v| !v.is_empty()).collect::<Vec<_>>().join(",");
    let year = |n: &str| f.get(n).parse().ok().filter(|y| (1800..3000).contains(y));
    Rules {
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
    }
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
        div.row.between { h1 { "Your rankings" } a.btn.main href="/ranker/start" { "New ranking" } }
        @if all.is_empty() { div.panel.empty { p { "No rankings yet." } } }
        @else {
            ul.lines.panel { @for b in &all {
                li {
                    a.grow href={ "/ranker/" (b.id) } { b { (b.name) } } span.faint { (count(b.titles as usize, "title")) }
                    a.btn.small href={ "/ranker/" (b.id) "/settings" } { "Settings" }
                }
            } }
        }
        details.panel {
            summary { "Start from a saved file" }
            form.stack method="post" action="/ranker/restore" enctype="multipart/form-data" {
                (csrf(&u))
                label { "A board saved from its settings page" input type="file" name="file" accept="application/json,.json" required; }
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
    let body = html! {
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

/// Files come in a kind of form the usual check can't read, so it's done here.
async fn restore(State(app): State<Arc<App>>, u: User, headers: HeaderMap, mut form: Multipart) -> Res<Response> {
    let bad = |e: axum::extract::multipart::MultipartError| Fail::bad("The file didn't arrive whole.").detail(e);
    let (mut sent, mut body) = (String::new(), vec![]);
    while let Some(f) = form.next_field().await.map_err(bad)? {
        match f.name() {
            Some("csrf") => sent = f.text().await.map_err(bad)?,
            Some("file") => body = f.bytes().await.map_err(bad)?.to_vec(),
            _ => {}
        }
    }
    check_csrf(&app, &headers, &u, &sent)?;
    let file: Backup = serde_json::from_slice(&body).map_err(|_| Fail::bad("That isn't a board saved by Distrakkl."))?;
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
    Ok(coloured(page(&app, &u, &b.name, At::Ranker, "", board(&app, &u, &b, &v, None))))
}

fn tile(app: &App, i: &Item, chosen: bool) -> Html {
    let name = i.dated();
    html! {
        label.tile data-id={ (i.title) ":" (i.season) } title=(name) {
            input.sr type="radio" name="item" form="place" value={ (i.title) ":" (i.season) } aria-label=(name) checked[chosen];
            (poster(app.poster(&i.poster, 116).as_deref(), &i.name))
            @if i.season > 0 { b { "S" (i.season) } }
        }
    }
}

/// A board, which is also what comes back after something on it changed.
fn board(app: &App, u: &User, b: &Board, v: &View, chosen: Option<(i64, i64)>) -> Html {
    let Some(l) = b.list(v.list) else { return html! { p { "This board has no list." } } };
    let v = View { list: l.id, rules: v.rules.clone(), small: v.small, raw: Fields::default() };
    let (view, pool) = (v.write(), v.pool(b, l));
    let (to, sort) = (format!("/ranker/{}/do?{view}", b.id), format!("/ranker/{}/sort", b.id));
    let on = |i: &Item| chosen == Some((i.title, i.season));
    let years: BTreeSet<i64> = b.pool.iter().filter_map(|i| i.year).collect();
    html! {
        div id="board" data-version=(b.version) class=(if v.small { "small" } else { "" }) {
            div.row.moves {
                h1 { (b.name) }
                @if b.lists.len() > 1 { nav.row aria-label="Lists" { @for x in &b.lists { a.btn.small.on[x.id == l.id] href={ "/ranker/" (b.id) "?list=" (x.id) } { (x.name) " " span.faint { (x.ranked().len()) } } } } }
                span.grow {}
                @if !pool.is_empty() { a.btn.small.main href={ "/ranker/" (b.id) "/help?" (view) } { "Help me rank" } }
                a.btn.small href={ "/ranker/" (b.id) "/add" } { "Add titles" }
                a.btn.small href={ "/ranker/" (b.id) "/picture.jpg?list=" (l.id) } target="_blank" { "Picture" }
                a.btn.small href={ "/ranker/" (b.id) "/settings" } { "Settings" }
            }
            form.placing id="place" method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" {
                (csrf(u))
                input type="hidden" name="version" value=(b.version);
                div.row.centre { span.dim { "Put it in" } @for t in &l.tiers {
                    @let (r, g, bl) = colour_of(&t.colour);
                    button.small.colour.light[dark(r, g, bl)] name="to" value=(t.id) style={ "background:" (hex(&t.colour)) } { (t.name) }
                } }
                button.small name="do" value="details" { "Details" }
                button.small name="do" value="earlier" title="One place better" { "‹ Better" }
                button.small name="do" value="later" title="One place worse" { "Worse ›" }
                button.small name="do" value="ask" { "Help me rank it" }
                button.small name="do" value="pool" { "Back to the pool" }
                button.small.risky name="do" value="remove" { "Take it off" }
            }
            div.board {
                div {
                    div data-sort="tiers" data-url=(sort) data-handle="header" {
                        @for t in &l.tiers {
                            @let (r, g, bl) = colour_of(&t.colour);
                            section.tier data-id=(t.id) {
                                header.light[dark(r, g, bl)] style={ "background:" (hex(&t.colour)) } {
                                    div { span { (t.name) } a href={ "/ranker/" (b.id) "/tier/" (t.id) "?" (view) } hx-get={ "/ranker/" (b.id) "/tier/" (t.id) "?" (view) } hx-target="#panel" aria-label={ "Change the tier " (t.name) } { "Edit" } }
                                }
                                div.tiles data-sort=(t.id) data-group="tiles" data-url=(sort) { @for i in &t.items { (tile(app, i, on(i))) } }
                            }
                        }
                    }
                    form.row method="post" action=(to) hx-post=(to) hx-target="#board" hx-swap="outerHTML" {
                        (csrf(u))
                        input type="hidden" name="version" value=(b.version);
                        input.short name="name" maxlength="80" placeholder="New tier" aria-label="Name of a new tier" required;
                        button.small name="do" value="add-tier" { "Add a tier" }
                        a.btn.small href={ "/ranker/" (b.id) "?" (View { small: !v.small, list: l.id, rules: v.rules.clone(), raw: Fields::default() }.write()) } { @if v.small { "Bigger posters" } @else { "Smaller posters" } }
                    }
                }
                aside.panel.pool {
                    h2 { "Still to rank " span.dim { (number(pool.len())) @if pool.len() < b.pool.len() { " of " (number(b.pool.len())) } } }
                    form.stack.tight method="get" action={ "/ranker/" (b.id) } hx-get={ "/ranker/" (b.id) } hx-trigger="change, submit" hx-target="#board" hx-select="#board" hx-swap="outerHTML" hx-push-url="true" {
                        input type="hidden" name="list" value=(l.id);
                        @if v.small { input type="hidden" name="size" value="small"; }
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
                    div.tiles data-sort="pool" data-group="tiles" data-url=(sort) { @for i in &pool { (tile(app, i, on(i))) } }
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
            let (title, season) = item_id(f.get("id"))?;
            let tier = if to == "pool" { None } else { Some(f.number("to")?) };
            app.place(u, &b, title, season, tier, Some(at)).await?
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
    let mut chosen = None;
    match f.get("do") {
        // A button of a tier says only where to.
        "" => {
            let (t, s) = item()?;
            app.place(u, &b, t, s, Some(f.number("to")?), None).await?;
        }
        what @ ("earlier" | "later") => {
            let (t, s, tier, at) = nudge(what == "earlier")?;
            app.place(u, &b, t, s, Some(tier), Some(at)).await?;
            chosen = Some((t, s));
        }
        "pool" => {
            let (t, s) = item()?;
            app.place(u, &b, t, s, None, None).await?;
        }
        "remove" => {
            let (t, s) = item()?;
            app.remove_item(u, &b, t, s).await?;
        }
        "restore" => {
            let (t, s) = item()?;
            app.restore_item(u, &b, t, s).await?;
        }
        "details" => {
            let (t, _) = item()?;
            if !p.part {
                return Ok(Redirect::to(&format!("/title/{t}")).into_response());
            }
            let d = title::panel(u, &app.details(u, t).await?, true, true);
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
            app.save_list(u, &b, list()?, f.get("name"), &rules(f)).await?;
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
    Ok(coloured(board(&app, u, &app.board(u, id).await?, &v, chosen)))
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

// ---- Settings ----

async fn settings(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>) -> Res<Response> {
    let b = app.board(&u, id).await?;
    let removed = app.removed_items(&u, id).await?;
    let to = to_plain(id);
    let version = b.version.to_string();
    let networks: BTreeSet<String> = b.items().map(|i| i.network.to_lowercase()).filter(|n| !n.is_empty()).collect();
    let networks: Vec<(String, String)> = networks.into_iter().map(|n| (n.clone(), n)).collect();
    let body = html! {
        p { a href={ "/ranker/" (id) } { "‹ " (b.name) } }
        h1 { "Settings" }
        div.cols data-version=(b.version) {
            section.panel.stack {
                h2 { "The board" }
                form.row method="post" action=(to) { (csrf(&u)) input type="hidden" name="version" value=(version); input.grow name="name" value=(b.name) maxlength="80" aria-label="Name" required; button name="do" value="rename" { "Rename" } }
                form.row method="post" action=(to) { (csrf(&u)) input type="hidden" name="version" value=(version); input.grow name="name" value={ "Copy of " (b.name) } maxlength="80" aria-label="Name of the copy" required; button name="do" value="copy" { "Make a copy" } }
                div.row {
                    a.btn.small href={ "/ranker/" (id) "/ranking.md" } { "Save as text" }
                    a.btn.small href={ "/ranker/" (id) "/backup.json" } { "Save a backup" }
                    (ask(&u, &to, &[("do", "delete"), ("version", &version)], "Delete", "The board and its ranking are gone for good.", "Delete it"))
                }
            }
            @if !removed.is_empty() {
                section.panel.stack {
                    h2 { "Taken off" }
                    p.dim { "Kept for 30 days." }
                    ul.lines { @for r in &removed {
                        li { span.grow { (r.item.dated()) br; span.faint { (when(&u, r.at)) } } (act(&u, &to, &[("do", "restore"), ("version", &version), ("item", &format!("{}:{}", r.item.title, r.item.season))], "small", "Put back")) }
                    } }
                }
            }
        }
        section.stack {
            h2 { "Lists" }
            p.dim { "Each list has its own tiers. They share one pool, and a list's rules decide which of its titles it offers. Rules never move what's ranked already." }
            @if b.lists.len() > 1 { p.faint { "Drag them by their names to change their order." } }
            div.stack data-sort="lists" data-handle="summary" data-url={ "/ranker/" (id) "/sort" } { @for l in &b.lists {
                @let f = l.rules.filter();
                details.panel data-id=(l.id) open[b.lists.len() == 1] {
                    summary { b { (l.name) } " " span.faint { (count(l.ranked().len(), "title")) ", " (count(l.tiers.len(), "tier")) @if !l.rules.is_empty() { ", with rules" } } }
                    form.stack method="post" action=(to) {
                        (csrf(&u))
                        input type="hidden" name="version" value=(version);
                        input type="hidden" name="list" value=(l.id);
                        label { "Name" input name="name" value=(l.name) maxlength="80" required; }
                        div.row {
                            label { "Offers" select name="kind" {
                                option value="" { "Shows and films" }
                                option value="shows" selected[l.rules.movie == Some(false)] { "Shows only" }
                                option value="films" selected[l.rules.movie == Some(true)] { "Films only" }
                            } }
                            label { "From year" input type="number" name="from" min="1870" max="2100" value=[l.rules.from_year]; }
                            label { "To year" input type="number" name="to" min="1870" max="2100" value=[l.rules.to_year]; }
                            label.grow { "With these words in the title" input name="words" value=(l.rules.words) maxlength="100"; }
                        }
                        div.filters {
                            (group("Genre", "genre", &f.genre, &genre_words()))
                            (group("Language", "language", &f.language, &words(names::LANGUAGES)))
                            (group("Country", "country", &f.country, &words(names::COUNTRIES)))
                            (group("Network", "network", &f.network, &networks))
                        }
                        p { button.main name="do" value="save-list" { "Save this list" } }
                    }
                    @if b.lists.len() > 1 { (ask(&u, &to, &[("do", "remove-list"), ("version", &version), ("list", &l.id.to_string())], "Remove", "Its tiers go, and its titles return to the pool.", "Remove it")) }
                }
            } }
            form.row method="post" action=(to) { (csrf(&u)) input type="hidden" name="version" value=(version); input.short name="name" placeholder="New list" aria-label="Name of a new list" maxlength="80" required; button name="do" value="add-list" { "Add a list" } }
        }
    };
    Ok(page(&app, &u, "Ranking settings", At::Ranker, "mid stack", body).into_response())
}

// ---- Adding titles ----

async fn add(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Html> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let f = View::parse(raw).raw;
    let (q, what) = (f.get("q"), if f.get("what").is_empty() { "shows" } else { f.get("what") });
    let on: BTreeSet<(i64, i64)> = b.items().map(|i| (i.title, i.season)).collect();
    // Each choice: its identity, picture, name, and a word about it.
    let mut found: Vec<((i64, i64), String, String, String)> = vec![];
    let mut note = None;
    if q.is_empty() {
        for s in app.seen_titles(&u, what, f.get("year").parse().ok(), f.get("all").is_empty()).await? {
            found.push(((s.item.title, s.item.season), s.item.poster.clone(), s.item.dated(), when(&u, s.last_seen)));
        }
    } else {
        let (titles, problem) = app.search(q).await?;
        note = problem;
        let ids: Vec<i64> = titles.iter().map(|t| t.id).collect();
        let mut seasons: HashMap<i64, Vec<i64>> = HashMap::new();
        for r in app.about("SELECT title, number FROM season WHERE title IN ({}) AND number > 0 ORDER BY title, number", &ids).await? {
            seasons.entry(r.int(0)).or_default().push(r.int(1));
        }
        for t in &titles {
            let name = t.year.map_or(t.name.clone(), |y| format!("{} ({y})", t.name));
            found.push(((t.id, 0), t.poster.clone(), name, if t.movie { "Film" } else { "Whole show" }.into()));
            for n in seasons.get(&t.id).into_iter().flatten() {
                found.push(((t.id, *n), t.poster.clone(), t.name.clone(), format!("Season {n}")));
            }
        }
    }
    let known = found.len();
    found.retain(|x| !on.contains(&x.0));
    let kinds = [("shows", "Shows"), ("seasons", "Seasons"), ("films", "Films")];
    let body = html! {
        p { a href={ "/ranker/" (id) } { "‹ " (b.name) } }
        h1 { "Add titles" }
        form.row method="get" { input.grow type="search" name="q" value=(q) maxlength="100" placeholder="Any show or film" aria-label="Any show or film"; button { "Search" } }
        form.row method="get" {
            span.dim { "Or from what you've watched:" }
            select.short name="what" aria-label="What" { @for (k, label) in kinds { option value=(k) selected[k == what] { (label) } } }
            input.short type="number" name="year" min="1950" max="2100" value=(f.get("year")) placeholder="Any year" aria-label="Last watched in";
            (shell::check("all", "yes", !f.get("all").is_empty(), shell::text("Also unfinished ones")))
            button { "Show" }
        }
        @if let Some(n) = note { p.bad { (n) } }
        @if found.is_empty() { p.panel.dim { @if known > 0 { "All of those are on the board already." } @else { "Nothing found." } } }
        @else {
            form.stack method="post" action={ "/ranker/" (id) "/add" } {
                (csrf(&u))
                input type="hidden" name="version" value=(b.version);
                div.row { button.main name="do" value="some" { "Add the ticked ones" } @if q.is_empty() { button name="do" value="all" { "Add all " (number(found.len())) } } }
                ul.lines.panel { @for ((t, s), p, name, about) in &found {
                    @let key = format!("{t}:{s}");
                    li { input type="checkbox" name="pick" value=(key) id={ "p" (key) }; (poster(app.poster(p, 84).as_deref(), name)) label.grow for={ "p" (key) } { span { (name) } span.faint { (about) } } }
                    @if q.is_empty() { input type="hidden" name="every" value=(key); }
                } }
            }
        }
    };
    Ok(page(&app, &u, "Add titles", At::Ranker, "mid stack", body))
}

async fn added(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let b = same(&app, &p.user, id, &p.form).await?;
    let which = if p.form.get("do") == "all" { "every" } else { "pick" };
    let picks = p.form.all(which).map(item_id).collect::<Res<Vec<_>>>()?;
    if picks.is_empty() {
        return Err(Fail::bad("Tick at least one title."));
    }
    app.add_items(&p.user, &b, &picks).await?;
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
            form.panel.row method="post" action=(to) {
                (hidden)
                input type="hidden" name="item" value={ (i.title) ":" (i.season) };
                input type="hidden" name="was" value=(v.raw.get("was"));
                span.grow { b { (i.name) } " is number " (n) ", in " (t.name) "." }
                button.small name="do" value="undo" { "Undo" }
            }
        }
    };
    let back = html! { p { a href={ "/ranker/" (id) "?" (view) } { "‹ " (b.name) } } };
    let Some((title, season)) = me else {
        let body = html! { (back) (done) div.panel.empty { h2 { "That's all of them" } a.btn.main href={ "/ranker/" (id) "?" (view) } { "See the ranking" } } };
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
    let side = |i: &Item| {
        html! {
            a.stack.tight href={ "/title/" (i.title) } hx-get={ "/title/" (i.title) } hx-target="#panel" title="See its details" { (poster(app.poster(&i.poster, 440).as_deref(), &i.name)) h2 { (i.name) } span.faint { @if let Some(y) = i.year { (y) } } }
        }
    };
    let answer =
        |a: &str, key: &str, class: &str, label: Html| html! { button class=(class) name="do" value=(a) data-key=(key) { (label) } };
    let body = html! {
        (back)
        (done)
        form.panel.stack method="post" action=(to) {
            (hidden)
            input type="hidden" name="item" value=(key);
            input type="hidden" name="so" value=(write_trail(&ranges));
            @if let Some(t) = tier { input type="hidden" name="tier" value=(t); }
            @if let Some(other) = &q.against {
                h1.centre { "Which was better?" }
                div.duel {
                    div.stack { (side(&q.item)) div { (answer("better", "ArrowLeft", "main", html! { "This one" })) } }
                    div.stack { span.dim { "or" } (answer("same", "ArrowDown", "small", html! { "Too close to call" })) }
                    div.stack { (side(other)) div { (answer("worse", "ArrowRight", "main", html! { "This one" })) } }
                }
                p.dim.centre { @if q.left == 1 { "Last question for this one." } @else { "At most " (q.left) " questions for this one." } " The arrow keys work too." }
            } @else {
                h1.centre { "Where does it go?" }
                div.duel.one { (side(&q.item)) }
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
        }
        p.faint.centre { (count(pool.len(), "title")) " left in the pool." }
    };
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

// ---- Taking it elsewhere ----

/// A name that is safe in a header and on any disk.
fn file(name: &str, ending: &str) -> String {
    let plain: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(60).collect();
    let plain = plain.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    format!("filename=\"{}.{ending}\"", if plain.is_empty() { "ranking" } else { &plain })
}

async fn picture(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, RawQuery(raw): RawQuery) -> Res<Response> {
    app.watch_proxy();
    let b = app.board(&u, id).await?;
    let l = b.list(View::parse(raw).list).ok_or_else(|| Fail::missing("list"))?;
    let body = app.draw_list(&u, &b.name, l).await?;
    Ok((
        [(header::CONTENT_TYPE, "image/jpeg".to_string()), (header::CONTENT_DISPOSITION, format!("inline; {}", file(&b.name, "jpg")))],
        body,
    )
        .into_response())
}

async fn markdown(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>) -> Res<Response> {
    let b = app.board(&u, id).await?;
    let kind = "text/markdown; charset=utf-8".to_string();
    Ok(([(header::CONTENT_TYPE, kind), (header::CONTENT_DISPOSITION, format!("attachment; {}", file(&b.name, "md")))], b.markdown())
        .into_response())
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
