//! What is new on a month of the calendar: the button at the edge of the screen, and the list it opens.

use super::{
    assets::icon,
    calendar::{Q, Side, brief, buttons, card},
    filters::stay,
    shell::csrf,
};
use crate::{
    App, arrivals,
    auth::{Posted, User, safe_next},
    calendar::{Ask, Card, Found, Mark},
    error::{Fail, Res},
};
use axum::{
    Router,
    extract::State,
    response::{IntoResponse, Redirect, Response},
    routing::post,
};
use distrakkl_rules::text::number;
use maud::{Html, html};
use std::{collections::BTreeSet, sync::Arc};

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/calendar/new", post(seen))
}

/// Each new title once, on the first day it is on.
fn news(found: &Found) -> Vec<&Card> {
    let mut once = BTreeSet::new();
    found.cards.iter().filter(|c| c.new && once.insert((c.title, c.season))).collect()
}

/// The button, which is only there while something is new. Its place is always there, so that it
/// can come and go while titles are marked.
pub fn tab(q: &Q, found: &Found, swap: bool) -> Html {
    let n = if q.by_month() { news(found).len() } else { 0 };
    let to = q.beside(if q.side == Side::New { Side::Nothing } else { Side::New });
    html! {
        span id="new-tab" hx-swap-oob=[swap.then_some("true")] {
            @if n > 0 { (stay(&to, html! { (icon("sparkle")) b.n { (number(n)) } span.words { "New since last time" } }, "tab news")) }
        }
    }
}

pub fn panel(u: &User, q: &Q, found: &Found) -> Html {
    html! {
        header { h2 { "New" } span.grow {} (stay(&q.beside(Side::Nothing), html! { "✕" span.sr { "Close" } }, "btn small plain")) }
        (list(u, q, found, false))
    }
}

/// The titles, each with its card beside it when pointed at.
fn list(u: &User, q: &Q, found: &Found, swap: bool) -> Html {
    let all = news(found);
    let back = q.beside(Side::Nothing);
    html! {
        div id="news" hx-swap-oob=[swap.then_some("true")] {
            @if all.is_empty() { p.dim { "Nothing is new here. What appears on this month from now on is listed until you've seen it." } }
            @else {
                p.dim { (number(all.len())) (if all.len() == 1 { " title has" } else { " titles have" }) " appeared on this month since you last pressed Got it." }
                ul hx-boost="true" hx-push-url="false" hx-target="#panel" hx-swap="innerHTML show:none" {
                    @for c in &all {
                        li {
                            a.which href={ "/title/" (c.title) } {
                                @match &c.picture { Some(p) => img src=(p) alt="" loading="lazy" width="36" height="54";, None => span.none {} }
                                span { b { (c.name) } span.dim { (brief(c.day)) @if let Some(o) = c.occasion() { " · " (o) } @if !c.network.is_empty() { " · " (c.network) } } }
                            }
                            (buttons(u, c.title, c.season, c.mark))
                            // Only to be looked at. Everything on it is a press away in the details.
                            div.glance inert { (card(u, &Card { new: false, ..(*c).clone() }, false, "")) }
                        }
                    }
                }
                form method="post" action="/calendar/new" hx-post="/calendar/new" hx-target="main" hx-select="main" hx-select-oob="#top,#side" hx-swap="outerHTML show:none" hx-replace-url=(back) {
                    (csrf(u))
                    input type="hidden" name="page" value=(back);
                    @for c in &all { input type="hidden" name="seen" value={ (c.title) "-" (c.season) }; }
                    footer { button.main { "✓ Got it" } span.faint { "Clears the list. The titles stay on the calendar." } }
                }
            }
        }
    }
}

/// What a page shows differently once a title on it is marked: its buttons, wherever they are, and
/// what is new. Nothing when the page isn't a calendar.
pub async fn after(app: &App, u: &User, page: &str, title: i64, season: i64, mark: Mark) -> Res<Html> {
    let raw = page.strip_prefix("/calendar").map(|r| r.trim_start_matches('?').split('#').next().unwrap_or(""));
    let q = raw.map(|r| Q::read(r, u));
    let found = match &q {
        Some(q) if q.by_month() => Some(app.month_with_news(u, q.month(), &Ask { hidden: true, ..q.ask() }).await?),
        _ => None,
    };
    // The same title can be there for several seasons.
    let mut seasons = BTreeSet::from([season]);
    if let Some(f) = &found {
        seasons.extend(f.cards.iter().filter(|c| c.title == title).map(|c| c.season));
    }
    Ok(html! {
        @for s in &seasons { (super::calendar::buttons_on(u, title, *s, mark, true)) }
        @if let (Some(q), Some(f)) = (&q, &found) {
            (tab(q, f, true))
            @if q.side == Side::New { (list(u, q, f, true)) }
        }
    })
}

async fn seen(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let page = safe_next(p.form.get("page"));
    let q = Q::read(page.strip_prefix("/calendar?").ok_or_else(|| Fail::missing("page"))?, &p.user);
    let which = arrivals::read(&p.form.all("seen").collect::<Vec<_>>().join(" "));
    app.seen_news(&p.user, q.kind, q.month(), Some(which)).await?;
    Ok(Redirect::to(page).into_response())
}
