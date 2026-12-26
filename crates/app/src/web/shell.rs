//! The frame around every page, and the parts pages are made of.

use super::assets;
use crate::{App, auth::User};
use maud::{DOCTYPE, Html, html};

/// htmx with every option that could run code from a page, or leave copies behind, switched off.
const HTMX: &str = r#"{"allowEval":false,"allowScriptTags":false,"selfRequestsOnly":true,"historyCacheSize":0,"refreshOnHistoryMiss":true,"includeIndicatorStyles":false,"scrollBehavior":"auto"}"#;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Which part of the app a page belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum At {
    Calendar,
    Distrakt,
    Ranker,
    Admin,
    Account,
    Elsewhere,
}

fn head(title: &str, csrf: &str) -> Html {
    html! {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="theme-color" content="#0a0c10";
                meta name="htmx-config" content=(HTMX);
                @if !csrf.is_empty() { meta name="csrf" content=(csrf); }
                title { (title) " · Distrakkl" }
                link rel="icon" href=(assets::url("icon.svg"));
                link rel="stylesheet" href=(assets::url("app.css"));
                script defer src=(assets::url("htmx.js")) {}
                script defer src=(assets::url("sortable.js")) {}
                script defer src=(assets::url("app.js")) {}
    }
}

fn document(title: &str, csrf: &str, body: Html) -> Html {
    html! { (DOCTYPE) html lang="en" { head { (head(title, csrf)) link rel="manifest" href="/manifest.webmanifest"; link rel="apple-touch-icon" href=(assets::url("app-full.png")); } body { (body) } } }
}

/// What a page puts in the bar at the top of every page.
#[derive(Default)]
pub struct Bar {
    /// Beside the name of the app: what is being looked at, and the way to what is next to it.
    pub lead: Html,
    /// Beside that: ways of looking at it.
    pub controls: Html,
    /// At the other side: how much there is.
    pub count: Html,
    /// And what can be done here.
    pub acts: Html,
    /// Something that stays open beside the page.
    pub side: Html,
}

impl Bar {
    pub fn titled(title: &str) -> Self {
        Self { lead: html! { span.here { (title) } }, ..Self::default() }
    }
}

/// The previous and next month (or day) around a title.
pub fn steps(before: &str, title: Html, after: &str, what: &str) -> Html {
    html! {
        nav.steps aria-label=(what) {
            a.step href=(before) rel="prev" aria-label={ "Previous " (what) } title={ "Previous " (what) } { (assets::icon("left")) }
            (title)
            a.step href=(after) rel="next" aria-label={ "Next " (what) } title={ "Next " (what) } { (assets::icon("right")) }
        }
    }
}

/// A label in the bar whose emoji stays when there is no room for words.
pub fn label(emoji: &str, words: &str) -> Html {
    html! { span aria-hidden="true" { (emoji) } " " span.words { (words) } }
}

pub fn page(app: &App, u: &User, title: &str, at: At, width: &str, body: Html) -> Html {
    let bar = Bar::titled(match at {
        At::Calendar => "Calendar",
        At::Distrakt => "",
        At::Ranker => "Rankings",
        At::Admin => "Admin",
        At::Account => "Account",
        At::Elsewhere => "",
    });
    page_with(app, u, title, at, width, bar, body)
}

