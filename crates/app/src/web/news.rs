//! What's new in each version, from the change log.

use super::shell::{At, VERSION, page};
use crate::{App, auth::User, error::Res};
use axum::{Router, extract::State, routing::get};
use maud::{Html, html};
use std::sync::Arc;

pub const LOG: &str = include_str!("../../../../CHANGELOG.md");

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/news", get(show))
}

/// Text with parts between double asterisks in bold.
fn line(s: &str) -> Html {
    html! { @for (i, part) in s.split("**").enumerate() { @if i % 2 == 1 { b { (part) } } @else { (part) } } }
}

/// Reads the few kinds of line the change log uses. Anything else is a paragraph.
fn write(log: &str) -> Html {
    let lines: Vec<&str> = log.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let point = |l: &&str| l.starts_with("- ");
    html! {
        @for part in lines.chunk_by(|a, b| point(a) && point(b)) {
            @if point(&part[0]) { ul { @for l in part { li { (line(&l[2..])) } } } }
            @else if let Some(t) = part[0].strip_prefix("### ") { h3 { (t) } }
            @else if let Some(t) = part[0].strip_prefix("## ") { h2 { (t) } }
            @else if let Some(t) = part[0].strip_prefix("# ") { h1 { (t) } }
            @else { p { (line(part[0])) } }
        }
    }
}

async fn show(State(app): State<Arc<App>>, u: User) -> Res<Html> {
    if u.prefs.news != VERSION {
        let mut p = u.prefs.clone();
        p.news = VERSION.into();
        app.save_prefs(&u, &p).await?;
    }
    Ok(page(&app, &u, "What's new", At::Elsewhere, "narrow stack news", write(LOG)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_becomes_a_page() {
        let h = write("# News\n\n## 2\n\nSome <b>text</b>.\n\n- **Bold** one\n- Two\n\n### More\n- Three\n").into_string();
        assert_eq!(
            h,
            "<h1>News</h1><h2>2</h2><p>Some &lt;b&gt;text&lt;/b&gt;.</p><ul><li><b>Bold</b> one</li><li>Two</li></ul><h3>More</h3><ul><li>Three</li></ul>"
        );
        // The version being released has to be explained.
        assert!(LOG.contains(&format!("## {}", VERSION.split('-').next().unwrap())));
    }
}
