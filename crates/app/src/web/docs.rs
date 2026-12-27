//! What the API offers, for people. It is written from the same document programs read, so the two
//! can't disagree.

use super::shell::{At, page};
use crate::{App, api, auth::User};
use axum::{Router, extract::State, routing::get};
use maud::{Html, html};
use serde_json::Value;
use std::sync::{Arc, LazyLock};

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/docs", get(show))
}

/// The document doesn't change while the app runs.
static OPERATIONS: LazyLock<Html> = LazyLock::new(|| {
    let doc = serde_json::to_value(api::document()).unwrap_or_default();
    write(&doc)
});

async fn show(State(app): State<Arc<App>>, u: User) -> Html {
    let body = html! {
        h1 { "The API" }
        div.panel.stack {
            p { "Everything you can do in Distrakkl, for programs. Make a key on " a href="/account?tab=connections" { "your account page" } " and send it with each request:" }
            pre { "curl -H \"Authorization: Bearer YOUR-KEY\" " (app.cfg.link("/api/v1/me")) }
            p.dim { "A key acts as you, and a read-only key can only use GET. Days are written as 2026-12-31 and moments are seconds since 1970. When something can't be done, the answer has an " code { "error" } " that says why." }
            p { a href="/api/v1/openapi.json" { "The OpenAPI document" } span.dim { " describes all of this to programs." } }
        }
        (*OPERATIONS)
    };
    page(&app, &u, "The API", At::Elsewhere, "", body)
}

fn text<'a>(v: &'a Value, name: &str) -> &'a str {
    v[name].as_str().unwrap_or("")
}

/// Explanations are written as Markdown, of which only this occurs.
fn plain(s: &str) -> String {
    s.replace('`', "")
}

fn write(doc: &Value) -> Html {
    let empty = serde_json::Map::new();
    let paths = doc["paths"].as_object().unwrap_or(&empty);
    let all: Vec<_> =
        paths.iter().flat_map(|(path, item)| item.as_object().into_iter().flatten().map(move |(method, o)| (path, method, o))).collect();
    let mut tags: Vec<&str> = vec![];
    for (_, _, o) in &all {
        let tag = o["tags"][0].as_str().unwrap_or("");
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags.sort_by_key(|t| *t == "Administration");
    html! {
        @for tag in tags {
            section.panel.api {
                h2 { (tag) }
                @for (path, method, o) in all.iter().filter(|a| a.2["tags"][0] == tag) { (operation(doc, path, method, o)) }
            }
        }
    }
}

fn operation(doc: &Value, path: &str, method: &str, o: &Value) -> Html {
    let body = o["requestBody"]["content"].as_object().and_then(|c| c.iter().next());
    let answer = o["responses"]["200"]["content"].as_object().and_then(|c| c.iter().next());
    let params = o["parameters"].as_array().map_or(&[][..], |p| p);
    html! {
        details {
            summary { b { (method.to_uppercase()) } " " code { (path) } " " span.dim { (plain(text(o, "summary"))) } }
            div.stack {
                @if !text(o, "description").is_empty() { p { (plain(text(o, "description"))) } }
                @if !params.is_empty() {
                    h3 { "In the address" }
                    ul { @for p in params {
                        li {
                            code { (text(p, "name")) } " " span.faint { (kind(&p["schema"])) @if p["required"] != true { ", optional" } }
                            @if !text(p, "description").is_empty() { " " (plain(text(p, "description"))) }
                        }
                    } }
                }
                @if let Some((form, c)) = body { h3 { "Send " span.faint { (form) } } (shape(doc, &c["schema"], 0)) }
                h3 { "Answer" @if let Some((form, _)) = answer { " " span.faint { (form) } } }
                @match answer { Some((_, c)) => (shape(doc, &c["schema"], 0)), None => p.dim { "Nothing but that it worked (204)." } }
            }
        }
    }
}

/// The named type behind a schema, or the schema itself. One that may be null counts as what it is otherwise.
fn real<'a>(doc: &'a Value, s: &'a Value) -> &'a Value {
    if let Some(name) = s["$ref"].as_str().and_then(|r| r.rsplit('/').next()) {
        return real(doc, &doc["components"]["schemas"][name]);
    }
    match s["oneOf"].as_array() {
        Some(all) if all.iter().any(|a| a["type"] == "null") => all.iter().find(|a| a["type"] != "null").map_or(s, |a| real(doc, a)),
        _ => s,
    }
}

/// What a value is, in a word or two.
fn kind(s: &Value) -> String {
    if let Some(all) = s["enum"].as_array() {
        return all.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" / ");
    }
    let one = |t: &str| match t {
        "integer" | "number" => "number",
        "boolean" => "true or false",
        "array" => "list",
        "string" => "text",
        "object" => "object",
        _ => "",
    };
    match &s["type"] {
        Value::String(t) => one(t).into(),
        Value::Array(all) => {
            all.iter().filter_map(Value::as_str).filter(|t| *t != "null").map(one).collect::<Vec<_>>().join(" or ") + ", or null"
        }
        _ => String::new(),
    }
}

