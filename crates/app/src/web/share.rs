//! Shared pages: making them, and what visitors see.

use super::{
    calendar::{Q, Side, brief, card, day_of, feed_form, feed_list, strip},
    filters::stay,
    shell::{self, At, Bar, act, csrf, page},
    title,
};
use crate::{
    App,
    auth::{Posted, User},
    calendar::{Kind, Mark, write_query},
    drawing::Preview,
    error::{Fail, Res},
    shares::{MOST, Page, Share, Shared, Visit},
};
use axum::{
    Router,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use distrakkl_rules::day;
use jiff::tz;
use maud::{Html, html};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::Arc};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/shares", get(list).post(make))
        .route("/shares/do", post(change))
        .route("/shares/{id}/picture", get(choose).post(chosen))
        .route("/{form}/{name}", get(visit))
        .route("/{form}/{name}/card.jpg", get(visit_card))
        .route("/{form}/{name}/title/{id}", get(visit_title))
}

/// The choices about a shared page, for a new one or one there is.
fn fields(p: &Page, u: &User) -> Html {
    let fixed = day::parse_month(&p.opens);
    html! {
        label { "What it shows" select name="kind" { @for (k, slug, label) in Kind::EVERY { option value=(slug) selected[k == p.kind] { (if k == Kind::Watching { "Everything" } else { label }) } } } }
        div.row {
            label.grow { "Looks like" select name="cards" { option value="" { "Posters with facts beside them" } option value="posters" selected[p.posters] { "Only posters" } } }
            label.grow { "Opens on" select name="opens" {
                option value="" { "This month" }
                option value="next" selected[p.opens == "next"] { "Next month" }
                option value="month" selected[fixed.is_some()] { "The month below" }
            } }
        }
        div.row {
            label.grow { "Month, if it opens on one" input type="month" name="month" value=(fixed.map(day::month_name).unwrap_or_default()); }
            label.grow { "Time zone" input name="zone" list="zones" value=(p.zone) placeholder=(u.zone_name); }
        }
        (shell::check("seen", "yes", p.seen, shell::text("Show visitors which ones I've seen")))
    }
}

fn read(p: &Posted) -> Page {
    let f = &p.form;
    Page {
        kind: Kind::parse(f.get("kind")).unwrap_or(Kind::Premieres),
        posters: f.get("cards") == "posters",
        zone: f.get("zone").trim().into(),
        opens: if f.get("opens") == "month" { f.get("month").into() } else { f.get("opens").into() },
        seen: f.has("seen"),
    }
}

async fn list(State(app): State<Arc<App>>, u: User, Query(q): Query<Of>) -> Res<Html> {
    let fresh = Page { kind: Kind::parse(&q.kind).unwrap_or(Kind::Premieres), posters: u.prefs.posters, ..Page::default() };
    let all = app.shares(&u).await?;
    let ending = ending();
    let body = html! {
        p { a href="/calendar" { "‹ Calendar" } }
        h1 { "Shared calendars" }
        p { "A shared page shows what you marked as watching to anyone who has its address. They don't need an account, and can't change anything." }
        section.panel.stack {
            h2 { "Share a calendar" }
            (new(&u, &fresh, &ending))
        }
        @for s in &all { section.panel { (mine(&u, s, &ending)) } }
        (shell::zones())
    };
    Ok(page(&app, &u, "Shared calendars", At::Calendar, "mid stack", body))
}

fn ending() -> Html {
    html! { input name="ending" maxlength="40" pattern=r"[A-Za-z0-9\-]{3,40}" placeholder="my-calendar"; }
}

fn new(u: &User, start: &Page, ending: &Html) -> Html {
    html! {
        form.stack method="post" action="/shares" {
            (csrf(u))
            (fields(start, u))
            label { "Ending of the address, if you want one that's easy to remember" (ending) }
            p { button.main { "Share it" } }
        }
    }
}

