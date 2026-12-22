//! The calendar: what airs, day by day.
//!
//! The whole state of a page is in its address, so any page can be bookmarked, and no script is
//! needed to change it.

use super::{
    names,
    shell::{self, At, csrf, page},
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
    collections::BTreeSet,
    sync::{Arc, atomic::Ordering::Relaxed},
};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/calendar", get(show))
        .route("/calendar/filter", post(save_filter))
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
    hidden: bool,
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
        Ask { hidden: self.hidden, ..Ask::new(self.kind, from, to, self.filter.clone()) }
    }

    /// The address of this page with something changed.
    fn to(&self, kind: Kind, view: Option<View>, on: i64, hidden: bool) -> String {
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
        if hidden {
            q.append_pair("hidden", "yes");
        }
        if self.own {
            q.append_pair("own", "1");
            q.extend_pairs(self.filter.pairs());
        }
        format!("/calendar?{}", q.finish())
    }

    fn here(&self) -> String {
        self.to(self.kind, Some(self.view), self.on, self.hidden)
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
    let found = app.calendar(&u, &Ask { since, ..q.ask() }).await?;
    // Only a whole month with the usual filter can be compared with the last time.
    let month = day::month_of(q.on);
    let counted = q.view == View::Month && !q.own && !q.hidden;
    let tallies = if counted { app.tallies(&u, q.kind, month).await? } else { vec![] };
    if counted {
        app.note_tally(&u, q.kind, month, found.titles() as i64, &tallies).await?;
    }
    let servers = if overview_of(&q) || found.cards.iter().all(|c| c.mark != Mark::Watching) { vec![] } else { app.servers_of(&u).await? };
    let views = app.views(&u).await?;
    let networks = app.networks(u.today()).await?;
    let overview = overview_of(&q);
    let body = html! {
        div.row.between {
            nav.chips aria-label="Which calendar" {
                @for (k, _, label) in Kind::EVERY { a.btn.on[k == q.kind] href=(q.to(k, None, q.on, false)) aria-current=[(k == q.kind).then_some("page")] { (label) } }
            }
            div.row {
                @if !views.is_empty() {
                    details.menu {
                        summary.btn.small { "Saved views" }
                        div {
                            @for v in &views {
                                span.row.between {
                                    a.grow href={ "/calendar?own=1&" (v.query) } { (v.name) }
                                    (shell::act(&u, "/calendar/views/remove", &[("id", &v.id.to_string())], "small plain", "✕"))
                                }
                            }
                        }
                    }
                }
                (looks(&u, &q))
                @if !servers.is_empty() { a.btn.small href=(q.here().replacen("/calendar?", "/calendar/send?", 1)) { "Add all" } }
                a.btn.small href={ "/calendar/feeds?" (write_query(q.kind, &q.filter)) } { "Subscribe" }
                a.btn.small href={ "/shares?kind=" (q.kind.slug()) } { "Share" }
            }
        }
        (moves(&q, u.today()))
        (filters(&u, &q, &networks))
        (tally(&u, &found, &tallies))
        (left_out(&q, &found))
        // Asks now and then whether anything was added or moved since the page was made.
        div hx-get={ (q.here().replacen("/calendar?", "/calendar/changed?", 1)) "&was=" (found.version) "&written=" (written) } hx-trigger="every 60s" hx-swap="outerHTML" {}
        @if q.view == View::Month && !overview { (strip(&found, u.today())) }
        @if overview { (month_grid(&q, &found, u.today())) } @else { (days(&u, &q, &found)) }
    };
    Ok(page(&app, &u, q.kind.label(), At::Calendar, "", body).into_response())
}

