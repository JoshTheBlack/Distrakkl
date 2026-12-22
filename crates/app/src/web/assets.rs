//! Files that never change while the app runs: styles, scripts, fonts and pictures.

use crate::crypto;
use axum::{
    extract::Path,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use maud::{Html, html};
use std::sync::LazyLock;

const JS: &str = "text/javascript; charset=utf-8";
const FONT: &str = "font/woff2";
const SVG: &str = "image/svg+xml";

/// Stands where a title has no poster.
pub const NO_POSTER: &[u8] = include_bytes!("../../assets/no-poster.webp");

const FILES: &[(&str, &str, &[u8])] = &[
    ("app.css", "text/css; charset=utf-8", include_bytes!("../../assets/app.css")),
    ("app.js", JS, include_bytes!("../../assets/app.js")),
    ("htmx.js", JS, include_bytes!("../../assets/htmx.js")),
    ("sortable.js", JS, include_bytes!("../../assets/sortable.js")),
    ("bebas-neue.woff2", FONT, include_bytes!("../../assets/bebas-neue.woff2")),
    ("inter-400.woff2", FONT, include_bytes!("../../assets/inter-400.woff2")),
    ("inter-700.woff2", FONT, include_bytes!("../../assets/inter-700.woff2")),
    ("icon.svg", SVG, include_bytes!("../../assets/icon.svg")),
    ("wordmark.svg", SVG, include_bytes!("../../assets/wordmark.svg")),
    ("tmdb.svg", SVG, include_bytes!("../../assets/tmdb.svg")),
    ("discord.svg", SVG, include_bytes!("../../assets/discord.svg")),
    ("icons.svg", SVG, include_bytes!("../../assets/icons.svg")),
    ("tmdb-name.svg", SVG, include_bytes!("../../assets/tmdb-name.svg")),
    ("trakt-name.svg", SVG, include_bytes!("../../assets/trakt-name.svg")),
    ("simkl-name.webp", "image/webp", include_bytes!("../../assets/simkl-name.webp")),
    ("no-poster.webp", "image/webp", NO_POSTER),
];

/// Changes whenever a file does, so browsers can keep each version for good.
static VERSION: LazyLock<String> = LazyLock::new(|| {
    let all: String = FILES.iter().map(|f| crypto::hash_bytes(f.2)).collect();
    crypto::hash(&all)[..10].to_string()
});

pub fn url(name: &str) -> String {
    format!("/assets/{}/{name}", *VERSION)
}

/// One of the drawings in icons.svg. It says nothing, so whatever holds it needs words.
pub fn icon(name: &str) -> Html {
    html! { svg.icon aria-hidden="true" { use href={ (url("icons.svg")) "#" (name) } {} } }
}

pub async fn serve(Path((_, name)): Path<(String, String)>) -> Response {
    // A build for trying things out takes them from the source folder when it's there, so that a
    // change of style shows without building again.
    if cfg!(debug_assertions)
        && let Some((name, kind, _)) = FILES.iter().find(|f| f.0 == name)
        && let Ok(body) = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets").join(name))
    {
        return ([(header::CONTENT_TYPE, *kind), (header::CACHE_CONTROL, "no-store")], body).into_response();
    }
    match FILES.iter().find(|f| f.0 == name) {
        Some((_, kind, body)) => {
            ([(header::CONTENT_TYPE, *kind), (header::CACHE_CONTROL, "public, max-age=31536000, immutable")], *body).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_files_are_the_ones_that_were_checked() {
        let list = include_str!("../../assets/VENDORED.md");
        for name in ["htmx.js", "sortable.js"] {
            let body = FILES.iter().find(|f| f.0 == name).unwrap().2;
            let row = list.lines().find(|l| l.starts_with(&format!("| {name} "))).unwrap();
            assert!(row.contains(&crypto::hash_bytes(body)), "{name} isn't the version that was checked; see VENDORED.md");
        }
    }
}