/// The same choices beside the calendar.
pub async fn panel(app: &App, u: &User, q: &Q) -> Res<Html> {
    let start = Page { kind: q.kind, posters: u.prefs.posters, ..Page::default() };
    let (all, feeds, views, ending) = (app.shares(u).await?, app.feeds(u).await?, app.views(u).await?, ending());
    Ok(html! {
        header { h2 { "Share" } span.grow {} (stay(&q.beside(Side::Nothing), html! { "✕" span.sr { "Close" } }, "btn small plain")) }
        p.dim { "A shared page shows what you marked as watching to anyone who has its address. They don't need an account, and can't change anything." }
        @for s in &all {
            details.fact name="fact" open[all.len() == 1] {
                summary { span.grow { b { (s.page.kind.label()) } span.says { span.faint { (s.address.split_once("://").map_or("", |a| a.1)) } } } }
                div.values { (mine(u, s, &ending)) }
            }
        }
        details.fact name="fact" open[all.is_empty()] {
            summary { span.grow { b { "Share a page" } span.says { span.faint { "Make a new address" } } } }
            div.values { (new(u, &start, &ending)) }
        }
        details.fact name="fact" {
            summary { span.grow { b { "Subscribe in another calendar" } span.says { span.faint { @if feeds.is_empty() { "Google, Apple, Outlook and others" } @else { (feeds.len()) " in use" } } } } }
            div.values {
                @if !feeds.is_empty() { (feed_list(u, &feeds)) }
                (feed_form(u, Some((q.kind, write_query(q.kind, &q.filter))), &views))
            }
        }
        (shell::zones())
    })
}

fn mine(u: &User, s: &Share, ending: &Html) -> Html {
    let id = s.id.to_string();
    html! {
        div.stack {
            div.row {
                span.grow { a href=(s.address) { (s.address) } br; span.faint { (s.page.kind.label()) @if s.page.seen { ", with what you've seen" } @if s.in_posts { ", written under your posts" } } }
                input.sr id={ "s" (id) } value=(s.address) readonly tabindex="-1" aria-hidden="true";
                button.small data-copy={ "#s" (id) } { "Copy" }
                a.btn.small href={ "/shares/" (id) "/picture" } { "Preview picture" }
                (act(u, "/shares/do", &[("do", "post"), ("id", if s.in_posts { "0" } else { &id })], "small", if s.in_posts { "Take off my posts" } else { "Put under my posts" }))
            }
            details {
                summary { "Change" }
                div.stack {
                    form.stack method="post" action="/shares/do" {
                        (csrf(u))
                        input type="hidden" name="do" value="change";
                        input type="hidden" name="id" value=(id);
                        (fields(&s.page, u))
                        p { button.main { "Save" } }
                    }
                    form.stack method="post" action="/shares/do" {
                        (csrf(u))
                        input type="hidden" name="do" value="move";
                        input type="hidden" name="id" value=(id);
                        label { "New ending. Leave it empty for one nobody can guess" (ending) }
                        p.faint { "The address it has now stops working, and nobody else can take it." }
                        p { button { "Change the address" } }
                    }
                    (shell::ask(u, "/shares/do", &[("do", "remove"), ("id", &id)], "Remove", "The address will stop working.", "Remove it"))
                }
            }
        }
    }
}

async fn make(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.make_share(&p.user, &read(&p), p.form.get("ending")).await?;
    Ok(p.done())
}