/// Going to other days, weeks and months.
fn moves(q: &Q, today: i64) -> Html {
    let step = |n: i64| match q.view {
        View::Day => q.on + n,
        View::Week => q.on + n * 7,
        View::Month => {
            let m = day::month_of(q.on) + n;
            if m == day::month_of(today) { today } else { day::month_start(m) }
        }
    };
    let title = match q.view {
        View::Day => long(q.on),
        View::Week => format!("{} to {}", brief(q.on), brief(q.on + 6)),
        View::Month => day::month_label(day::month_of(q.on)),
    };
    html! {
        div.row.moves {
            a.btn href=(q.to(q.kind, Some(q.view), step(-1), q.hidden)) rel="prev" aria-label="Earlier" { "‹" }
            h1 { (title) }
            a.btn href=(q.to(q.kind, Some(q.view), step(1), q.hidden)) rel="next" aria-label="Later" { "›" }
            @if q.view != View::Month || day::month_of(q.on) != day::month_of(today) { a.btn.small href=(q.to(q.kind, Some(q.view), today, q.hidden)) { "Today" } }
            @if q.view == View::Month && q.kind.by_month() && day::month_of(q.on) == day::month_of(today) { a.btn.small href={ "#d" (today) } { "Jump to today" } }
            span.grow {}
            @if q.kind == Kind::All || q.kind == Kind::Watching {
                @for (v, name) in [(View::Day, "Day"), (View::Week, "Week"), (View::Month, "Month")] {
                    a.btn.small.on[v == q.view] href=(q.to(q.kind, Some(v), q.on, q.hidden)) { (name) }
                }
            }
            (jump(q))
        }
        @if q.view == View::Day {
            nav.chips.week aria-label="Nearby days" {
                @for d in q.on - 3..=q.on + 3 { a.btn.small.on[d == q.on] href=(q.to(q.kind, Some(View::Day), d, q.hidden)) { (brief(d)) } }
            }
        }
    }
}

/// Going straight to any month or day.
fn jump(q: &Q) -> Html {
    html! {
        form.row.jump method="get" action="/calendar" {
            input type="hidden" name="kind" value=(q.kind.slug());
            @if q.own {
                input type="hidden" name="own" value="1";
                @for (n, v) in q.filter.pairs() { input type="hidden" name=(n) value=(v); }
            }
            @if q.view == View::Month { input.short type="month" name="month" value=(day::month_name(day::month_of(q.on))) required aria-label="Month"; }
            @else {
                input type="hidden" name="view" value=(if q.view == View::Day { "day" } else { "week" });
                input.short type="date" name="day" value=(day::date(q.on)) required aria-label="Day";
            }
            button.small { "Go" }
        }
    }
}

/// The calendar with every episode shows a month as a grid of numbers.
fn overview_of(q: &Q) -> bool {
    q.kind == Kind::All && q.view == View::Month
}

/// The days of the month that have something, to jump to.
fn strip(found: &Found, today: i64) -> Html {
    html! {
        nav.chips.week aria-label="Days" {
            @for g in found.cards.chunk_by(|a, b| a.day == b.day) {
                a.btn.small.on[g[0].day == today] href={ "#d" (g[0].day) } { (day::date(g[0].day).strftime("%a %-d").to_string()) " " span.faint { (g.len()) } }
            }
        }
    }
}

/// How much there is, and how that compares with the last day someone looked.
fn tally(u: &User, found: &Found, earlier: &[Tally]) -> Html {
    let n = found.titles();
    let before: Vec<&Tally> = earlier.iter().filter(|t| t.day != u.today()).collect();
    html! {
        div.row.tally {
            b { (number(n)) (if n == 1 { " title" } else { " titles" }) }
            @if let Some(t) = before.first() {
                span.dim {
                    @match n as i64 - t.titles {
                        0 => "the same as on ",
                        d if d > 0 => { (number(d as usize)) " more than on " },
                        d => { (number(-d as usize)) " fewer than on " },
                    }
                    (brief(t.day))
                }
                @if before.len() > 1 {
                    details.menu { summary.btn.small { "Earlier" } div { @for t in &before { span.row.between { (brief(t.day)) b { (number(t.titles as usize)) } } } } }
                }
            }
        }
    }
}