pub fn page_with(app: &App, u: &User, title: &str, at: At, width: &str, bar: Bar, body: Html) -> Html {
    let here = |a: At| (a == at).then_some("page");
    let news = u.prefs.news != VERSION;
    document(
        title,
        &u.form_token,
        html! {
            header.top id="top" {
                div.lead {
                    @if at == At::Distrakt { a.brand.distrakt href="/distrakt" { img src=(assets::url("discord.svg")) alt="" width="33" height="26"; "Distrakt" } }
                    @else { a.brand href="/" { img src=(assets::url("wordmark.svg")) alt="Distrakkl" width="175" height="34"; } }
                    (bar.lead)
                    (bar.controls)
                }
                div.end {
                    span.count { (bar.count) }
                    button.pill type="button" popovertarget="find" { (label("🔍", "Search")) }
                    (bar.acts)
                    details.menu {
                        summary.pill.unread[news] { (label("☰", "Menu")) }
                        nav aria-label="Main" {
                            a href="/account" aria-current=[here(At::Account)] { @if u.picture.is_some() { (avatar(u.picture.as_deref(), &u.name)) " " (u.name) } @else { "👤 Account" } }
                            a href="/calendar" aria-current=[here(At::Calendar)] { "📅 Calendar" }
                            a href="/ranker" aria-current=[here(At::Ranker)] { "🏆 Rankings" }
                            a href="/distrakt" aria-current=[here(At::Distrakt)] { "🧵 Distrakt" }
                            @if u.admin { a href="/admin" aria-current=[here(At::Admin)] { "🛠️ Admin" } }
                            a href="/news" { "📜 What's new" @if news { " " span.tag.gold { "New" } } }
                            a href="/api/docs" { "🔌 API" }
                            form method="post" action="/logout" { (csrf(u)) button { "🚪 Sign out" } }
                        }
                    }
                }
            }
            div id="find" popover="auto" {
                form.search action="/search" role="search" {
                    input type="search" name="q" placeholder="Find a title" aria-label="Find a title" maxlength="100" autocomplete="off" autofocus hx-get="/search/quick" hx-trigger="input changed delay:200ms" hx-target="next .lines" hx-sync="this:replace";
                    ul.lines tabindex="-1" {}
                    p.faint { "Titles the calendar already has show up as you type. Press Enter to search everywhere." }
                }
            }
            @if app.cfg.rehearsal {
                div.banner {
                    span.grow {
                        "Rehearsal copy: nothing you do here reaches the real one, or any other service."
                        @if u.seen_by.is_some() { " You are looking at the app as " b { (u.name) } "." }
                    }
                    @if u.seen_by.is_some() { form method="post" action="/view-as" { (csrf(u)) button.small { "Back to yourself" } } }
                }
            }
            main class=(width) { (body) }
            @if matches!(at, At::Calendar | At::Ranker) {
                // Outside of the panel, so that it stays as wide as it was while its contents change.
                input.sr id="wide" type="checkbox" aria-label="Wider panel";
                label.widen for="wide" title="Wider or narrower" { (assets::icon("left")) }
                (side(bar.side))
            }
            (credits())
            dialog id="panel" aria-label="Details" {}
            // What can be done with something small, beside it.
            div id="offer" popover="auto" {}
            div id="notices" role="status" {}
        },
    )
}

/// What is open beside a page.
pub fn side(body: Html) -> Html {
    html! { aside id="side" aria-label="Options" { (body) } }
}

/// Where the information comes from. TMDB's terms ask for its mark and this sentence.
fn credits() -> Html {
    html! {
        footer.faint {
            a href="https://www.themoviedb.org" rel="noopener" { img src=(assets::url("tmdb.svg")) alt="TMDB" height="14"; }
            span { "This product uses the TMDB API but is not endorsed or certified by TMDB. Calendars also come from " a href="https://simkl.com" rel="noopener" { "Simkl" } " and " a href="https://trakt.tv" rel="noopener" { "Trakt" } "." }
        }
    }
}

/// A page for someone who isn't signed in.
pub fn outside(title: &str, body: Html) -> Html {
    document(
        title,
        "",
        html! { main.narrow.stack { a.brand href="/" { img src=(assets::url("wordmark.svg")) alt="Distrakkl" height="34"; } div.panel.stack { (body) } } div id="notices" role="status" {} },
    )
}

/// A page for anyone, with what other sites need to show a preview of it.
pub fn public(title: &str, about: &str, picture: Option<&str>, address: &str, bar: Bar, body: Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                (head(title, ""))
                meta name="robots" content="noindex";
                meta property="og:title" content=(title);
                meta property="og:description" content=(about);
                meta property="og:url" content=(address);
                meta property="og:site_name" content="Distrakkl";
                @if let Some(p) = picture {
                    meta property="og:image" content=(p);
                    meta property="og:image:width" content="1200";
                    meta property="og:image:height" content="630";
                    meta name="twitter:card" content="summary_large_image";
                }
            }
            body {
                header.top {
                    div.lead { a.brand href="/" { img src=(assets::url("wordmark.svg")) alt="Distrakkl" width="175" height="34"; } (bar.lead) (bar.controls) }
                    div.end { span.count { (bar.count) } (bar.acts) }
                }
                main.cal { (body) }
                (credits())
                dialog id="panel" aria-label="Details" {}
                div id="notices" role="status" {}
            }
        }
    }
}

/// One short message on its own page. Parts of pages that fail show the same text as a notice.
pub fn message(title: &str, text: &str) -> Html {
    outside(title, html! { h1 { (title) } p data-message { (text) } p { a.btn href="/" { "Go to the start page" } } })
}

pub fn csrf(u: &User) -> Html {
    html! { input type="hidden" name="csrf" value=(u.form_token); }
}

