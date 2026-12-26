//! What pages show of Sonarr, Radarr and Seerr: the buttons on titles, and choosing where things go.

use super::{assets, shell::csrf};
use crate::{
    App,
    auth::{Posted, User},
    error::Res,
    libraries::{Choices, Kind, Server, Standing},
};
use axum::{
    Router,
    extract::{Path, State},
    routing::post,
};
use maud::{Html, html};
use std::sync::Arc;

pub fn routes() -> Router<Arc<App>> {
    Router::new().route("/admin/servers/{kind}/choices", post(shared_choices)).route("/account/servers/{kind}/choices", post(own_choices))
}

/// Whether a card's title is on a server, or the button that puts it there. With `everywhere` it
/// takes the place of all of its kind on the page, since a title can be on many days.
pub fn on_card(u: &User, title: i64, s: &Standing, everywhere: bool) -> Html {
    let (name, label) = (s.kind.name(), s.kind.label());
    let on = format!("{name}-{title}");
    let swap = everywhere.then(|| format!("outerHTML:[data-on='{on}']"));
    let face = html! { img src=(assets::url(&format!("{name}.png"))) alt="" width="16" height="16"; span { (label) } };
    let to = format!("/title/{title}/servers");
    html! {
        @match s.there {
            Some(true) => span.srv.have data-on=(on) hx-swap-oob=[swap] title={ "Already on " (label) } { (face) },
            None => span.srv.away data-on=(on) hx-swap-oob=[swap] title={ (label) " isn't answering" } { (face) },
            Some(false) => form.srv method="post" action=(to) hx-post=(to) hx-swap="none" data-on=(on) hx-swap-oob=[swap] {
                (csrf(u))
                input type="hidden" name="kind" value=(name);
                button title={ (if s.kind == Kind::Seerr { "Ask Seerr for it" } else { "Add it to " }) @if s.kind != Kind::Seerr { (label) } } { (face) }
            },
        }
    }
}

/// The lists to choose a quality profile and folder from. They come from the server itself, which is
/// asked straight away when it is connected, and when the button is pressed.
pub struct Pick<'a> {
    pub kind: Kind,
    /// Where to ask, and what the two are called in the form around it.
    pub to: String,
    pub names: (&'a str, &'a str),
    pub chosen: (&'a str, &'a str),
    pub connected: bool,
}

impl Pick<'_> {
    pub fn draw(&self, got: Option<Result<Choices, String>>) -> Html {
        let (kind, id) = (self.kind.label(), format!("pick-{}", self.kind.name()));
        let c = got.as_ref().and_then(|g| g.as_ref().ok());
        let one = |label: &str, name: &str, chosen: &str, all: &[String]| {
            let gone = !chosen.is_empty() && !all.iter().any(|a| a == chosen);
            html! {
                label.grow { (label) select name=(name) {
                    option value="" { "The first one" }
                    @if gone { option value=(chosen) selected { (chosen) @if c.is_some() { " (no longer there)" } } }
                    @for a in all { option value=(a) selected[a == chosen] { (a) } }
                } }
            }
        };
        let (profile, folder) = c.map_or(self.chosen, |c| (c.profile.as_str(), c.folder.as_str()));
        let (profiles, folders) = c.map_or((&[][..], &[][..]), |c| (&c.profiles[..], &c.folders[..]));
        let ask = got.is_none() && self.connected;
        html! {
            div.stack.tight id=(id) hx-post=[ask.then_some(&self.to)] hx-trigger=[ask.then_some("load")] hx-target="this" hx-swap="outerHTML" {
                div.row { (one("Quality profile", self.names.0, profile, profiles)) (one("Folder", self.names.1, folder, folders)) }
                div.row {
                    button.small type="button" hx-post=(self.to) { "Get the lists from " (kind) }
                    @match &got {
                        Some(Ok(c)) => span.faint role="status" { "Read from " (kind) " " (c.version) "." },
                        Some(Err(why)) => span.bad role="status" { (why) },
                        None => {},
                    }
                }
            }
        }
    }
}

/// The lists on the page with everyone's settings.
pub fn shared_pick<'a>(kind: Kind, names: (&'a str, &'a str), chosen: (&'a str, &'a str), connected: bool) -> Pick<'a> {
    Pick { kind, to: format!("/admin/servers/{}/choices", kind.name()), names, chosen, connected }
}

/// The lists on someone's own page.
pub fn own_pick<'a>(kind: Kind, chosen: (&'a str, &'a str), connected: bool) -> Pick<'a> {
    Pick { kind, to: format!("/account/servers/{}/choices", kind.name()), names: ("profile", "folder"), chosen, connected }
}

async fn shared_choices(State(app): State<Arc<App>>, Path(kind): Path<String>, p: Posted) -> Res<Html> {
    let p = p.admin()?;
    let kind = Kind::parse(&kind)?;
    let name = |what: &str| format!("{}_{what}", kind.name());
    let get = |what: &str| p.form.get(&name(what)).to_string();
    let typed = Server { url: get("url"), key: get("api_key"), profile: get("profile"), folder: get("folder"), ..Default::default() };
    let chosen = (typed.profile.clone(), typed.folder.clone());
    let got = app.choices_at(&p.user, kind, true, typed).await;
    Ok(shared_pick(kind, (&name("profile"), &name("folder")), (&chosen.0, &chosen.1), true).draw(Some(said(got))))
}

async fn own_choices(State(app): State<Arc<App>>, Path(kind): Path<String>, p: Posted) -> Res<Html> {
    let kind = Kind::parse(&kind)?;
    let get = |what: &str| p.form.get(what).to_string();
    let typed = Server { url: get("url"), key: get("key"), profile: get("profile"), folder: get("folder"), ..Default::default() };
    let chosen = (typed.profile.clone(), typed.folder.clone());
    let got = app.choices_at(&p.user, kind, false, typed).await;
    Ok(own_pick(kind, (&chosen.0, &chosen.1), true).draw(Some(said(got))))
}

/// A server that can't be reached is no reason to lose what was typed, so it is said beside the lists.
fn said(got: Res<Choices>) -> Result<Choices, String> {
    got.map_err(|f| {
        f.log();
        f.message
    })
}
