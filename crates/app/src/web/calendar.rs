//! The calendar: what airs, day by day.
//!
//! The whole state of a page is in its address, so any page can be bookmarked, and no script is
//! needed to change it.

use super::{
    assets::{self, icon},
    names,
    shell::{self, At, Bar, csrf, page, page_with},
};
use crate::{
    App,
    auth::{Posted, User, encode, safe_next},
    calendar::{Ask, Card, Found, Kind, Mark, Tally, parse_query, write_query},
    error::{Fail, Res},
};
use axum::{
    Router,
    extract::{Path, RawQuery, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::{
    day,
    filter::{Filter, Rule, UNKNOWN},
};
use maud::{Html, html};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, atomic::Ordering::Relaxed},
};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/calendar", get(show))
        .route("/calendar/filter", post(save_filter))
        .route("/calendar/filters", get(filters))
        .route("/calendar/fact", get(fact))
        .route("/calendar/look", post(look))
        .route("/calendar/changed", get(changed))
        .route("/calendar/send", get(send).post(sent))
        .route("/calendar/views", post(save_view))
        .route("/calendar/views/remove", post(remove_view))
        .route("/calendar/start", get(start).post(started))
        .route("/calendar/start/effect", get(effect))
        .route("/calendar/feeds", get(feeds).post(make_feed))
        .route("/calendar/feeds/remove", post(remove_feed))
        .route("/feed/{secret}", get(feed))
        .route("/mark", post(mark))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Day,
    Week,
    Month,
}

/// The state of a page, read from its address.
struct Q {
    kind: Kind,
    /// Any day of the day, week or month being shown.
    on: i64,
    view: View,
    filter: Filter,
    /// The filter is this address's own and not the person's usual one.
    own: bool,
    /// What the person hid is shown too.
    hidden: bool,
    /// What the filter leaves out is shown too.
    left_out: bool,
    /// The title someone came here for.
    find: Option<i64>,
}

