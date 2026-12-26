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
    /// How many there are on each day: its name, its number, and how many.
    Days(Vec<(String, String, usize)>),
    /// The one that stands out, with its picture wide.
    Feature(Row),
    /// Something to copy, line breaks and all.
    Copy(String),
}

/// An episode or film. Whatever is empty isn't shown.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Row {
    pub name: String,
    pub link: String,
    /// Which episode it is.
    pub what: String,
    /// Such as "Season finale".
    pub tag: String,
    /// Where and when.
    pub more: String,
    pub about: String,
    pub picture: String,
    /// How far into its season it is: which episode, and of how many.
    pub far: Option<(i64, i64)>,
}

const SANS: &str = "font-family:Inter, -apple-system, 'Segoe UI', Roboto, Helvetica, Arial, sans-serif;";
const HEADING: &str = "margin:28px 0 8px 0; font-size:13px; line-height:1.4; font-weight:700; letter-spacing:0.08em; text-transform:uppercase; color:#e8b545; text-align:left;";
const COPY: &str = "margin:0 0 12px 0; padding:12px 14px; background-color:#0a0c10; border:1px solid #242a38; border-radius:10px; font-family:Consolas, Menlo, monospace; font-size:13px; line-height:1.5; color:#eef0f4; text-align:left; white-space:pre-wrap; word-break:break-word;";
const TAG: &str = "display:inline-block; margin:0 0 4px 0; padding:2px 9px; border:1px solid #6b5626; border-radius:999px; background-color:#2c2413; font-size:11px; line-height:1.5; font-weight:700; letter-spacing:0.04em; color:#f4d385;";
const FOOT: &str = "padding:16px 12px 0 12px; text-align:center; font-size:12px; line-height:1.6; color:#7d8699; word-break:break-word;";

impl Page {
    pub fn html(&self, subject: &str, stop: Option<&str>) -> String {
        let first = self.parts.iter().find_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).unwrap_or_default();
        let preview = if self.preview.is_empty() { first } else { &self.preview };
        // Lists need the room; a few sentences read better in a narrow column.
        let long = self.parts.iter().any(|p| !matches!(p, Part::Text(_)));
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
                Part::List(rows) => rows.iter().map(Row::text).collect::<Vec<_>>().join("\n"),
                // The list below says the same.
                Part::Days(_) => continue,
                Part::Feature(r) => r.text(),
            });
        }
        out.extend(self.button.iter().map(|(label, link)| format!("{label}:\n{link}")));
        out.extend([&self.small, &self.footer].into_iter().filter(|t| !t.is_empty()).cloned());
        out.extend(stop.map(|s| format!("--\nYou asked Distrakkl for this email. To stop getting it: {s}")));
        out.join("\n\n") + "\n"
    }
}

impl Row {
    fn text(&self) -> String {
        let first = [&self.what, &self.tag, &self.more].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
        let about = if self.about.is_empty() { String::new() } else { format!("\n  {}", self.about) };
        format!("- {}: {first}{about}", self.name)
    }

    fn html(&self, big: bool) -> Html {
        let name = format!(
            "font-size:{}; line-height:1.3; font-weight:700; color:#eef0f4; text-decoration:none;",
            if big { "21px" } else { "16px" }
        );
        html! {
            @if !self.tag.is_empty() { span style=(TAG) { (self.tag) } br; }
            a href=(self.link) target="_blank" rel="noopener noreferrer" style=(name) { (self.name) }
            @if !self.what.is_empty() { div style="margin:2px 0 0 0; font-size:14px; line-height:1.45; color:#f4d385;" { (self.what) } }
            @if !self.more.is_empty() { div style="margin:2px 0 0 0; font-size:13px; line-height:1.5; color:#a4acbb;" { (self.more) } }
            @if !self.about.is_empty() { div style="margin:7px 0 0 0; font-size:13px; line-height:1.55; color:#d3d8e2;" { (self.about) } }
            @if let Some((at, of)) = self.far { (bar(at, of)) }
        }
    }
}