/// The fields of a schema, and of what is in them, four deep at most.
fn shape(doc: &Value, s: &Value, depth: usize) -> Html {
    let s = real(doc, s);
    if let Some(all) = s["allOf"].as_array() {
        return html! { @for a in all { (shape(doc, a, depth)) } };
    }
    if let Some(all) = s["oneOf"].as_array() {
        let words: Vec<_> = all.iter().map(|a| kind(real(doc, a))).filter(|k| !k.is_empty()).collect();
        return html! { p.dim { (words.join(" / ")) } };
    }
    if s["items"].is_object() {
        return html! { p.dim { "A list of:" } (shape(doc, &s["items"], depth)) };
    }
    let Some(fields) = s["properties"].as_object() else {
        let of = &s["additionalProperties"];
        return html! { p.dim { (kind(s)) @if of.is_object() { ", each value: " (kind(real(doc, of))) } } };
    };
    html! {
        ul { @for (name, f) in fields {
            @let inner = real(doc, f);
            @let deeper = if inner["items"].is_object() { real(doc, &inner["items"]) } else { inner };
            @let what = if text(f, "description").is_empty() { text(inner, "description") } else { text(f, "description") };
            li {
                code { (name) } " " span.faint { (kind(inner)) @if f["oneOf"].is_array() && !std::ptr::eq(f, inner) { ", or null" } }
                @if !what.is_empty() { " " (plain(what)) }
                @if depth < 3 && (deeper["properties"].is_object() || deeper["allOf"].is_array()) { (shape(doc, deeper, depth + 1)) }
            }
        } }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every form and button of the app, with the operations that do the same. A form's address may
    /// be followed by one of its actions. A new form fails the test until it is listed here.
    const SAME: &[(&str, &[&str])] = &[
        ("/account/profile", &["patch /me"]),
        ("/account/picture", &["put /me/picture"]),
        ("/account/picture/remove", &["delete /me/picture"]),
        ("/account/keys", &["post /keys"]),
        ("/account/keys/remove", &["delete /keys/{id}"]),
        ("/account/passkeys/remove", &["delete /passkeys/{id}"]),
        ("/account/passkeys/rename", &["patch /passkeys/{id}"]),
        ("/account/picture/from", &["post /me/picture/{service}"]),
        ("/account/picture/discord", &["post /me/picture/discord"]),
        ("/account/email", &["put /me/email"]),
        ("/account/letters", &["patch /me/settings", "post /me/emails/{kind}"]),
        ("/account/sessions/end", &["delete /sessions"]),
        ("/account/delete", &["delete /me"]),
        ("/account/data/restore", &["put /tracker/backup"]),
        ("/account/links/do", &["delete /links/{service}", "post /links/{service}/read", "put /links/{service}/watchlist"]),
        ("/account/servers/{kind}/choices", &["post /servers/{kind}/choices"]),
        ("/admin/servers/{kind}/choices", &["post /admin/servers/{kind}/choices"]),
        ("/account/servers", &["put /servers/{kind}", "delete /servers/{kind}"]),
        (
            "/admin/people/{id}",
            &[
                "patch /admin/people/{id}",
                "delete /admin/people/{id}",
                "delete /admin/people/{id}/sessions",
                "delete /admin/people/{id}/sign-in",
                "delete /admin/people/{id}/data",
                "post /admin/people/{id}/identities",
                "delete /admin/people/{id}/identities/{identity}",
            ],
        ),
        ("/admin/jobs/run", &["post /admin/jobs/{name}/run"]),
        ("/admin/test/{page}", &["post /admin/settings/{page}/test"]),
        ("/admin/switch", &["post /admin/people/email-links"]),
        ("/admin/link", &["post /admin/people", "post /admin/people/{id}/link", "post /admin/people/{id}/link/email"]),
        ("/admin/link/cancel", &["delete /admin/links/{id}"]),
        ("/admin/addresses", &["post /admin/addresses/release"]),
        ("/admin/invite", &["post /admin/invitations"]),
        (
            "/admin/invite/do",
            &[
                "delete /admin/invitations/{id}",
                "get /admin/invitations/{id}/link",
                "post /admin/invitations/{id}/email",
                "post /admin/invitations",
            ],
        ),
        ("/admin/settings/{page}", &["patch /admin/settings"]),
        // Trying one means signing in with it, which takes a browser.
        ("/admin/provider/try", &[]),
        ("/admin/provider/leave", &["delete /admin/provider"]),
        ("/calendar/filter", &["patch /me/settings", "post /me/filter/undo"]),
        ("/calendar/new", &["delete /calendar/{kind}/{month}/new"]),
        ("/account/webhooks/{id}", &["post /webhooks", "put /webhooks/{id}", "delete /webhooks/{id}", "post /webhooks/{id}/test"]),
        ("/calendar/look", &["patch /me/settings"]),
        ("/calendar/send", &["post /servers/{kind}/titles"]),
        ("/calendar/start", &["patch /me/settings"]),
        ("/calendar/views", &["post /views"]),
        ("/calendar/views/remove", &["delete /views/{id}"]),
        ("/calendar/feeds", &["post /feeds"]),
        ("/calendar/feeds/remove", &["delete /feeds/{id}"]),
        ("/mark", &["put /titles/{id}/mark"]),
        ("/seen", &["post /titles/{id}/seen", "delete /titles/{id}/seen"]),
        ("/title/{id}/servers", &["post /titles/{id}/servers/{kind}"]),
        ("/distrakt/do", &["post /tracker", "delete /months/{month}/{part}/{title}/{season}"]),
        ("/distrakt/emoji", &["patch /me/settings"]),
        ("/distrakt/layout", &["put /layout", "delete /layout"]),
        ("/distrakt/layout/import", &["put /layout"]),
        ("/distrakt/fill", &["post /months/{month}/fill"]),
        ("/title/{id}/season/{number}", &["post /tracker", "delete /titles/{id}/seen"]),
        ("/distrakt/layout/preview", &["get /months/{month}/posts"]),
        ("/distrakt/settings", &["patch /me/settings"]),
        ("/ranker", &["post /boards"]),
        ("/ranker/start", &["post /boards"]),
        ("/ranker/restore", &["post /boards/restore"]),
        (
            "/ranker/{id}/do",
            &[
                "put /boards/{id}/titles/{title}/{season}",
                "put /boards/{id}/titles",
                "put /boards/{id}/titles/{title}/{season}/as",
                "post /boards/{id}/lists/{list}/usual-tiers",
                "post /boards/{id}/tiers/{tier}/restore",
                "get /titles/{id}/collection",
                "delete /boards/{id}/titles/{title}/{season}",
                "post /boards/{id}/titles/{title}/{season}/restore",
                "post /boards/{id}/titles/restore",
                "post /boards/{id}/lists/{list}/tiers",
                "put /boards/{id}/tiers/{tier}",
                "delete /boards/{id}/tiers/{tier}",
                "post /boards/{id}/lists",
                "put /boards/{id}/lists/{list}",
                "delete /boards/{id}/lists/{list}",
                "put /boards/{id}/name",
                "post /boards/{id}/copy",
                "delete /boards/{id}",
            ],
        ),
        ("/ranker/{id}/ratings", &["post /boards/{id}/lists/{list}/ratings"]),
        ("/ranker/{id}/sort", &["put /boards/{id}/tiers/{tier}/position", "put /boards/{id}/lists/{list}/position"]),
        ("/ranker/{id}/add", &["post /boards/{id}/titles"]),
        ("/ranker/{id}/help", &["post /boards/{id}/lists/{list}/compare"]),
        ("/ranker/{id}/tier/{tier}/arrange", &["post /boards/{id}/tiers/{tier}/arrange"]),
        ("/shares", &["post /shares"]),
        ("/shares/do", &["delete /shares/{id}", "put /shares/{id}", "put /shares/{id}/address", "put /shares/{id}/in-posts"]),
        ("/shares/{id}/picture", &["get /shares/{id}/picture/{month}", "put /shares/{id}/picture/{month}"]),
        // Signing in and out is what a key replaces, and looking as someone else only exists on a rehearsal copy.
        ("/view-as", &[]),
        // Closes the introduction, which only pages have.
        ("/distrakt/start", &[]),
        // For people reading their email, who may not be signed in.
        ("/mail/stop/{token}", &[]),
        ("/logout", &[]),
        ("/welcome", &[]),
        ("/auth/old", &[]),
        ("/join/{ticket}", &[]),
        ("/auth/backchannel-logout", &[]),
        ("/auth/passkey/options", &[]),
        ("/auth/passkey/add", &[]),
        ("/auth/passkey/login", &[]),
    ];

    #[test]
    fn the_api_can_do_what_the_pages_can() {
        let doc = serde_json::to_value(api::document()).unwrap();
        for (form, operations) in SAME {
            for o in *operations {
                let (method, path) = o.split_once(' ').unwrap();
                assert!(doc["paths"][format!("/api/v1{path}")][method].is_object(), "{form}: the API has no {o}");
            }
        }
        let pages = [
            include_str!("mod.rs"),
            include_str!("account.rs"),
            include_str!("admin.rs"),
            include_str!("calendar.rs"),
            include_str!("distrakt.rs"),
            include_str!("ranker.rs"),
            include_str!("news.rs"),
            include_str!("servers.rs"),
            include_str!("arrivals.rs"),
            include_str!("hooks.rs"),
            include_str!("share.rs"),
            include_str!("title.rs"),
        ];
        let mut found = vec![];
        for route in pages.iter().flat_map(|p| p.split(".route(").skip(1)) {
            let path = route.split('"').nth(1).unwrap();
            // The handlers follow on the same line.
            if route.lines().take(2).any(|l| l.contains("post(")) {
                found.push(path);
                assert!(SAME.iter().any(|s| s.0 == path), "{path} isn't listed with what does the same in the API");
            }
        }
        let gone: Vec<_> = SAME.iter().map(|s| s.0).filter(|p| !found.contains(p)).collect();
        assert!(gone.is_empty(), "listed here but not in the app: {gone:?}");
    }

    #[test]
    fn every_operation_is_explained() {
        let doc = serde_json::to_value(api::document()).unwrap();
        for (path, item) in doc["paths"].as_object().unwrap() {
            for (method, o) in item.as_object().unwrap() {
                assert!(!text(o, "summary").is_empty() && o["tags"][0].is_string(), "{method} {path} isn't explained");
            }
        }
        // Whatever is referred to is also there.
        let all = doc.to_string();
        for name in all.split("#/components/schemas/").skip(1).map(|s| s.split('"').next().unwrap()) {
            assert!(doc["components"]["schemas"][name].is_object(), "{name} isn't described");
        }
    }
}