/// How the calendar looks, and which one opens first.
fn looks(u: &User, q: &Q) -> Html {
    let act = |name: &str, value: &str, label: &str| shell::act(u, "/calendar/look", &[(name, value)], "small plain", label);
    html! {
        details.menu {
            summary.btn.small { "View" }
            div {
                (act("cards", if u.prefs.posters { "beside" } else { "posters" }, if u.prefs.posters { "Show facts beside the posters" } else { "Show only posters" }))
                @if u.prefs.start != q.kind.slug() { (act("start", q.kind.slug(), &format!("Always start with {}", q.kind.label().to_lowercase()))) }
                (act("paused", if u.prefs.paused { "no" } else { "yes" }, if u.prefs.paused { "Use my usual filter again" } else { "Switch my usual filter off for now" }))
            }
        }
    }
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

async fn fact(State(app): State<Arc<App>>, u: User, headers: HeaderMap, RawQuery(raw): RawQuery) -> Res<Html> {
    let raw = raw.unwrap_or_default();
    let (name, value) = url::form_urlencoded::parse(raw.as_bytes()).into_owned().next().unwrap_or_default();
    let value = value.to_lowercase();
    let q = Q::read(&came_from(&headers, &app), &u);
    let kind = if q.kind == Kind::Watching { Kind::Premieres } else { q.kind };
    let with = |mut f: Filter, only: bool| {
        let r = f.rule_mut(&name)?;
        let (to, from) = if only { (&mut r.only, &mut r.never) } else { (&mut r.never, &mut r.only) };
        from.remove(&value);
        to.insert(value.clone());
        Some(f)
    };
    let (Some(only), Some(without)) = (with(q.filter.clone(), true), with(q.filter.clone(), false)) else {
        return Err(Fail::missing("such filter"));
    };
    let to = |filter: Filter| Q { filter, own: true, kind, view: if kind == q.kind { q.view } else { View::Month }, ..q }.here();
    let films = kind == Kind::Movies;
    let always = with(u.prefs.kept(films), false).unwrap_or_default();
    let label = names::fact(&name, &value);
    let body = html! {
        div.stack {
            div.row.between { h2 { (label) } button.small data-close aria-label="Close" { "✕" } }
            p { "What should this calendar do with " b { (label) } "?" }
            div.row {
                a.btn.main href=(to(only)) { "Show only this" }
                a.btn href=(to(without)) { "Leave it out" }
                (shell::act(&u, "/calendar/filter", &[("query", &write_query(kind, &always))], "", if films { "Always leave it out of films" } else { "Always leave it out" }))
            }
            p.faint { "Titles you are watching, or have watched before, are always shown." }
        }
    };
    if headers.contains_key("hx-request") {
        return Ok(body);
    }
    Ok(page(&app, &u, &label, At::Calendar, "narrow stack", html! { div.panel { (body) } }))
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

pub fn group(title: &str, name: &str, r: &Rule, list: &[(String, String)]) -> Html {
    let n = r.only.len() + r.never.len();
    html! {
        details.panel {
            summary { (title) @if n > 0 { " " span.tag.gold { (n) } } }
            div.stack {
                h3 { "Only these" }
                (chips(name, "", &r.only, list))
                h3 { "Never these" }
                (chips(name, "-", &r.never, list))
            }
        }
    }
}

pub fn words(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(c, w)| (c.to_string(), w.to_string())).collect()
}

fn ages(kind: Kind) -> Vec<(String, String)> {
    let all = names::AGES.iter().filter(|a| a.0 == UNKNOWN || a.0.starts_with("tv-") != (kind == Kind::Movies));
    all.map(|(c, w)| (c.to_string(), w.to_string())).collect()
}

pub fn genre_words() -> Vec<(String, String)> {
    names::GENRES.iter().map(|g| (g.to_string(), names::genre(g))).collect()
}

fn filters(u: &User, q: &Q, networks: &[String]) -> Html {
    let f = &q.filter;
    let networks: Vec<_> = networks.iter().map(|n| (n.to_lowercase(), n.clone())).collect();
    let query = write_query(q.kind, f);
    html! {
        details.filterbar {
            summary.btn.small { "Filter" @if !f.is_empty() { " " span.tag.gold { @if q.own { "on" } @else { "your usual" } } } }
            div.stack {
                @if u.prefs.paused && !q.own { p.row { "Your usual filter is switched off." (shell::act(u, "/calendar/look", &[("paused", "no")], "small", "Switch it on")) } }
                form.stack method="get" action="/calendar" {
                    input type="hidden" name="own" value="1";
                    input type="hidden" name="kind" value=(q.kind.slug());
                    @if q.view == View::Month { input type="hidden" name="month" value=(day::month_name(day::month_of(q.on))); }
                    @else { input type="hidden" name="day" value=(day::date(q.on)); input type="hidden" name="view" value=(if q.view == View::Day { "day" } else { "week" }); }
                    div.filters {
                        (group("Genres", "genre", &f.genre, &genre_words()))
                        (group("Languages", "language", &f.language, &words(names::LANGUAGES)))
                        (group("Countries", "country", &f.country, &words(names::COUNTRIES)))
                        (group("Networks", "network", &f.network, &networks))
                        (group("Status", "status", &f.status, &words(names::STATUSES)))
                        (group("Age rating", "age", &f.age, &ages(q.kind)))
                        @if q.kind != Kind::Movies { (group("Kind of show", "form", &f.form, &words(names::FORMS))) }
                        (group("Listed by", "service", &f.service, &words(names::SERVICES)))
                        @if q.kind == Kind::Movies {
                            (group("Released where", "market", &f.market, &words(&names::COUNTRIES[..names::COUNTRIES.len() - 1])))
                            (group("Released how", "release", &f.release, &words(names::RELEASES)))
                        }
                    }
                    label { "Keywords, with commas between them and a minus before the ones to leave out"
                        input name="keyword" value=(f.pairs().iter().find(|p| p.0 == "keyword").map_or("", |p| &p.1)) placeholder="heist, -christmas" maxlength="500";
                    }
                    (shell::check("poster", "yes", f.poster, shell::text("Leave out titles without a poster")))
                    (shell::check("known", "yes", f.known, shell::text("Leave out films hardly anyone has heard of")))
                    (shell::check("whole", "yes", f.whole, shell::text("Leave out titles missing two of: country, language, poster")))
                    (shell::check("shared", "yes", f.shared, shell::text("Leave out titles only one service lists")))
                    @if q.kind != Kind::Movies { (shell::check("placed", "yes", f.placed, shell::text("Leave out shows that only TMDB lists, without a network"))) }
                    p.faint { "Titles you are watching, or have watched before, are always shown." }
                    div.row {
                        button.main { "Apply" }
                        @if q.own { a.btn href=(q.usual()) { "Back to your usual filter" } }
                        a.btn href={ "/calendar?own=1&kind=" (q.kind.slug()) } { "No filter" }
                    }
                }
                div.row {
                    @if q.own && q.kind != Kind::Watching { (shell::act(u, "/calendar/filter", &[("query", &query)], "small", if q.kind == Kind::Movies { "Make this your usual filter for films" } else { "Make this your usual filter for shows" })) }
                    form.row method="post" action="/calendar/views" {
                        (csrf(u))
                        input type="hidden" name="query" value=(query);
                        input.short name="name" placeholder="Name" aria-label="Name for this view" maxlength="60" required;
                        button.small { "Save as a view" }
                    }
                }
            }
        }
    }
}

impl Q {
    fn usual(&self) -> String {
        Self { filter: Filter::default(), own: false, ..*self }.here()
    }
}

/// Says what isn't shown and why, so that nobody wonders where a show went.
fn left_out(q: &Q, found: &Found) -> Html {
    let n: usize = found.left_out.values().sum();
    let why: Vec<String> = found.left_out.iter().map(|(w, n)| format!("{} by {}", number(*n), names::why(w))).collect();
    html! {
        @if q.hidden { p.dim { "Showing everything, also what is usually left out. " a href=(q.to(q.kind, Some(q.view), q.on, false)) { "Leave it out again" } } }
        @else if n + found.hidden > 0 {
            p.dim {
                @if n > 0 { "Your filter leaves out " (number(n)) (if n == 1 { " title" } else { " titles" }) ": " (why.join(", ")) ". " }
                @if found.hidden > 0 { "You hid " (number(found.hidden)) ". " }
                a href=(q.to(q.kind, Some(q.view), q.on, true)) { "Show them" }
            }
        }
    }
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
                section.day.today[d == today] id={ "d" (d) } {
                    h2 { (long(d)) span.faint { (group.len()) } }
                    div.cards.posters[u.prefs.posters] { @for c in group { (card(u, c, true, &format!("/title/{}", c.title))) } }
                }
            }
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
fn fact_link(on: bool, name: &str, value: &str, label: Html) -> Html {
    html! { @if on { a href={ "/calendar/fact?" (name) "=" (encode(&value.to_lowercase())) } { (label) } } @else { (label) } }
}

pub fn score(n: i64) -> String {
    format!("{}.{}", n / 10, n % 10)
}

/// A title's picture and name both lead to its details. The same card serves both ways a calendar
/// can look; the style sheet decides what shows.
pub fn card(u: &User, c: &Card, acts: bool, to: &str) -> Html {
    let time = c.at.and_then(|t| jiff::Timestamp::from_second(t).ok()).map(|t| u.zone.to_datetime(t).strftime("%-I:%M %p").to_string());
    let mut facts = vec![];
    if !c.network.is_empty() {
        let logo = c.logo.as_deref().filter(|_| acts || !c.network.is_empty());
        let name = html! { @if let Some(l) = logo { img.logo src=(l) alt=(c.network) title=(c.network) loading="lazy" height="16"; } @else { (c.network) } };
        facts.push(fact_link(acts, "network", &c.network, name));
    }
    if let Some(m) = c.runtime.filter(|m| *m > 0) {
        facts.push(html! { (m) " min" });
    }
    if !c.age.is_empty() {
        facts.push(fact_link(acts, "age", &c.age, html! { (c.age.to_uppercase()) }));
    }
    let mut kinds = vec![];
    if !c.country.is_empty() {
        kinds.push(fact_link(acts, "country", &c.country, html! { (names::of(names::COUNTRIES, &c.country)) }));
    }
    if !c.language.is_empty() && c.language != "en" {
        kinds.push(fact_link(acts, "language", &c.language, html! { (names::of(names::LANGUAGES, &c.language)) }));
    }
    kinds.extend(c.genres.iter().take(3).map(|g| fact_link(acts, "genre", g, html! { (names::genre(g)) })));
    html! {
        article.card.hid[c.left_out.is_some() || c.mark == Mark::Hidden] {
            a href=(to) tabindex="-1" aria-hidden="true" { (poster(c.picture.as_deref(), &c.name)) }
            div.in {
                a.name href=(to) { (c.name) }
                span.dim { (c.code()) @if let Some(t) = &time { " · " (t) } @if c.movie { @if let Some(y) = c.year { " · " (y) } } }
                @if !facts.is_empty() { span.faint.dots { @for f in &facts { span { (f) } } } }
                @if !kinds.is_empty() { span.faint.dots { @for f in &kinds { span { (f) } } } }
                @if c.rating.is_some() || c.imdb.is_some() {
                    span.faint.dots { @if let Some(r) = c.rating { span { "★ " (score(r)) } } @if let Some(r) = c.imdb { span { "IMDb " (score(r)) } } }
                }
                @if c.occasion().is_some() || c.new || c.seen {
                    span.row.tags {
                        @if let Some(o) = c.occasion() { span.tag.gold[c.first == 1].red[c.first != 1] { (o) } }
                        @if c.new { span.tag.blue { "New here" } }
                        @if c.seen { span.tag.green { "✓ Seen" } }
                    }
                }
                @if let Some(w) = c.left_out { span.faint { "Left out by " (w.words()) } }
            }
            @if acts { (buttons(u, c.title, c.season, c.mark)) }
        }
    }
}

/// Watching and Hide. Pressing the one that is on takes it back.
pub fn buttons(u: &User, title: i64, season: i64, mark: Mark) -> Html {
    let on = |m: Mark| mark == m;
    html! {
        form.acts method="post" action="/mark" hx-post="/mark" hx-target="this" hx-swap="outerHTML" {
            (csrf(u))
            input type="hidden" name="title" value=(title);
            input type="hidden" name="season" value=(season);
            button.small.w.on[on(Mark::Watching)] name="do" value=(if on(Mark::Watching) { "unwatch" } else { "watch" }) aria-pressed=(on(Mark::Watching)) { "Watching" }
            button.small.on[on(Mark::Hidden)] name="do" value=(if on(Mark::Hidden) { "unhide" } else { "hide" }) aria-pressed=(on(Mark::Hidden)) { @if on(Mark::Hidden) { "Hidden" } @else { "Hide" } }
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
                a.today[d == today] href=(q.to(q.kind, Some(View::Day), d, q.hidden)) { b { (day::date(d).day()) } span.dim { (number(n)) } }
            }
        }
    }
}

async fn save_filter(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let (kind, f) = parse_query(p.form.get("query"))?;
    app.save_filter(&p.user, kind, &f).await?;
    Ok(Redirect::to(&format!("/calendar?kind={}", kind.slug())).into_response())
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