async fn change(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let id = p.form.number("id")?;
    match p.form.get("do") {
        "post" => app.share_in_posts(&p.user, id).await?,
        "change" => app.change_share(&p.user, id, &read(&p)).await?,
        "move" => drop(app.move_share(&p.user, id, p.form.get("ending")).await?),
        "remove" => app.remove_share(&p.user, id).await?,
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    Ok(p.done())
}

/// Where the picture of one month of a shared page is. The address differs whenever the picture does.
fn card_address(path: &str, q: &Of, month: i64, p: &Preview) -> String {
    let of = q.with(&format!("{path}/card.jpg"), "month", &day::month_name(month));
    format!("{}&v={}", of.trim_start_matches('/'), p.version())
}

async fn choose(State(app): State<Arc<App>>, u: User, Path(id): Path<i64>, Query(q): Query<Of>) -> Res<Html> {
    let c = app.could_feature(&u, id, day::parse_month(&q.month)).await?;
    let at = |m: i64| format!("/shares/{id}/picture?month={}", day::month_name(m));
    // Drawn from what is stored, exactly as a visitor's would be.
    let path = c.share.address.strip_prefix(&app.cfg.link("/")).unwrap_or_default();
    let p = app.preview(&app.shared(path, Visit { month: Some(c.month), ..Visit::default() }).await?).await?;
    let body = html! {
        p { a href="/shares" { "‹ Shared calendars" } }
        div.row.moves {
            a.btn href=(at(c.month - 1)) rel="prev" aria-label="Previous month" { "‹" }
            h1 { "Preview picture, " (day::month_label(c.month)) }
            a.btn href=(at(c.month + 1)) rel="next" aria-label="Next month" { "›" }
        }
        p { "Discord and other sites show this picture when you post " a href=(c.share.address) { (c.share.address) } "." }
        img.preview-card src={ "/" (card_address(path, &Of::default(), c.month, &p)) } width="1200" height="630" alt=(format!("{}, {}", day::month_label(c.month), p.count()));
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

/// What the address of a visit says, after the question mark. Everything is optional.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Of {
    month: String,
    kind: String,
    cards: String,
    zone: String,
}

impl Of {
    fn visit(&self) -> Visit {
        Visit {
            month: day::parse_month(&self.month),
            kind: Kind::parse(&self.kind),
            zone: Some(self.zone.clone()).filter(|z| tz::TimeZone::get(z).is_ok()),
        }
    }

    /// The address of the same page with one thing different.
    fn with(&self, path: &str, name: &str, value: &str) -> String {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        for (n, v) in [("kind", &self.kind), ("month", &self.month), ("cards", &self.cards), ("zone", &self.zone)] {
            let v = if n == name { value } else { v };
            if !v.is_empty() {
                q.append_pair(n, v);
            }
        }
        let q = q.finish();
        if q.is_empty() { format!("/{path}") } else { format!("/{path}?{q}") }
    }
}

/// The three forms an address can have: random, a user name from the previous version, and chosen.
fn path(form: &str, name: &str) -> Res<String> {
    if !["s", "u", "c"].contains(&form) {
        return Err(Fail::new(404, "There's nothing at this address."));
    }
    Ok(format!("{form}/{}", if form == "s" { name.to_string() } else { name.to_lowercase() }))
}

async fn visit(
    State(app): State<Arc<App>>,
    Path((form, name)): Path<(String, String)>,
    Query(q): Query<Of>,
    headers: HeaderMap,
) -> Res<Html> {
    let path = path(&form, &name)?;
    app.watch_proxy();
    // Someone who is signed in gets a way back to their own calendar.
    let visitor = app.session_user(&headers).await.ok().flatten();
    let mut s = app.shared(&path, q.visit()).await?;
    app.dress(&s.owner, &mut s.cards).await?;
    let (u, today) = (&s.owner, s.owner.today());
    let at = |m: i64| q.with(&path, "month", &day::month_name(m));
    let what = format!("{}, {}", s.kind.label(), day::month_label(s.month));
    let preview = app.preview(&s).await?;
    let about = format!("{} on {}'s calendar", preview.count(), u.name);
    let picture = app.cfg.link(&format!("/{}", card_address(&path, &q, s.month, &preview)));
    let posters = if q.cards.is_empty() { s.page.posters } else { q.cards == "posters" };
    let look = |cards: &str, label: &str, on: bool| html! { a.btn.small.on[on] href=(q.with(&path, "cards", cards)) { (label) } };
    let bar = Bar {
        side: html! {},
        lead: shell::steps(
            &at(s.month - 1),
            html! { h1 { span.words { (day::month_label(s.month)) } span.short aria-hidden="true" { (day::date(day::month_start(s.month)).strftime("%b %Y").to_string()) } } },
            &at(s.month + 1),
            "month",
        ),
        controls: html! {
            details.menu.left {
                summary.pill.arrow { (shell::label("📡", if s.kind == Kind::Watching { "Everything" } else { s.kind.label() })) }
                nav aria-label="Which calendar" { @for (k, slug, label) in Kind::EVERY { a href=(q.with(&path, "kind", slug)) aria-current=[(k == s.kind).then_some("page")] { (if k == Kind::Watching { "Everything" } else { label }) } } }
            }
            details.menu.left {
                summary.pill { (shell::label("🎛️", "View")) }
                div.view {
                    span { "🎬 Cards" }
                    div.row { (look("beside", "Poster beside", !posters)) (look("posters", "Poster only", posters)) }
                    span { "🌐 Time zone" }
                    form.row method="get" action={ "/" (path) } {
                        @for (n, v) in [("kind", &q.kind), ("month", &q.month), ("cards", &q.cards)] { @if !v.is_empty() { input type="hidden" name=(n) value=(v); } }
                        input.grow name="zone" list="zones" value=(u.zone_name) aria-label="Time zone";
                        (shell::zones())
                        button.small { "Change" }
                        button.small type="button" data-here="zone" { "Use mine" }
                    }
                }
            }
        },
        count: html! { "What " (u.name) " is watching · 📊 " (s.cards.iter().map(|c| c.title).collect::<BTreeSet<_>>().len()) },
        acts: html! {
            @if let Some(v) = &visitor {
                @if v.id == u.id { a.pill href="/calendar?share=open" { (shell::label("🔗", "Change")) } }
                a.pill href="/calendar" { (shell::label("📅", "My calendar")) }
            }
        },
    };
    let some: BTreeSet<i64> = s.cards.iter().map(|c| c.day).collect();
    let body = html! {
        (strip(s.month, None, |d| some.contains(&d).then(|| format!("#d{d}"))))
        (listing(&s, &path, &q, posters, today))
    };
    let address = app.cfg.link(&if q.month.is_empty() { q.with(&path, "", "") } else { at(s.month) });
    Ok(shell::public(&what, &about, Some(&picture), &address, bar, body))
}

fn listing(s: &Shared, path: &str, q: &Of, posters: bool, today: i64) -> Html {
    let details = q.with(path, "month", &day::month_name(s.month)).replacen(path, &format!("{path}/title/#"), 1);
    html! {
        div hx-boost="true" hx-push-url="false" hx-target="#panel" hx-swap="innerHTML show:none" {
            @for group in s.cards.chunk_by(|a, b| a.day == b.day) {
                @let d = group[0].day;
                (day_of(d, d == today, group.len(), posters, html! { @for c in group { (card(&s.owner, c, false, &details.replacen('#', &c.title.to_string(), 1))) } }))
            }
        }
        @if s.cards.is_empty() { div.panel.empty { p { "Nothing this month." } } }
    }
}

/// The picture other sites show of a shared page.
async fn visit_card(State(app): State<Arc<App>>, Path((form, name)): Path<(String, String)>, Query(q): Query<Of>) -> Res<Response> {
    let path = path(&form, &name)?;
    app.watch_proxy();
    let p = app.preview(&app.shared(&path, q.visit()).await?).await?;
    let body = app.draw_card(&p).await?;
    // The address changes with the picture, so whoever has it needn't ask again soon.
    let keep = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=3600")];
    Ok((keep, body.as_ref().clone()).into_response())
}

/// Details for a visitor, and only of titles the shared page itself lists.
async fn visit_title(
    State(app): State<Arc<App>>,
    Path((form, name, id)): Path<(String, String, i64)>,
    Query(q): Query<Of>,
    headers: HeaderMap,
) -> Res<Html> {
    let path = path(&form, &name)?;
    let s = app.shared(&path, q.visit()).await?;
    if !s.cards.iter().any(|c| c.title == id) {
        return Err(Fail::missing("title on this page"));
    }
    let mut d = app.details(&s.owner, id).await?;
    // What the owner has seen and marked is theirs to tell.
    (d.mark, d.watching, d.own_history) = (Mark::None, false, false);
    d.seasons.iter_mut().for_each(|x| x.tracked = false);
    if !s.page.seen {
        d.last_seen = None;
        d.seasons.iter_mut().for_each(|x| {
            x.watched = 0;
            x.episodes.iter_mut().for_each(|e| e.seen = None);
        });
    }
    let over = headers.contains_key("hx-request");
    let panel = title::panel(&s.owner, &d, over, false, None);
    if over {
        return Ok(panel);
    }
    Ok(shell::public(
        &d.title.name,
        "",
        None,
        &app.cfg.link(&format!("/{path}/title/{id}")),
        Bar::default(),
        html! { p { a href={ "/" (path) } { "‹ Back" } } div.panel { (panel) } },
    ))
}