impl Q {
    fn read(raw: &str, u: &User) -> Self {
        let pairs: Vec<(String, String)> = url::form_urlencoded::parse(raw.as_bytes()).into_owned().take(500).collect();
        let get = |n: &str| pairs.iter().find(|p| p.0 == n).map(|p| p.1.as_str());
        let kind = get("kind").and_then(Kind::parse).or(Kind::parse(&u.prefs.start)).unwrap_or(Kind::Premieres);
        let own = get("own").is_some();
        let filter = Filter::parse(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        let view = match get("view") {
            Some("day") => View::Day,
            Some("week") => View::Week,
            Some("month") => View::Month,
            _ if kind.by_month() => View::Month,
            _ => View::Day,
        };
        let month = get("month").and_then(day::parse_month).map(day::month_start);
        let today = u.today();
        // A month's address leads to today when today is in it.
        let month = month.map(|m| if day::month_of(m) == day::month_of(today) { today } else { m });
        let on = get("day").and_then(day::parse).or(month).unwrap_or(today).clamp(today - 40_000, today + 4_000);
        Self {
            kind,
            on,
            view,
            own: own || !filter.is_empty(),
            filter: if own || !filter.is_empty() { filter } else { u.prefs.usual(kind == Kind::Movies) },
            hidden: get("hidden").is_some(),
            left_out: get("left_out").is_some(),
            find: get("find").and_then(|f| f.parse().ok()),
        }
    }

    fn span(&self) -> (i64, i64) {
        match self.view {
            View::Day => (self.on, self.on),
            View::Week => (self.on, self.on + 6),
            View::Month => {
                let m = day::month_of(self.on);
                (day::month_start(m), day::month_start(m + 1) - 1)
            }
        }
    }

    fn ask(&self) -> Ask {
        let (from, to) = self.span();
        Ask { hidden: self.hidden, left_out: self.left_out, find: self.find, ..Ask::new(self.kind, from, to, self.filter.clone()) }
    }

    /// The address of this page with something changed.
    fn to(&self, kind: Kind, view: Option<View>, on: i64) -> String {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("kind", kind.slug());
        let usual = if kind.by_month() { View::Month } else { View::Day };
        let view = view.unwrap_or(usual);
        if view != usual {
            q.append_pair(
                "view",
                match view {
                    View::Day => "day",
                    View::Week => "week",
                    View::Month => "month",
                },
            );
        }
        if view == View::Month {
            q.append_pair("month", &day::month_name(day::month_of(on)));
        } else {
            q.append_pair("day", &day::date(on).to_string());
        }
        if self.hidden {
            q.append_pair("hidden", "yes");
        }
        if self.left_out {
            q.append_pair("left_out", "yes");
        }
        if self.own {
            q.append_pair("own", "1");
            q.extend_pairs(self.filter.pairs());
        }
        format!("/calendar?{}", q.finish())
    }

    fn here(&self) -> String {
        self.to(self.kind, Some(self.view), self.on)
    }

    /// The same address for another page about this one.
    fn at(&self, page: &str) -> String {
        self.here().replacen("/calendar?", &format!("/calendar/{page}?"), 1)
    }

    /// The same page with the person's usual filter.
    fn usual(&self) -> String {
        Self { filter: Filter::default(), own: false, left_out: false, ..*self }.here()
    }

    fn films(&self) -> bool {
        self.kind == Kind::Movies
    }

    fn month(&self) -> i64 {
        day::month_of(self.on)
    }
}

async fn show(State(app): State<Arc<App>>, u: User, RawQuery(raw): RawQuery) -> Res<Response> {
    if !u.prefs.seen.contains("calendar") {
        return Ok(Redirect::to("/calendar/start").into_response());
    }
    app.watch_proxy();
    let q = Q::read(raw.as_deref().unwrap_or(""), &u);
    let since = app.last_look(&u).await?;
    let written = app.written.load(Relaxed);
    let mut found = app.calendar(&u, &Ask { since, ..q.ask() }).await?;
    let overview = overview_of(&q);
    if !overview {
        app.dress(&u, &mut found.cards).await?;
    }
    // Only a whole month with the usual filter can be compared with the last time.
    let counted = q.view == View::Month && !q.own && !q.hidden && !q.left_out && q.find.is_none();
    let tallies = if counted { app.tallies(&u, q.kind, q.month()).await? } else { vec![] };
    if counted {
        app.note_tally(&u, q.kind, q.month(), found.titles() as i64, &tallies).await?;
    }
    let send = !overview && found.cards.iter().any(|c| c.mark == Mark::Watching) && !app.servers_of(&u).await?.is_empty();
    let bar = Bar {
        lead: moves(&q, u.today()),
        controls: html! { (kinds(&q)) (looks(&u, &q, &app.views(&u).await?)) },
        count: html! { "📊 " (number(found.titles())) },
        acts: html! {
            (filter_pill(&u, &q))
            @let with = Q { hidden: !q.hidden, filter: q.filter.clone(), ..q };
            a.pill.on[!q.hidden] href=(with.here()) title=(if q.hidden { "Leave out what you hid" } else { "Show what you hid as well" }) { @if q.hidden { (shell::label("👁️", "Showing all")) } @else { (shell::label("🚫", "Hiding")) } }
            @if send { a.pill href=(q.at("send")) { (shell::label("📥", "Add all")) } }
            details.menu {
                summary.pill { (shell::label("🔗", "Share")) }
                div {
                    a href={ "/shares?kind=" (q.kind.slug()) } { "🔗 Share a page" }
                    a href={ "/calendar/feeds?" (write_query(q.kind, &q.filter)) } { "🗓️ Subscribe in another calendar" }
                }
            }
        },
    };
    let body = html! {
        @if q.view != View::Week && !overview { (strip_of(&q, &found)) }
        // Asks now and then whether anything was added or moved since the page was made.
        div hx-get={ (q.at("changed")) "&was=" (found.version) "&written=" (written) } hx-trigger="every 60s" hx-swap="outerHTML" {}
        @if q.find.is_some_and(|f| !found.cards.iter().any(|c| c.title == f)) { p.panel { "That title isn't on this calendar." } }
        @if q.left_out { p.panel.row { span.grow { "Showing what your filter leaves out as well." } a.btn.small href=(Q { left_out: false, filter: q.filter.clone(), ..q }.here()) { "Leave it out again" } } }
        @if overview { (month_grid(&q, &found, u.today())) } @else { (days(&u, &q, &found)) (stats(&u, &q, &found, &tallies)) }
    };
    Ok(page_with(&app, &u, q.kind.label(), At::Calendar, if q.hidden { "cal" } else { "cal hiding" }, bar, body).into_response())
}

/// What is being looked at, with the way to what comes before and after it. Pressing the title
/// leads to any other month or day.
fn moves(q: &Q, today: i64) -> Html {
    let (kind, view) = (q.kind, Some(q.view));
    let step = |n: i64| match q.view {
        View::Day => q.on + n,
        View::Week => q.on + n * 7,
        View::Month => {
            let m = q.month() + n;
            if m == day::month_of(today) { today } else { day::month_start(m) }
        }
    };
    let (title, short, what) = match q.view {
        View::Day => (long(q.on), brief(q.on), "day"),
        View::Week => (format!("{} to {}", brief(q.on), brief(q.on + 6)), brief(q.on), "week"),
        View::Month => (day::month_label(q.month()), day::date(q.on).strftime("%b %Y").to_string(), "month"),
    };
    let january = q.month() - q.month().rem_euclid(12);
    let title = html! {
        details.menu.jump {
            summary title={ "Go to another " (what) } { h1 { span.words { (title) } span.short aria-hidden="true" { (short) } } }
            div {
                div.steps { a.step href=(q.to(kind, view, day::month_start(q.month() - 12))) aria-label="A year earlier" { (icon("left")) } b { (day::date(q.on).year()) } a.step href=(q.to(kind, view, day::month_start(q.month() + 12))) aria-label="A year later" { (icon("right")) } }
                div.months {
                    @for m in january..january + 12 {
                        @let to = if m == day::month_of(today) { today } else { day::month_start(m) };
                        a.on[m == q.month()] href=(q.to(kind, view, to)) { (day::date(day::month_start(m)).strftime("%b").to_string()) }
                    }
                }
                @if q.view != View::Month {
                    form.row method="get" action="/calendar" {
                        input type="hidden" name="kind" value=(kind.slug());
                        @if q.own { input type="hidden" name="own" value="1"; @for (n, v) in q.filter.pairs() { input type="hidden" name=(n) value=(v); } }
                        input type="hidden" name="view" value=(if q.view == View::Day { "day" } else { "week" });
                        input.grow type="date" name="day" value=(day::date(q.on)) required aria-label="Day";
                        button.small { "Go" }
                    }
                }
                a.today href=(q.to(kind, view, today)) { "Today" }
            }
        }
    };
    shell::steps(&q.to(kind, view, step(-1)), title, &q.to(kind, view, step(1)), what)
}

fn kinds(q: &Q) -> Html {
    html! {
        details.menu.left {
            summary.pill.arrow { (shell::label("📡", q.kind.label())) }
            nav aria-label="Which calendar" { @for (k, _, label) in Kind::EVERY { a href=(q.to(k, None, q.on)) aria-current=[(k == q.kind).then_some("page")] { (label) } } }
        }
    }
}

/// The calendar with every episode shows a month as a grid of numbers.
fn overview_of(q: &Q) -> bool {
    q.kind == Kind::All && q.view == View::Month
}

/// The numbers of a month's days, each with where it leads if there is something to see. It
/// slides away once someone scrolls, and comes back when they point at the top of the page.
pub fn strip(month: i64, on: Option<i64>, to: impl Fn(i64) -> Option<String>) -> Html {
    html! {
        div.peek {}
        nav.strip aria-label="Days" {
            @for d in day::month_start(month)..day::month_start(month + 1) {
                @let n = day::date(d).day();
                @match to(d) { Some(a) => a.on[on == Some(d)] href=(a) title=(long(d)) { (n) }, None => span { (n) } }
            }
        }
    }
}

fn strip_of(q: &Q, found: &Found) -> Html {
    let some: BTreeSet<i64> = found.cards.iter().map(|c| c.day).collect();
    if q.view == View::Day {
        return strip(q.month(), Some(q.on), |d| Some(q.to(q.kind, Some(View::Day), d)));
    }
    strip(q.month(), None, |d| some.contains(&d).then(|| format!("#d{d}")))
}

/// How much there is and what isn't shown, in a corner of the page. On a phone it opens from a button.
fn stats(u: &User, q: &Q, found: &Found, earlier: &[Tally]) -> Html {
    let shown: BTreeMap<i64, Mark> = found.cards.iter().filter(|c| c.left_out.is_none()).map(|c| (c.title, c.mark)).collect();
    let watching = shown.values().filter(|m| **m == Mark::Watching).count();
    let total = shown.values().filter(|m| **m != Mark::Hidden).count();
    let left: usize = found.left_out.values().sum();
    let why: Vec<String> = found.left_out.iter().map(|(w, n)| format!("{} by {}", number(*n), names::why(w))).collect();
    let before: Vec<&Tally> = earlier.iter().filter(|t| t.day != u.today()).collect();
    html! {
        button.pill.stats-pill type="button" popovertarget="stats" { "📊 " b { (number(total)) } }
        aside.stats id="stats" popover="auto" aria-label="What this calendar holds" {
            p { span { "📺 Total:" } b { (number(total)) } }
            @if let Some(t) = before.first() {
                @match total as i64 - t.titles {
                    0 => p.same { "✅ As many as " (brief(t.day)) },
                    d if d > 0 => p.good { "📈 +" (d) " since " (brief(t.day)) },
                    d => p.bad { "📉 " (d) " since " (brief(t.day)) },
                }
            }
            hr;
            p { span { "👀 Watching:" } b { (number(watching)) } }
            @if found.hidden > 0 { p { span { "🚫 Hidden:" } b { (number(found.hidden)) } } }
            @if left > 0 { p.bad title=(why.join(", ")) { a href=(q.at("filters")) hx-get=(q.at("filters")) hx-target="#panel" { "🎚️ Filtered:" } b { (number(left)) } } }
            @if before.len() > 1 { hr; div.history { "History:" @for t in before.iter().take(5) { p { span { (brief(t.day)) } span { (number(t.titles as usize)) " items" } } } } }
        }
    }
}

/// How the calendar looks, which one opens first, and the views someone saved.
fn looks(u: &User, q: &Q, views: &[crate::calendar::View]) -> Html {
    let act = |name: &str, value: &str, label: &str, on: bool| {
        shell::act(u, "/calendar/look", &[(name, value)], if on { "small on" } else { "small" }, label)
    };
    html! {
        details.menu.left {
            summary.pill { (shell::label("🎛️", "View")) }
            div.view {
                span { "🎬 Cards" }
                div.row { (act("cards", "beside", "Poster beside", !u.prefs.posters)) (act("cards", "posters", "Poster only", u.prefs.posters)) }
                @if matches!(q.kind, Kind::All | Kind::Watching) {
                    span { "🗓️ Show a" }
                    div.row { @for (v, name) in [(View::Day, "Day"), (View::Week, "Week"), (View::Month, "Month")] { a.btn.small.on[v == q.view] href=(q.to(q.kind, Some(v), q.on)) { (name) } } }
                }
                span { "🏁 Start with" }
                div { @if u.prefs.start == q.kind.slug() { "This one" } @else { (act("start", q.kind.slug(), &format!("Always {}", q.kind.label().to_lowercase()), false)) } }
                span { "🌐 Time zone" }
                a href="/account?tab=preferences" { (u.zone_name) }
                span { "⭐ Views" }
                div.stack.tight {
                    @for v in views {
                        div.row { a.grow href={ "/calendar?own=1&" (v.query) } { (v.name) } (shell::act(u, "/calendar/views/remove", &[("id", &v.id.to_string())], "small plain", "✕")) }
                    }
                    form.row method="post" action="/calendar/views" {
                        (csrf(u))
                        input type="hidden" name="query" value=(write_query(q.kind, &q.filter));
                        input.grow name="name" placeholder="Save this one as" aria-label="Name for this view" maxlength="60" required;
                        button.small { "Save" }
                    }
                }
            }
        }
    }
}

fn filter_pill(u: &User, q: &Q) -> Html {
    let on = !q.filter.is_empty();
    let paused = u.prefs.paused && !q.own;
    let to = q.at("filters");
    html! { a.pill.on[on].paused[paused] href=(to) hx-get=(to) hx-target="#panel" title=(if paused { "Your filter is switched off" } else { "What this calendar leaves out" }) { (shell::label("🎚️", if on { "Filtered" } else { "Filters" })) } }
}

async fn look(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let mut prefs = p.user.prefs.clone();
    if p.form.has("cards") {
        prefs.posters = p.form.get("cards") == "posters";
    }
    if p.form.has("paused") {
        prefs.paused = p.form.get("paused") == "yes";
    }
    if let Some(k) = Kind::parse(p.form.get("start")) {
        prefs.start = k.slug().into();
    }
    app.save_prefs(&p.user, &prefs).await?;
    Ok(p.done())
}

async fn changed(State(app): State<Arc<App>>, u: User, RawQuery(raw): RawQuery) -> Res<Response> {
    let raw = raw.unwrap_or_default();
    let get = |n: &str| url::form_urlencoded::parse(raw.as_bytes()).find(|p| p.0 == n).map(|p| p.1.into_owned()).unwrap_or_default();
    let same = get("written") == app.written.load(Relaxed).to_string();
    let q = Q::read(&raw, &u);
    if same || app.calendar(&u, &q.ask()).await?.version.to_string() == get("was") {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    Ok(html! { p.panel.row role="status" { "Something here has been added or moved since you opened this page." a.btn.small.main href=(q.here()) { "Show it" } } }.into_response())
}

// ---- Filtering by something seen on a card ----

/// The page someone was on when they pressed something, if it was a calendar.
fn came_from(headers: &HeaderMap, app: &App) -> String {
    let from = headers.get("hx-current-url").or(headers.get(header::REFERER)).and_then(|v| v.to_str().ok()).unwrap_or("");
    from.strip_prefix(&app.cfg.link("/calendar?")).unwrap_or("").split('#').next().unwrap_or("").to_string()
}

/// A fact on a card that was pressed, now with what can be done about it.
async fn fact(State(app): State<Arc<App>>, u: User, headers: HeaderMap, RawQuery(raw): RawQuery) -> Res<Html> {
    let raw = raw.unwrap_or_default();
    let (name, value) = url::form_urlencoded::parse(raw.as_bytes()).into_owned().next().unwrap_or_default();
    let value = value.to_lowercase();
    let q = Q::read(&came_from(&headers, &app), &u);
    let kind = if q.kind == Kind::Watching { Kind::Premieres } else { q.kind };
    // 1 lets only this through, -1 keeps it out, 0 forgets about it.
    let with = |mut f: Filter, way: i8| {
        let r = f.rule_mut(&name)?;
        r.only.remove(&value);
        r.never.remove(&value);
        match way {
            1 => drop(r.only.insert(value.clone())),
            -1 => drop(r.never.insert(value.clone())),
            _ => {}
        }
        Some(f)
    };
    let base = if q.own { q.filter.clone() } else { u.prefs.kept(kind == Kind::Movies) };
    let (Some(only), Some(out), Some(neither)) = (with(q.filter.clone(), 1), with(base.clone(), -1), with(base.clone(), 0)) else {
        return Err(Fail::missing("such filter"));
    };
    let to = |filter: Filter| Q { filter, own: true, kind, view: if kind == q.kind { q.view } else { View::Month }, ..q }.here();
    // Someone looking through a filter of the moment changes that one, anyone else the one they keep.
    let change = |f: Filter, class: &str, label: &str| {
        if q.own {
            html! { a class=(class) href=(to(f)) { (label) } }
        } else {
            html! {
                form method="post" action="/calendar/filter" hx-post="/calendar/filter" hx-target="main" hx-select="main" hx-select-oob="#top" hx-swap="outerHTML show:none" {
                    (csrf(&u))
                    input type="hidden" name="query" value=(write_query(kind, &f));
                    input type="hidden" name="stay" value="yes";
                    button class=(class) { (label) }
                }
            }
        }
    };
    let offer = html! {
        (change(out, "out", "🚫 Filter it out"))
        a.only href=(to(only)) { "✅ Show only this" }
        @if neither != base { (change(neither, "undo", "↩️ Stop filtering by it")) }
    };
    let label = names::fact(&name, &value);
    if headers.contains_key("hx-request") {
        return Ok(html! { h3 { (label) } (offer) });
    }
    let body = html! { div.panel.stack { h2 { (label) } div.row.offers { (offer) } p.faint { "Titles you are watching, or have watched before, are always shown." } } };
    Ok(page(&app, &u, &label, At::Calendar, "narrow stack", body))
}

// ---- Sending a whole month to Sonarr and friends ----

/// What someone is watching that's on this page, and which of their servers could take it.
async fn to_send(app: &Arc<App>, u: &User, raw: &str) -> Res<(Q, Vec<(i64, String, bool)>)> {
    let q = Q::read(raw, u);
    let found = app.calendar(u, &Ask { mine: true, hidden: false, ..q.ask() }).await?;
    let mut once = BTreeSet::new();
    let titles = found.cards.into_iter().filter(|c| c.mark == Mark::Watching && once.insert(c.title));
    Ok((q, titles.map(|c| (c.title, c.name, c.movie)).collect()))
}

async fn send(State(app): State<Arc<App>>, u: User, RawQuery(raw): RawQuery) -> Res<Html> {
    let raw = raw.unwrap_or_default();
    let (q, titles) = to_send(&app, &u, &raw).await?;
    let servers = app.servers_of(&u).await?;
    let body = html! {
        p { a href=(q.here()) { "‹ Back" } }
        h1 { "Add what you're watching" }
        p { "Everything on " (q.kind.label().to_lowercase()) " for " (day::month_label(day::month_of(q.on))) " that you marked as watching. Nothing is sent until you press a button. What a server has already is left alone." }
        @if servers.is_empty() { p.panel { "You haven't connected a server. " a href="/account/servers" { "Connect one" } } }
        @for s in &servers {
            @let mine: Vec<_> = titles.iter().filter(|t| s.takes(t.2)).collect();
            section.panel.stack {
                h2 { (s.label()) }
                @if mine.is_empty() { p.dim { "Nothing here is for " (s.label()) "." } }
                @else {
                    p { (mine.iter().map(|t| t.1.as_str()).collect::<Vec<_>>().join(", ")) }
                    form method="post" action="/calendar/send" {
                        (csrf(&u))
                        input type="hidden" name="page" value=(raw);
                        input type="hidden" name="server" value=(s.name());
                        button.main { "Add " (number(mine.len())) (if mine.len() == 1 { " title" } else { " titles" }) " to " (s.label()) }
                    }
                }
            }
        }
    };
    Ok(page(&app, &u, "Add what you're watching", At::Calendar, "narrow stack", body))
}

async fn sent(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let kind = crate::libraries::Kind::parse(p.form.get("server"))?;
    let (q, titles) = to_send(&app, &p.user, p.form.get("page")).await?;
    let ids: Vec<i64> = titles.iter().filter(|t| kind.takes(t.2)).map(|t| t.0).collect();
    let done = app.send_all(&p.user, kind, &ids).await?;
    // What is wrong with the server itself is said once, not for each title.
    let same = done.len() > 1 && done.iter().all(|s| !s.done && s.said == done[0].said);
    let body = html! {
        h1 { (kind.label()) }
        ul.lines.panel { @for s in done.iter().take(if same { 1 } else { done.len() }) { li { span.grow.bad[!s.done] { (s.said) } } } }
        p { a.btn.main href=(q.here()) { "Back to the calendar" } }
    };
    Ok(page(&app, &p.user, kind.label(), At::Calendar, "narrow stack", body))
}

fn long(d: i64) -> String {
    day::date(d).strftime("%A %-d %B %Y").to_string()
}

pub fn brief(d: i64) -> String {
    day::date(d).strftime("%a %-d %b").to_string()
}

/// One group of things to choose from. `sign` is "-" when choosing means leaving out.
fn chips(name: &str, sign: &str, chosen: &BTreeSet<String>, list: &[(String, String)]) -> Html {
    let extra = chosen.iter().filter(|c| !list.iter().any(|l| l.0 == **c)).map(|c| (c.clone(), names::fact(name, c)));
    html! {
        div.chips {
            @for (v, label) in extra.chain(list.iter().cloned()) {
                label { input type="checkbox" name=(name) value={ (sign) (v) } checked[chosen.contains(&v)]; (label) }
            }
        }
    }
}

pub fn words(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(c, w)| (c.to_string(), w.to_string())).collect()
}

fn ages(films: bool) -> Vec<(String, String)> {
    let all = names::AGES.iter().filter(|a| a.0 == UNKNOWN || a.0.starts_with("tv-") != films);
    all.map(|(c, w)| (c.to_string(), w.to_string())).collect()
}

pub fn genre_words() -> Vec<(String, String)> {
    names::GENRES.iter().map(|g| (g.to_string(), names::genre(g))).collect()
}

/// Something that can be let through alone, kept out, or neither. Each press goes to the next.
fn tri(name: &str, value: &str, label: &str, r: &Rule) -> Html {
    let now = if r.only.contains(value) {
        "only"
    } else if r.never.contains(value) {
        "never"
    } else {
        ""
    };
    html! {
        span.tri role="radiogroup" aria-label=(label) {
            @for (v, says) in [("", "not filtered"), ("only", "only these"), ("never", "filtered out")] { label { input type="radio" name={ (name) ":" (value) } value=(v) checked[v == now] aria-label=(says); (label) } }
        }
    }
}

/// One kind of fact in the filter window. Admins choose from the same lists for everyone.
pub fn group(title: &str, name: &str, r: &Rule, list: &[(String, String)]) -> Html {
    let n = r.only.len() + r.never.len();
    let extra = r.only.iter().chain(&r.never).filter(|c| !list.iter().any(|l| l.0 == **c)).map(|c| (c.clone(), names::fact(name, c)));
    html! {
        section.facts {
            h3 { (title) @if n > 0 { " " span { (n) " set" } } }
            div.tris { @for (v, label) in extra.chain(list.iter().cloned()) { (tri(name, &v, &label, r)) } }
        }
    }
}

/// What a form with `group`s in it says. Values nobody touched are left out of it.
pub fn chosen(fields: &[(String, String)]) -> Filter {
    let tris = fields.iter().filter_map(|(n, v)| {
        let (name, value) = n.split_once(':')?;
        match v.as_str() {
            "only" => Some((name, value.to_string())),
            "never" => Some((name, format!("-{value}"))),
            _ => None,
        }
    });
    let plain = fields.iter().filter(|(n, _)| !n.contains(':')).map(|(n, v)| (n.as_str(), v.clone()));
    let all: Vec<(&str, String)> = tris.chain(plain).collect();
    Filter::parse(all.iter().map(|(n, v)| (*n, v.as_str())))
}

/// The rows of a filter, for the kind of calendar it is for.
pub fn fields(f: &Filter, films: bool, networks: &[(String, String)]) -> Html {
    html! {
        p.legend { span { "Press once for only these, twice to filter out." } span.any { "not filtered" } span.only { "only these" } span.never { "filtered out" } }
        (group("Services", "service", &f.service, &words(names::SERVICES)))
        (group("Genres", "genre", &f.genre, &genre_words()))
        @if !films { (group("Kind of show", "form", &f.form, &words(names::FORMS))) }
        (group("Countries", "country", &f.country, &words(names::COUNTRIES)))
        (group("Languages", "language", &f.language, &words(names::LANGUAGES)))
        (group("Networks", "network", &f.network, networks))
        label { "Another network, or several with commas between them" input name="network" placeholder="BBC One, -MTV" maxlength="500"; }
        (group("Age rating", "age", &f.age, &ages(films)))
        (group("Status", "status", &f.status, &words(names::STATUSES)))
        @if films {
            (group("Released where", "market", &f.market, &words(&names::COUNTRIES[..names::COUNTRIES.len() - 1])))
            (group("Released how", "release", &f.release, &words(names::RELEASES)))
        }
        section.facts.stack {
            h3 { "Keywords" }
            label { "With commas between them, and a minus before the ones to leave out"
                input name="keyword" value=(f.pairs().iter().find(|p| p.0 == "keyword").map_or("", |p| &p.1)) placeholder="heist, -christmas" maxlength="500";
            }
        }
        section.facts.stack {
            h3 { "Leave out" }
            (shell::check("poster", "yes", f.poster, shell::text("Titles without a poster")))
            @if films { (shell::check("known", "yes", f.known, shell::text("Films hardly anyone has heard of"))) }
            (shell::check("whole", "yes", f.whole, shell::text("Titles missing two of: country, language, poster")))
            (shell::check("shared", "yes", f.shared, shell::text("Titles only one service lists")))
            @if !films { (shell::check("placed", "yes", f.placed, shell::text("Shows that only TMDB lists, without a network"))) }
        }
    }
}

/// The filter window, or the same as a page.
async fn filters(State(app): State<Arc<App>>, u: User, headers: HeaderMap, RawQuery(raw): RawQuery) -> Res<Html> {
    let raw = raw.unwrap_or_default();
    let get = |n: &str| url::form_urlencoded::parse(raw.as_bytes()).find(|p| p.0 == n).map(|p| p.1.into_owned());
    let q = Q::read(&raw, &u);
    // The other tab and an emptied form still lead back to the calendar this was opened from.
    let back = get("back").unwrap_or_else(|| q.here().replacen("/calendar?", "", 1));
    let films = q.films();
    let temporary = Q::read(&back, &u).own;
    let f = if q.own { q.filter.clone() } else { u.prefs.kept(films) };
    let kept = u.prefs.kept(!films);
    let others = kept.rules().iter().map(|r| r.1.only.len() + r.1.never.len()).sum::<usize>();
    let networks: Vec<_> = app.networks(u.today()).await?.iter().take(40).map(|n| (n.to_lowercase(), n.clone())).collect();
    let to = |kind: Kind, empty: bool| {
        format!("/calendar/filters?kind={}{}&back={}", kind.slug(), if empty { "&own=1" } else { "" }, encode(&back))
    };
    let shows = if films { Kind::Premieres } else { q.kind };
    let over = headers.contains_key("hx-request");
    let paused = u.prefs.paused;
    let body = html! {
        div.window {
            header { h2 { "🎚️ Filters" } @if over { button.small.plain data-close aria-label="Close" { "✕" } } }
            form.switch method="post" action="/calendar/look" {
                (csrf(&u))
                button name="paused" value=(if paused { "no" } else { "yes" }) role="switch" aria-checked=(if paused { "false" } else { "true" }) {
                    span.grow { b { "Filters" } br; span.faint { @if paused { "Off. Everything is shown, and nothing is forgotten." } @else { "On. Turn them off to see everything for a while. Nothing is forgotten." } } }
                    i {}
                }
            }
            nav.tabs hx-boost="true" hx-push-url="false" hx-target="#panel" hx-swap="innerHTML" aria-label="Which filter" {
                a href=(to(shows, false)) aria-current=[(!films).then_some("page")] { "📺 TV" @if films && others > 0 { span.tag { (others) } } }
                a href=(to(Kind::Movies, false)) aria-current=[films.then_some("page")] { "🎬 Films" @if !films && others > 0 { span.tag { (others) } } }
            }
            form.stack method="post" action="/calendar/filter" {
                (csrf(&u))
                input type="hidden" name="kind" value=(q.kind.slug());
                input type="hidden" name="back" value=(back);
                (fields(&f, films, &networks))
                p.faint { "Titles you are watching, or have watched before, are always shown." }
                @if temporary { p.note { "This page has a filter of its own. Your usual filter is kept as it is unless you replace it here." } }
                footer {
                    a.btn href=(to(q.kind, true)) hx-get=(to(q.kind, true)) hx-target="#panel" { "Clear" }
                    a.btn href={ "/calendar?" (back) "&left_out=yes" } { "Show what's left out" }
                    span.grow {}
                    @if temporary { button { "Replace my usual filter" } button.main name="once" value="yes" { "Use on this page" } }
                    @else { button name="once" value="yes" { "Only this time" } button.main { "Save" } }
                }
            }
        }
    };
    if over {
        return Ok(body);
    }
    Ok(page(
        &app,
        &u,
        "Filters",
        At::Calendar,
        "narrow stack",
        html! { p { a href={ "/calendar?" (back) } { "‹ Back" } } div.panel { (body) } },
    ))
}

pub fn number(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn days(u: &User, q: &Q, found: &Found) -> Html {
    let today = u.today();
    // The title someone came for, on the day they came for if it's there several times.
    let target = found.cards.iter().filter(|c| Some(c.title) == q.find).min_by_key(|c| (c.day - q.on).abs()).map(|c| (c.title, c.day));
    html! {
        @if found.cards.is_empty() {
            div.panel.empty {
                h2 { "Nothing here" }
                @if q.kind == Kind::Watching { p { "Press Watching on a show or film, and everything it does shows up here." } a.btn.main href="/calendar?kind=premieres" { "Find something" } }
                @else { p { "Nothing airs in this time that your filter lets through." } }
            }
        }
        // Every link opens in the panel; without a script, on a page.
        div hx-boost="true" hx-push-url="false" hx-target="#panel" hx-swap="innerHTML show:none" {
            @for group in found.cards.chunk_by(|a, b| a.day == b.day) {
                @let d = group[0].day;
                (day_of(d, d == today, group.len(), u.prefs.posters, html! { @for c in group {
                    @let one = card(u, c, true, &format!("/title/{}", c.title));
                    @if target == Some((c.title, c.day)) { div #found { (one) } } @else { (one) }
                } }))
            }
        }
    }
}

/// One day with its cards.
pub fn day_of(d: i64, today: bool, n: usize, posters: bool, cards: Html) -> Html {
    html! {
        section.day.today[today] id={ "d" (d) } {
            h2 { span aria-hidden="true" { "📅" } " " (day::date(d).strftime("%A, %d %B").to_string()) span { (n) (if n == 1 { " item" } else { " items" }) } }
            div.cards.posters[posters] { (cards) }
        }
    }
}

pub fn poster(address: Option<&str>, name: &str) -> Html {
    html! {
        @match address {
            Some(p) => img.poster src=(p) alt="" loading="lazy" width="84" height="126";,
            None => span.poster.none { (name) },
        }
    }
}

/// Something on a card that can be pressed to filter by it. Visitors only read it.
fn fact_link(on: bool, name: &str, value: &str, class: &str, label: Html) -> Html {
    html! {
        @if on { a class={ "fact " (class) } href={ "/calendar/fact?" (name) "=" (encode(&value.to_lowercase())) } { (label) } }
        @else { span class=(class) { (label) } }
    }
}

pub fn score(n: i64) -> String {
    format!("{}.{}", n / 10, n % 10)
}

/// A title's picture and name both lead to its details. The same card serves both ways a calendar
/// can look; the style sheet decides what shows.
pub fn card(u: &User, c: &Card, acts: bool, to: &str) -> Html {
    let time = c.at.and_then(|t| jiff::Timestamp::from_second(t).ok()).map(|t| u.zone.to_datetime(t).strftime("%H:%M").to_string());
    let dated = |d: i64| day::date(d).strftime("%d %b %Y").to_string();
    let network = html! { @if let Some(l) = &c.logo { img.logo.light[l.light] src=(l.address) alt=(c.network) title=(c.network) loading="lazy" width="26" height="26"; } @else { "📡 " (c.network) } };
    html! {
        article.card.premiere[c.season == 1 && c.first == 1].out[c.left_out.is_some()] {
            div.pic {
                a href=(to) tabindex="-1" aria-hidden="true" { img src=(c.picture.as_deref().unwrap_or(&assets::url("no-poster.webp"))) alt="" loading="lazy" width="200" height="300"; }
                @if let Some(m) = c.runtime.filter(|m| *m > 0) { span.b.run { "⏱️ " (m) "m" } }
                @if let Some(r) = c.rating.filter(|r| *r > 0) { span.b.rate title="Rating at TMDB" { "⭐ " (score(r)) } }
                @if c.new { span.b.new { "✨ NEW" } }
                @if let Some(o) = c.occasion() { span.b.occ.gold[c.first == 1 && c.season == 1] { (match o { "New series" => "Series premiere", "New season" => "Returning", o => o }) } }
                span.b.ep.seen[c.seen] title=[c.seen.then_some("You've seen it")] { @if c.seen { "✓ " } (c.code()) }
                @if !c.network.is_empty() { div.net hx-target=[acts.then_some("#offer")] hx-swap=[acts.then_some("innerHTML")] { (fact_link(acts, "network", &c.network, if c.logo.is_some() { "" } else { "b" }, network)) } }
                @if acts { (buttons(u, c.title, c.season, c.mark)) }
                @if let Some(w) = c.left_out { span.ribbon title={ "Left out by " (w.words()) } { "FILTERED" } }
            }
            div.in {
                div.head { a.name href=(to) { (c.name) } @if let Some(y) = c.year { span { (y) } } }
                div.meta hx-target=[acts.then_some("#offer")] hx-swap=[acts.then_some("innerHTML")] {
                    @if !c.age.is_empty() { (fact_link(acts, "age", &c.age, "chip rated", html! { (c.age.to_uppercase()) })) }
                    @if !c.country.is_empty() { (fact_link(acts, "country", &c.country, "chip where", html! { "🌍 " abbr title=(names::of(names::COUNTRIES, &c.country)) { (c.country.to_uppercase()) } })) }
                    @if !c.language.is_empty() { (fact_link(acts, "language", &c.language, "chip lang", html! { "🗣️ " abbr title=(names::of(names::LANGUAGES, &c.language)) { (c.language.to_uppercase()) } })) }
                    span.chip.weekday { "📆 " (day::date(c.day).strftime("%A").to_string()) }
                    @for g in &c.genres { (fact_link(acts, "genre", g, "chip", html! { (names::genre(g)) })) }
                }
                p.about tabindex=[(c.overview.len() > 250).then_some("0")] { (c.overview) }
                div.when {
                    b { (dated(c.day)) }
                    @if let Some(r) = c.imdb.filter(|r| *r > 0) { span { b.imdb { "IMDb" } " " (score(r)) } }
                    span.time { @if let Some(t) = &time { (t) } @else if c.movie { (c.code()) } }
                }
                @if let Some(s) = &c.in_season {
                    div.season {
                        span { "📋 " b { (s.episodes) } @if s.episodes == 1 { " ep · S" } @else { " eps · S" } (c.season) }
                        @if let Some(d) = s.latest { span { "🏁 Latest: " b { (day::date(d)) } } }
                        @if let Some(d) = s.next { span { "📡 Next: " b.good { (day::date(d)) } } }
                    }
                }
                @if !c.links.is_empty() {
                    div.links hx-boost="false" { @for l in &c.links { a href=(l.address) target="_blank" rel="noreferrer" { img src=(assets::url(if l.service == "tmdb" { "tmdb-name.svg" } else if l.service == "trakt" { "trakt-name.svg" } else { "simkl-name.webp" })) alt=(l.service) loading="lazy" height="13"; } } }
                }
            }
        }
    }
}

/// Watching and Hide. Pressing the one that is on takes it back.
pub fn buttons(u: &User, title: i64, season: i64, mark: Mark) -> Html {
    let (w, h) = (mark == Mark::Watching, mark == Mark::Hidden);
    html! {
        form.acts method="post" action="/mark" hx-post="/mark" hx-target="this" hx-swap="outerHTML" {
            (csrf(u))
            input type="hidden" name="title" value=(title);
            input type="hidden" name="season" value=(season);
            button.small.w.on[w] name="do" value=(if w { "unwatch" } else { "watch" }) aria-pressed=(w) title=(if w { "You're watching this" } else { "Watch this" }) { (icon("eye")) span.words { "Watching" } }
            button.small.h.on[h] name="do" value=(if h { "unhide" } else { "hide" }) aria-pressed=(h) title=(if h { "Stop hiding this" } else { "Hide this from the calendar" }) { (icon("hide")) span.words { @if h { "Hidden" } @else { "Hide" } } }
        }
    }
}

async fn mark(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let (title, season) = (p.form.number("title")?, p.form.number("season")?);
    match p.form.get("do") {
        "watch" => app.watch(&p.user, title, Some(season), true).await?,
        "unwatch" => app.watch(&p.user, title, None, false).await?,
        "hide" => app.hide(&p.user, title, true).await?,
        "unhide" => app.hide(&p.user, title, false).await?,
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    if !p.part {
        return Ok(p.done());
    }
    let mark = app.mark_of(p.user.id, title).await?;
    Ok(buttons(&p.user, title, season, mark).into_response())
}

/// How much is on each day of a month, for the calendar with every episode.
fn month_grid(q: &Q, found: &Found, today: i64) -> Html {
    let (from, to) = q.span();
    let count = |d: i64| found.cards.iter().filter(|c| c.day == d).count();
    html! {
        div.month {
            @for w in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] { h3 { (w) } }
            @for _ in 0..(day::weekday(from) + 6) % 7 { div.off {} }
            @for d in from..=to {
                @let n = count(d);
                a.today[d == today] href=(q.to(q.kind, Some(View::Day), d)) { b { (day::date(d).day()) } span.dim { (number(n)) } }
            }
        }
    }
}

async fn save_filter(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    if p.form.has("query") {
        let (kind, f) = parse_query(p.form.get("query"))?;
        app.save_filter(&p.user, kind, &f).await?;
        return Ok(if p.form.has("stay") { p.done() } else { Redirect::to(&format!("/calendar?kind={}", kind.slug())).into_response() });
    }
    let kind = Kind::parse(p.form.get("kind")).ok_or_else(|| Fail::bad("Say which calendar this filter is for."))?;
    let filter = chosen(&p.form.0);
    let mut q = Q::read(p.form.get("back"), &p.user);
    // A filter for films says nothing about a calendar of shows, and the other way round.
    if q.films() != (kind == Kind::Movies) {
        q = Q { kind, view: View::Month, ..q };
    }
    if p.form.has("once") {
        return Ok(Redirect::to(&Q { filter, own: true, ..q }.here()).into_response());
    }
    app.save_filter(&p.user, kind, &filter).await?;
    Ok(Redirect::to(&q.usual()).into_response())
}

async fn save_view(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.save_view(&p.user, p.form.get("name"), p.form.get("query")).await?;
    Ok(p.done())
}

async fn remove_view(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.remove_view(&p.user, p.form.number("id")?).await?;
    Ok(p.done())
}

// ---- The first visit ----

/// What the starting filter leaves out, in groups people think in.
const NOISE: [(&str, &str); 7] = [
    ("news", "News"),
    ("talk-show", "Talk shows"),
    ("reality", "Reality"),
    ("game-show", "Game shows"),
    ("soap", "Soaps"),
    ("sport", "Sport"),
    ("award-show", "Award shows"),
];
const MORE_NOISE: [(&str, &str); 6] = [
    ("children", "Children's"),
    ("anime", "Anime"),
    ("documentary", "Documentaries"),
    ("podcast", "Podcasts"),
    ("home-and-garden", "Home and garden"),
    ("food", "Food"),
];

async fn start(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    let f = u.prefs.kept(false);
    let few: Vec<_> = words(&names::LANGUAGES[..20]);
    let rest: Vec<_> = words(&names::LANGUAGES[20..]);
    let noise = |list: &[(&str, &str)]| words(list);
    let body = html! {
        h1 { "Your calendar" }
        p { "Thousands of episodes air every week, all over the world. Two questions bring that down to what you'd want to see. You can change the answers at any time." }
        form.stack method="post" action="/calendar/start" hx-get="/calendar/start/effect" hx-trigger="load, change" hx-target="#effect" {
            (csrf(&u))
            section.panel.stack {
                h2 { "Which languages do you watch in?" }
                p.dim { "Choose none to see them all." }
                (chips("language", "", &f.language.only, &few))
                details { summary { "More languages" } (chips("language", "", &BTreeSet::new(), &rest)) }
            }
            section.panel.stack {
                h2 { "What can stay out?" }
                (chips("genre", "-", &f.genre.never, &[noise(&NOISE), noise(&MORE_NOISE)].concat()))
                (shell::check("poster", "yes", f.poster, shell::text("Titles without a poster, which are mostly tiny")))
                (shell::check("known", "yes", f.known, shell::text("Films hardly anyone has heard of")))
            }
            p id="effect" role="status" {}
            div.row { button.main { "Show me the calendar" } button name="skip" value="yes" { "Skip" } }
        }
        section.stack {
            h2 { "Good to know" }
            ul.stack.tight {
                li { b { "Watching" } " puts a show on Distrakt, which keeps track of how far along you are. Films go on your list to watch." }
                li { b { "Hide" } " takes a title off the calendar. It changes nothing on Distrakt." }
                li { b { "Subscribe" } " puts any of these calendars in Google Calendar or your phone." }
            }
        }
    };
    Ok(page(&app, &u, "Your calendar", At::Calendar, "mid stack", body))
}

/// How many premieres this month the answers so far would leave.
async fn effect(State(app): State<Arc<App>>, u: User, RawQuery(raw): RawQuery) -> Res<Html> {
    let raw = raw.unwrap_or_default();
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(raw.as_bytes()).into_owned().collect();
    let filter = Filter::parse(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let m = day::month_of(u.today());
    let ask = Ask::new(Kind::Premieres, day::month_start(m), day::month_start(m + 1) - 1, filter);
    let found = app.calendar(&u, &ask).await?;
    let left = found.titles();
    let all = left + found.left_out.values().sum::<usize>() + found.hidden;
    Ok(html! { "That brings this month's premieres from " b { (number(all)) } " down to " b { (number(left)) } "." })
}

async fn started(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let mut prefs = p.user.prefs.clone();
    if !p.form.has("skip") {
        let answers = Filter::parse(p.form.0.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        // What someone chose before and isn't asked about here stays.
        let mut f = prefs.kept(false);
        (f.genre.never, f.language.only, f.poster, f.known) = (answers.genre.never, answers.language.only, answers.poster, answers.known);
        prefs = prefs.with_filter(&f);
    }
    prefs.seen.insert("calendar".into());
    app.save_prefs(&p.user, &prefs).await?;
    Ok(Redirect::to("/calendar").into_response())
}

// ---- Feeds for other calendars ----

async fn feeds(State(app): State<Arc<App>>, u: User, RawQuery(raw): RawQuery) -> Res<Html> {
    let raw = raw.unwrap_or_default();
    let chosen = parse_query(&raw).ok().map(|(k, f)| (k, write_query(k, &f)));
    let list = app.feeds(&u).await?;
    let body = html! {
        h1 { "Calendars elsewhere" }
        p { "Google Calendar, Apple Calendar, Outlook and others can show any of these calendars and keep them up to date." }
        section.panel.stack {
            h2 { "Add one" }
            form.stack method="post" action="/calendar/feeds" {
                (csrf(&u))
                label { "What it shows"
                    select name="query" {
                        @if let Some((k, q)) = &chosen { option value=(q) { "What you were just looking at: " (k.label()) } }
                        option value="kind=watching" { "Everything you're watching" }
                        @for (k, _, label) in Kind::EVERY.iter().filter(|k| k.0 != Kind::Watching) { option value=(write_query(*k, &u.prefs.usual(*k == Kind::Movies))) { (label) ", with your usual filter" } }
                        @for v in app.views(&u).await? { option value=(v.query) { "Saved view: " (v.name) } }
                    }
                }
                label { "Name" input name="name" maxlength="60" value="Distrakkl" required; }
                fieldset {
                    legend { "How entries look" }
                    label.check { input type="radio" name="days" value="no" checked; span { "At the time it airs, in your own time zone" } }
                    label.check { input type="radio" name="days" value="yes"; span { "At the top of the day, without a time" } }
                }
                p.faint { "When a whole season arrives on one day, it's a single entry." }
                p { button.main { "Make the calendar" } }
            }
        }
        @if !list.is_empty() {
            section.panel.stack {
                h2 { "Yours" }
                ul.lines {
                    @for f in &list {
                        li {
                            span.grow { b { (f.name) } br; span.faint { (f.shows) @if f.all_day { ", without times" } ", last read " (super::account::when(&u, f.last_used)) } }
                            (shell::ask(&u, "/calendar/feeds/remove", &[("id", &f.id.to_string())], "Remove", "The calendar that uses it will stop updating.", "Remove it"))
                        }
                    }
                }
            }
        }
    };
    Ok(page(&app, &u, "Calendars elsewhere", At::Calendar, "narrow stack", body))
}

async fn make_feed(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let link = app.make_feed(&p.user, p.form.get("name"), p.form.get("query"), p.form.get("days") == "yes").await?;
    let local = link.split_once("://").map_or("", |l| l.1);
    let body = html! {
        (super::account::once("Your calendar's address", &link, "Anyone who has the address can see this calendar, so treat it like a password."))
        div.row {
            a.btn.main href={ "https://calendar.google.com/calendar/r?cid=" (encode(&format!("webcal://{local}"))) } rel="noreferrer" target="_blank" { "Add to Google Calendar" }
            a.btn href={ "webcal://" (local) } { "Add to this device" }
            a.btn href="/calendar/feeds" { "Done" }
        }
        p.dim { "Google looks for changes a few times a day at most, so a new entry can take until tomorrow to appear there." }
    };
    Ok(page(&app, &p.user, "Your calendar's address", At::Calendar, "narrow stack", body))
}

async fn remove_feed(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.remove_feed(&p.user, p.form.number("id")?).await?;
    Ok(p.done())
}

/// Read by other calendars, which can't sign in. The address is the key.
async fn feed(State(app): State<Arc<App>>, Path(secret): Path<String>, headers: HeaderMap) -> Response {
    let body = match app.feed(secret.trim_end_matches(".ics")).await {
        Ok(b) => b,
        Err(f) => return (f.status, f.message).into_response(),
    };
    let tag = format!("\"{}\"", crate::crypto::hash_bytes(body.1.as_bytes()).get(..24).unwrap_or_default());
    if headers.get(header::IF_NONE_MATCH).is_some_and(|v| v.as_bytes() == tag.as_bytes()) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/calendar; charset=utf-8".to_string()),
            (header::ETAG, tag),
            (header::CACHE_CONTROL, "private, max-age=900".into()),
        ],
        body.0,
    )
        .into_response()
}

/// Where to go back to from a page about one title.
pub fn back_link(headers: &HeaderMap, app: &App) -> String {
    let from = headers.get(header::REFERER).and_then(|v| v.to_str().ok()).and_then(|r| r.strip_prefix(&app.cfg.origin())).unwrap_or("/");
    safe_next(from).to_string()
}
