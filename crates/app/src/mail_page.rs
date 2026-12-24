//! What an email says, and how it looks.
//!
//! An email is described once, in parts, and drawn both as HTML and as plain text. Mail programs
//! ignore most of a stylesheet, so the HTML is tables with the style on each element. The colours
//! are those of `app.css`.

use maud::{DOCTYPE, Html, html};
use serde::{Deserialize, Serialize};

/// The icon and the name. It travels inside the message, because mail programs don't draw SVG and
/// often can't reach, or won't load, a picture from here.
pub const LOGO: &[u8] = include_bytes!("../assets/email-logo.png");

#[derive(Serialize, Deserialize, Default)]
pub struct Page {
    /// What an inbox shows beside the subject. The first paragraph when it is empty.
    pub preview: String,
    pub headline: String,
    pub parts: Vec<Part>,
    /// What the button says, and where it goes.
    pub button: Option<(String, String)>,
    /// Under the button.
    pub small: String,
    /// Below the card.
    pub footer: String,
}

#[derive(Serialize, Deserialize)]
pub enum Part {
    Text(String),
    Heading(String),
    List(Vec<Row>),
    /// Something to copy, line breaks and all.
    Copy(String),
}

#[derive(Serialize, Deserialize)]
pub struct Row {
    pub name: String,
    pub link: String,
    pub more: String,
}

const SANS: &str = "font-family:Inter, -apple-system, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif;";
const HEADING: &str = "margin:28px 0 8px 0; font-size:13px; line-height:1.4; font-weight:700; letter-spacing:0.08em; text-transform:uppercase; color:#e8b545; text-align:left;";
const COPY: &str = "margin:0 0 12px 0; padding:12px 14px; background-color:#0a0c10; border:1px solid #242a38; border-radius:10px; font-family:Consolas, Menlo, monospace; font-size:13px; line-height:1.5; color:#eef0f4; text-align:left; white-space:pre-wrap; word-break:break-word;";
const FOOT: &str = "padding:16px 12px 0 12px; text-align:center; font-size:12px; line-height:1.6; color:#7d8699; word-break:break-word;";

impl Page {
    pub fn html(&self, subject: &str, stop: Option<&str>) -> String {
        let first = self.parts.iter().find_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).unwrap_or_default();
        let preview = if self.preview.is_empty() { first } else { &self.preview };
        // Lists need the room; a few sentences read better in a narrow column.
        let long = self.parts.iter().any(|p| matches!(p, Part::List(_) | Part::Copy(_)));
        let width = if long { "600" } else { "460" };
        let wide = format!("max-width:{width}px; {SANS}");
        html! {
            (DOCTYPE)
            html lang="en" {
                head {
                    meta http-equiv="Content-Type" content="text/html; charset=utf-8";
                    meta name="viewport" content="width=device-width, initial-scale=1";
                    meta name="color-scheme" content="dark";
                    meta name="supported-color-schemes" content="dark";
                    title { (subject) }
                }
                body style={ "margin:0; padding:0; background-color:#0a0c10; color:#eef0f4; " (SANS) } {
                    div style="display:none; max-height:0; overflow:hidden; mso-hide:all;" { (preview) }
                    table role="presentation" width="100%" border="0" cellspacing="0" cellpadding="0" bgcolor="#0a0c10" style="background-color:#0a0c10;" { tr { td align="center" style="padding:40px 16px 48px 16px;" {
                        table role="presentation" width="100%" border="0" cellspacing="0" cellpadding="0" style=(wide) {
                            tr { td align="center" style="padding:0 0 22px 0;" {
                                img src="cid:logo" alt="Distrakkl" width="257" height="35" style="display:block; border:0; max-width:80%; height:auto; font-size:22px; font-weight:800; color:#e8b545;";
                            } }
                            tr { td bgcolor="#151923" style="background-color:#151923; border:1px solid #242a38; border-radius:20px; padding:36px 28px; text-align:center;" {
                                h1 style={ "margin:0 0 16px 0; font-size:26px; line-height:1.15; font-weight:800; color:#eef0f4; " (SANS) } { (self.headline) }
                                @for p in &self.parts { (part(p, long)) }
                                @if let Some((label, link)) = &self.button {
                                    table role="presentation" border="0" cellspacing="0" cellpadding="0" align="center" style="margin:28px auto 0 auto;" { tr {
                                        td align="center" bgcolor="#e8b545" style="background-color:#e8b545; border-radius:999px;" {
                                            a href=(link) target="_blank" rel="noopener noreferrer" style={ "display:inline-block; padding:14px 30px; font-size:15px; font-weight:600; color:#17130a; text-decoration:none; border-radius:999px; " (SANS) } { (label) }
                                        }
                                    } }
                                }
                                @if !self.small.is_empty() { p style="margin:24px 0 0 0; font-size:13px; line-height:1.6; color:#a4acbb;" { (self.small) } }
                            } }
                            @if !self.footer.is_empty() { tr { td style=(FOOT) { (self.footer) } } }
                            @if let Some((_, link)) = &self.button {
                                tr { td style=(FOOT) { "Button not working? Paste this into your browser:" br; a href=(link) target="_blank" rel="noopener noreferrer" style="font-size:11px; color:#b8892c; text-decoration:underline; word-break:break-all;" { (link) } } }
                            }
                            @if let Some(stop) = stop {
                                tr { td style=(FOOT) { "You asked Distrakkl for this email. " a href=(stop) target="_blank" rel="noopener noreferrer" style="color:#b8892c; text-decoration:underline;" { "Stop getting it" } } }
                            }
                        }
                    } } }
                }
            }
        }
        .into_string()
    }

    pub fn text(&self, stop: Option<&str>) -> String {
        let mut out = vec![self.headline.clone()];
        for p in &self.parts {
            out.push(match p {
                Part::Text(t) | Part::Copy(t) => t.clone(),
                Part::Heading(t) => format!("== {t} =="),
                Part::List(rows) => rows.iter().map(|r| format!("- {}: {}", r.name, r.more)).collect::<Vec<_>>().join("\n"),
            });
        }
        out.extend(self.button.iter().map(|(label, link)| format!("{label}:\n{link}")));
        out.extend([&self.small, &self.footer].into_iter().filter(|t| !t.is_empty()).cloned());
        out.extend(stop.map(|s| format!("--\nYou asked Distrakkl for this email. To stop getting it: {s}")));
        out.join("\n\n") + "\n"
    }
}

