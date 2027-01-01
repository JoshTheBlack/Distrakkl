//! Shared pages: making them, and what visitors see.

use super::{
    assets::icon,
    calendar::{Q, Sheet, Side, brief, card, day_of, feed_form, feed_list, strip},
    filters::stay,
    shell::{self, Bar, csrf},
    title,
};
use crate::{
    App,
    auth::{Posted, User},
    calendar::{Kind, Mark},
    drawing::Preview,
    error::{Fail, Res},
    shares::{MOST, Page, Shared, Visit, in_month},
};
use axum::{
    Router,
    extract::{Path, Query, State},
    http::{HeaderMap, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_rules::day;
use jiff::tz;
use maud::{Html, html};
use serde::Deserialize;
use std::{collections::BTreeSet, sync::Arc};

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/shares", post(make))
        .route("/shares/do", post(change))
        .route("/shares/{id}/picture", post(chosen))
        .route("/{form}/{name}", get(visit))
        .route("/{form}/{name}/card.jpg", get(visit_card))
        .route("/{form}/{name}/title/{id}", get(visit_title))
}

/// What a link needs to change only what is in the panel.
pub fn within(to: &str, label: Html, class: &str) -> Html {
    html! { a class=(class) href=(to) hx-get=(to) hx-target="#side" hx-select="#side > *" hx-swap="innerHTML scroll:top" hx-replace-url="true" { (label) } }
}

/// The page a form was on, with something else in its panel.
pub fn beside(p: &Posted, sheet: Sheet) -> String {
    let raw = p.back.strip_prefix("/calendar?").unwrap_or("");
    Q::read(raw.split('#').next().unwrap_or(""), &p.user).beside(Side::Share(sheet))
}

/// A form in the panel. `auto` sends it with every change, `next` says it leads to another part.
fn form(u: &User, to: &str, fields: &[(&str, &str)], auto: bool, next: bool, body: Html) -> Html {
    let swap = if next { "innerHTML scroll:top" } else { "innerHTML" };
    html! {
        form.stack method="post" action=(to) hx-post=(to) hx-trigger=[auto.then_some("change")] hx-target="#side" hx-select="#side > *" hx-swap=(swap) hx-replace-url="true" hx-sync="this:queue last" {
            (csrf(u))
            @for (n, v) in fields { input type="hidden" name=(n) value=(v); }
            (body)
        }
    }
}

/// The choices about a shared page, for a new one or one there is. `month` is the one to start from
/// when choosing a certain month.
fn fields(p: &Page, u: &User, month: i64) -> Html {
    let fixed = day::parse_month(&p.opens);
    html! {
        label { "What it shows" select id="share-kind" name="kind" { @for (k, slug, label) in Kind::EVERY { option value=(slug) selected[k == p.kind] { (if k == Kind::Watching { "Everything" } else { label }) } } } }
        label { "Looks like" select id="share-cards" name="cards" { option value="" { "Posters with facts beside them" } option value="posters" selected[p.posters] { "Only posters" } } }
        label { "Opens on" select id="share-opens" name="opens" {
            option value="" { "This month" }
            option value="next" selected[p.opens == "next"] { "Next month" }
            option value="month" selected[fixed.is_some()] { "A certain month" }
        } }
        label.which { "Which month" input id="share-month" type="month" name="month" value=(day::month_name(fixed.unwrap_or(month))); }
        label { "Time zone" input id="share-zone" name="zone" list="zones" value=(p.zone) placeholder=(u.zone_name); }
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

fn ending() -> Html {
    html! { input name="ending" maxlength="40" pattern=r"[A-Za-z0-9\-]{3,40}" placeholder="my-calendar"; }
}

fn plain(address: &str) -> &str {
    address.split_once("://").map_or(address, |a| a.1)
}

/// Everything about sharing, beside the calendar.
pub async fn panel(app: &App, u: &User, q: &Q, sheet: Sheet) -> Res<Html> {
    let to = |s: Sheet| q.beside(Side::Share(s));
    let (title, body) = match sheet {
        Sheet::All => ("Share".into(), all(app, u, &to).await?),
        Sheet::New => {
            let start = Page { kind: q.kind, posters: u.prefs.posters, ..Page::default() };
            let body = html! {
                p.dim { "The page shows what you marked as watching to anyone who has its address. They don't need an account, and can't change anything." }
                (form(u, "/shares", &[], false, true, html! {
                    (fields(&start, u, q.month()))
                    label { "Ending of the address, if you want one that's easy to remember" (ending()) }
                    p { button.main { "Make the page" } }
                }))
                (shell::zones())
            };
            ("New shared page".into(), body)
        }
        Sheet::Feed => {
            let body = html! {
                p.dim { "Google Calendar, Apple Calendar, Outlook and others can show any of these calendars and keep them up to date." }
                (feed_form(u, q, &app.views(u).await?))
            };
            ("Other calendar apps".into(), body)
        }
        Sheet::One(id, month) => one(app, u, &to, id, month.unwrap_or(q.month())).await?,
    };
    Ok(html! {
        header {
            @if sheet != Sheet::All { (within(&to(Sheet::All), html! { (icon("left")) span.sr { "Everything shared" } }, "step")) }
            h2 { (title) }
            span.grow {}
            (stay(&q.beside(Side::Nothing), html! { "✕" span.sr { "Close" } }, "btn small plain"))
        }
        div.sheet { (body) }
    })
}

/// What someone shares now.
async fn all(app: &App, u: &User, to: &impl Fn(Sheet) -> String) -> Res<Html> {
    let (shares, feeds) = (app.shares(u).await?, app.feeds(u).await?);
    Ok(html! {
        section.stack {
            div.row { h3.grow { "Pages for others" } (within(&to(Sheet::New), html! { "+ New" }, "btn small")) }
            @if shares.is_empty() { p.dim { "A page anyone with its address can open, showing what you're watching." } }
            @for s in &shares {
                @let id = s.id.to_string();
                div.shared {
                    b { (s.page.kind.label()) }
                    @if s.in_posts { " " span.tag.gold { "Under your posts" } }
                    @if s.page.seen { " " span.tag { "Shows what you've seen" } }
                    span.address id={ "s" (id) } title=(s.address) { (plain(&s.address)) }
                    div.row {
                        (within(&to(Sheet::One(s.id, None)), html! { "Edit" }, "btn small main"))
                        button.small type="button" data-copy=(s.address) { "Copy" }
                        a.btn.small href=(s.address) target="_blank" { "Open" }
                    }
                }
            }
        }
        section.stack {
            div.row { h3.grow { "Other calendar apps" } (within(&to(Sheet::Feed), html! { "+ New" }, "btn small")) }
            @if feeds.is_empty() { p.dim { "Your calendar inside Google, Apple, Outlook and others." } } @else { (feed_list(u, &feeds)) }
        }
    })
}

/// One shared page: its address, its picture, and everything that can be changed about it.
async fn one(app: &App, u: &User, to: &impl Fn(Sheet) -> String, id: i64, month: i64) -> Res<(String, Html)> {
    let c = app.could_feature(u, id, Some(month)).await?;
    let (s, name) = (&c.share, id.to_string());
    // Drawn from what is stored, exactly as a visitor's would be.
    let path = s.address.strip_prefix(&app.cfg.link("/")).unwrap_or_default();
    let p = app.preview(&app.shared(path, Visit { month: Some(c.month), ..Visit::default() }).await?).await?;
    let at = |n: i64, what: &str, i: &str| within(&to(Sheet::One(id, Some(c.month + n))), html! { (icon(i)) span.sr { (what) } }, "step");
    let full = c.titles.iter().filter(|t| t.chosen).count() >= MOST;
    let body = html! {
        section.stack {
            div.shared {
                span.address title=(s.address) { (plain(&s.address)) }
                div.row {
                    button.small.main type="button" data-copy=(s.address) { "Copy" }
                    a.btn.small href=(s.address) target="_blank" { "Open" }
                }
            }
            (form(u, "/shares/do", &[("do", "post"), ("id", if s.in_posts { "0" } else { &name })], false, false, html! {
                button.toggle role="switch" aria-checked=(if s.in_posts { "true" } else { "false" }) { span.grow { "Put its address under my Distrakt posts" } i {} }
            }))
            p.faint { "The posts of each month link to that month." }
        }
        section.stack {
            h3 { "The page" }
            (form(u, "/shares/do", &[("do", "change"), ("id", &name)], true, false, html! { (fields(&s.page, u, c.month)) button.noscript { "Save" } }))
        }
        section.stack {
            div.row { h3.grow { "Preview picture" } (at(-1, "Previous month", "left")) b { (day::month_label(c.month)) } (at(1, "Next month", "right")) }
            p.dim { "Discord and other sites show this when you post the link to this month." }
            p { button.small type="button" data-copy=(app.cfg.link(&in_month(path, c.month))) { "Copy the link to " (day::month_label(c.month)) } }
            img.preview-card src={ "/" (card_address(path, &Of::default(), c.month, &p)) } width="1200" height="630" alt=(format!("{}, {}", day::month_label(c.month), p.count()));
            @if c.titles.is_empty() { p.dim { "Nothing this month." } }
            @else {
                p.dim { "Choose up to " (MOST) " titles that must be in it. The best known fill the places that are left." @if c.titles.iter().any(|t| t.occasion != Some("New series")) { " A gold edge marks a new series." } }
                (form(u, &format!("/shares/{id}/picture"), &[("month", &day::month_name(c.month))], true, false, html! {
                    div.values id="share-titles" {
                        @if c.titles.len() > 12 { input type="search" data-narrow placeholder="Find" aria-label="Find a title" autocomplete="off"; }
                        ul.keep { @for t in &c.titles { li {
                            label.check { input id={ "in" (t.title) } type="checkbox" name="title" value=(t.title) checked[t.chosen] disabled[full && !t.chosen]; span.grow { (t.name) " " span.faint { (brief(t.day)) @if let Some(o) = t.occasion { ", " (o.to_lowercase()) } } } }
                        } } }
                    }
                    button.noscript { "Save" }
                }))
            }
        }
        section.stack {
            details {
                summary id="share-move" { "Change the address" }
                (form(u, "/shares/do", &[("do", "move"), ("id", &name)], false, false, html! {
                    label { "New ending. Leave it empty for one nobody can guess" (ending()) }
                    p.faint { "The address it has now stops working, and nobody else can take it." }
                    p { button { "Change it" } }
                }))
            }
            details {
                summary.bad id="share-remove" { "Remove this page" }
                (form(u, "/shares/do", &[("do", "remove"), ("id", &name)], false, true, html! { p { "The address will stop working." } p { button.risky { "Remove it" } } }))
            }
        }
        (shell::zones())
    };
    Ok((s.page.kind.label().into(), body))
}

async fn make(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let address = app.make_share(&p.user, &read(&p), p.form.get("ending")).await?;
    let made = app.shares(&p.user).await?.into_iter().find(|s| s.address == address);
    Ok(Redirect::to(&beside(&p, made.map_or(Sheet::All, |s| Sheet::One(s.id, None)))).into_response())
}

async fn change(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let id = p.form.number("id")?;
    match p.form.get("do") {
        "post" => app.share_in_posts(&p.user, id).await?,
        "change" => app.change_share(&p.user, id, &read(&p)).await?,
        "move" => drop(app.move_share(&p.user, id, p.form.get("ending")).await?),
        "remove" => {
            app.remove_share(&p.user, id).await?;
            return Ok(Redirect::to(&beside(&p, Sheet::All)).into_response());
        }
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    Ok(p.done())
}

/// Where the picture of one month of a shared page is. The address differs whenever the picture does.
fn card_address(path: &str, q: &Of, month: i64, p: &Preview) -> String {
    let of = q.with(&format!("{path}/card.jpg"), "month", &day::month_name(month));
    format!("{}&v={}", of.trim_start_matches('/'), p.version())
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
    (d.mark, d.watching, d.put_off, d.own_history) = (Mark::None, false, false, false);
    d.seasons.iter_mut().for_each(|x| (x.tracked, x.put_off) = (false, false));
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