/// How far a season has got, as a line that fills up.
fn bar(at: i64, of: i64) -> Html {
    let full = (at * 100 / of.max(1)).clamp(1, 100);
    let cell = |wide: i64, colour: &str| {
        html! { td width={ (wide) "%" } height="4" bgcolor=(colour) style={ "height:4px; line-height:4px; font-size:0; background-color:" (colour) ";" } { "\u{a0}" } }
    };
    html! {
        table role="presentation" border="0" cellspacing="0" cellpadding="0" style="margin:9px 0 0 0;" { tr {
            td width="110" style="width:110px;" { table role="presentation" width="110" border="0" cellspacing="0" cellpadding="0" { tr { (cell(full, "#e8b545")) @if full < 100 { (cell(100 - full, "#2b3244")) } } } }
            td style="padding:0 0 0 9px; font-size:11px; line-height:1.3; color:#7d8699;" { "Episode " (at) " of " (of) }
        } }
    }
}

/// A picture that leads to the title. Where it can't be shown, its place stays empty rather than
/// showing a broken one.
fn shown(r: &Row, width: u32, height: u32, wide: bool) -> Html {
    let size = if wide { "width:100%; max-width:100%; height:auto;".to_string() } else { format!("width:{width}px; height:{height}px;") };
    html! { a href=(r.link) target="_blank" rel="noopener noreferrer" style="text-decoration:none;" {
        img src=(r.picture) alt="" width=(width) height=[(!wide).then_some(height)] style={ "display:block; border:0; border-radius:10px; background-color:#1c2130; " (size) };
    } }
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
        Part::List(rows) => table role="presentation" width="100%" border="0" cellspacing="0" cellpadding="0" {
            @for r in rows { tr {
                td width="92" valign="top" style="width:92px; border-top:1px solid #242a38; padding:14px 0;" { @if !r.picture.is_empty() { (shown(r, 76, 114, false)) } }
                td valign="top" style="border-top:1px solid #242a38; padding:14px 0; text-align:left;" { (r.html(false)) }
            } }
        },
        Part::Days(days) => table role="presentation" width="100%" border="0" cellspacing="4" cellpadding="0" style="margin:4px 0 20px 0; table-layout:fixed;" { tr {
            @for (name, number, n) in days {
                @let (back, colour) = if *n > 0 { ("#2c2413", "#f4d385") } else { ("#10131b", "#7d8699") };
                td align="center" bgcolor=(back) style={ "background-color:" (back) "; border-radius:10px; padding:8px 0; text-align:center; font-size:11px; line-height:1.35; color:" (colour) ";" } {
                    (name) br; span style="font-size:17px; font-weight:800;" { (number) } br;
                    @if *n > 0 { (n) " new" } @else { "–" }
                }
            }
        } },
        Part::Feature(r) => table role="presentation" width="100%" border="0" cellspacing="0" cellpadding="0" style="margin:0 0 6px 0;" {
            @if !r.picture.is_empty() { tr { td { (shown(r, 542, 305, true)) } } }
            tr { td style="padding:14px 0 6px 0; text-align:left;" { (r.html(true)) } }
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
                Part::List(vec![Row {
                    name: "Show".into(),
                    link: "https://tv.test/title/1".into(),
                    more: "S01E02".into(),
                    about: "<b>A tide</b> turns.".into(),
                    ..Row::default()
                }]),
            ],
            button: Some(("Open".into(), link.into())),
            small: "Once.".into(),
            ..Page::default()
        };
        let (h, t) = (p.html("A \"subject\"", Some("https://tv.test/stop")), p.text(Some("https://tv.test/stop")));
        assert!(h.contains("&lt;img src=x&gt;") && !h.contains("<img src=x>") && !h.contains("<b>A tide"));
        assert!(h.matches("https://tv.test/join/abc?a=1&amp;b=2").count() == 3 && t.contains(link));
        for said in ["Hello", "Show", "S01E02", "A tide", "Open", "Once.", "https://tv.test/stop"] {
            assert!(h.contains(said) && t.contains(said), "{said}");
        }
        assert!(h.contains("max-width:600px"));
    }
}