fn part(p: &Part, long: bool) -> Html {
    let side = if long { "left" } else { "center" };
    html! { @match p {
        Part::Text(t) => p style={ "margin:0 0 14px 0; font-size:15px; line-height:1.6; color:#d3d8e2; text-align:" (side) ";" } { (t) },
        Part::Heading(t) => h2 style=(HEADING) { (t) },
        Part::Copy(t) => div style=(COPY) {
            // Outlook would run the lines together otherwise.
            @for (i, line) in t.lines().enumerate() { @if i > 0 { br; } (line) }
        },
        Part::List(rows) => table role="presentation" width="100%" border="0" cellspacing="0" cellpadding="0" style="border-bottom:1px solid #242a38;" {
            @for r in rows { tr { td style="border-top:1px solid #242a38; padding:9px 4px; font-size:15px; line-height:1.45; color:#d3d8e2; text-align:left;" {
                a href=(r.link) target="_blank" rel="noopener noreferrer" style="color:#f4d385; font-weight:600; text-decoration:none;" { (r.name) }
                br;
                span style="font-size:13px; color:#a4acbb;" { (r.more) }
            } } }
        },
    } }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_say_the_same_and_names_cannot_add_markup() {
        let link = "https://tv.test/join/abc?a=1&b=2";
        let p = Page {
            headline: "Hello".into(),
            parts: vec![
                Part::Text("Hello <img src=x>,".into()),
                Part::List(vec![Row { name: "Show".into(), link: "https://tv.test/title/1".into(), more: "S01E02".into() }]),
            ],
            button: Some(("Open".into(), link.into())),
            small: "Once.".into(),
            ..Page::default()
        };
        let (h, t) = (p.html("A \"subject\"", Some("https://tv.test/stop")), p.text(Some("https://tv.test/stop")));
        assert!(h.contains("&lt;img src=x&gt;") && !h.contains("<img src=x>"));
        assert!(h.matches("https://tv.test/join/abc?a=1&amp;b=2").count() == 3 && t.contains(link));
        for said in ["Hello", "Show", "S01E02", "Open", "Once.", "https://tv.test/stop"] {
            assert!(h.contains(said) && t.contains(said), "{said}");
        }
        assert!(h.contains("max-width:600px"));
    }
}