pub fn avatar(picture: Option<&str>, name: &str) -> Html {
    html! {
        @match picture {
            Some(p) => img.avatar src={ "/pictures/" (p) } alt="";,
            None => span.avatar aria-hidden="true" { (name.chars().next().unwrap_or('?').to_uppercase()) },
        }
    }
}

/// Every time zone, for the fields that ask for one.
pub fn zones() -> Html {
    html! { datalist id="zones" { @for z in jiff::tz::db().available() { option value=(z) {} } } }
}

/// A form that is one button.
pub fn act(u: &User, to: &str, fields: &[(&str, &str)], class: &str, label: &str) -> Html {
    html! {
        form method="post" action=(to) {
            (csrf(u))
            @for (n, v) in fields { input type="hidden" name=(n) value=(v); }
            button class=(class) { (label) }
        }
    }
}

/// A form that is one button, folded away behind a question.
pub fn ask(u: &User, to: &str, fields: &[(&str, &str)], label: &str, question: &str, yes: &str) -> Html {
    html! {
        details.menu {
            summary.btn.small.risky { (label) }
            div.stack { p { (question) } (act(u, to, fields, "risky", yes)) }
        }
    }
}

pub fn check(name: &str, value: &str, on: bool, label: Html) -> Html {
    html! { label.check { input type="checkbox" name=(name) value=(value) checked[on]; span { (label) } } }
}

pub fn text(s: &str) -> Html {
    html! { (s) }
}

pub fn login(next: &str, provider: bool, old: bool, note: Option<&str>) -> Html {
    outside(
        "Sign in",
        html! {
            h1 { "Sign in" }
            @if provider {
                p { a.btn.main href={ "/auth/start?next=" (crate::auth::encode(next)) } { "Sign in" } }
                @if let Some(n) = note { p { (n) } }
                @if old { p.dim { "Had an account before the move to this version? Sign in here too: you'll be asked for your old name and password once, and then never again." } }
            } @else {
                p { button.main data-passkey="get" data-next=(next) { "Sign in with a passkey" } }
                p.dim { "A passkey is your fingerprint, face or device PIN. There is no password to remember." }
                @if old {
                    details {
                        summary { "I had an account with a password" }
                        form.stack method="post" action="/auth/old" {
                            p.dim { "Enter it one last time. You'll then add a passkey, and your password will be deleted." }
                            label { "User name" input name="handle" autocomplete="username" required; }
                            label { "Password" input name="password" type="password" autocomplete="current-password" required; }
                            p { button { "Continue" } }
                        }
                    }
                }
                @if let Some(n) = note { p { (n) } }
                p.faint { "New here, or lost your passkey? Ask an administrator for a one-time link." }
            }
        },
    )
}

pub fn welcome(name: &str, passwords: bool) -> Html {
    outside(
        "Welcome",
        html! {
            h1 { "Hello, " (name) }
            @if passwords {
                p { "Did you have an account here before? Enter its name and password to bring everything with you. This happens once, and the old password is then deleted." }
                form.stack method="post" action="/welcome" {
                    label { "Old user name" input name="handle" autocomplete="username" required; }
                    label { "Old password" input name="password" type="password" autocomplete="current-password" required; }
                    p { button.main { "Link my old account" } }
                }
            }
            p { b { @if passwords { "Did you sign in another way, or forget the password?" } @else { "Did you have an account here before?" } } " Stop here and ask an administrator for a one-time link. It connects everything you had, such as your history and rankings." }
            p { "Never had an account here?" }
            form method="post" action="/welcome" { input type="hidden" name="new" value="yes"; button { "I'm new here" } }
        },
    )
}

pub fn join(secret: &str, name: &str, known: bool, provider: bool) -> Html {
    outside(
        "Welcome",
        html! {
            h1 { @if known { "Welcome back, " (name) } @else { "Welcome" } }
            @if provider {
                p { "Continue to the sign-in page to connect your account. You only do this once." }
                p { a.btn.main href={ "/auth/start?ticket=" (secret) } { "Continue" } }
            } @else {
                p.dim { "You'll sign in with a passkey: your fingerprint, face or device PIN. There is no password." }
                @if !known { label { "What should we call you?" input name="name" value=(name) maxlength="100" autocomplete="name" required; } }
                p { button.main data-passkey="create" data-ticket=(secret) { "Create a passkey" } }
                @if known {
                    details {
                        summary { "Can't make one on this device?" }
                        p.dim { "You can sign in once without it. That uses up this link, so add a passkey while you're signed in, or you'll need a new link next time." }
                        form method="post" action={ "/join/" (secret) } { button { "Sign in without a passkey" } }
                    }
                }
            }
        },
    )
}
