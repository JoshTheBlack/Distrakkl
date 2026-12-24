//! Administration, grouped by what someone came to do: see how things are, manage people, change settings.

use super::{
    account::{once, when},
    shell::{At, act, ask, csrf, page},
};
use crate::{
    App,
    auth::{Admin, Posted, User},
    error::{Fail, Res},
    ids::now,
    libraries::Kind as Library,
    links::Service,
    settings::{Kind, PAGES, SETTINGS, choices},
};
use axum::{
    Router,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use distrakkl_store::vals;
use maud::{Html, html};
use serde::Serialize;
use std::sync::Arc;
use utoipa::ToSchema;

pub fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/admin", get(overview))
        .route("/admin/activity", get(activity))
        .route("/admin/people", get(people))
        .route("/admin/people/{id}", get(person).post(change_person))
        .route("/admin/jobs/run", post(run_job))
        .route("/admin/test/{page}", post(test))
        .route("/admin/switch", post(mail_unswitched))
        .route("/admin/link", post(link))
        .route("/admin/link/cancel", post(cancel_link))
        .route("/admin/addresses", get(addresses).post(release))
        .route("/admin/upgrade", get(upgrade))
        .route("/admin/invite", post(invite))
        .route("/admin/invite/do", post(change_invite))
        .route("/admin/settings/{page}", get(settings).post(save_settings))
        .route("/admin/provider/try", post(crate::auth::try_provider))
        .route("/admin/provider/leave", post(leave_provider))
        .route("/view-as", post(view_as))
}

fn frame(app: &App, u: &User, here: &str, title: &str, body: Html) -> Html {
    let link = |to: &str, label: &str| html! { a href=(to) aria-current=[(to == here).then_some("page")] { (label) } };
    page(
        app,
        u,
        title,
        At::Admin,
        "",
        html! {
            div.side {
                nav aria-label="Administration" {
                    h3 { "See" }
                    (link("/admin", "Overview"))
                    (link("/admin/activity", "Activity"))
                    h3 { "Manage" }
                    (link("/admin/people", "People"))
                    (link("/admin/addresses", "Old addresses"))
                    h3 { "Change" }
                    @for (id, label, _) in PAGES { (link(&format!("/admin/settings/{id}"), label)) }
                }
                div.stack { h1 { (title) } (body) }
            }
        },
    )
}

/// What came of trying one thing out.
#[derive(Serialize, ToSchema)]
pub struct Tried {
    pub what: &'static str,
    pub works: bool,
    pub said: String,
}

/// What came along from the previous version.
#[derive(Serialize, ToSchema)]
pub struct Upgrade {
    pub at: i64,
    pub moved: std::collections::BTreeMap<String, usize>,
    /// What was left behind, each with the reason.
    pub left: Vec<String>,
}

/// What each table holds, in the words people know. The rest are details of these.
const MOVED: [(&str, &str); 15] = [
    ("person", "People"),
    ("passkey", "Passkeys"),
    ("identity", "Accounts at the sign-in provider"),
    ("link", "Linked Trakt and Simkl accounts"),
    ("title", "Titles"),
    ("airing", "Dates"),
    ("hidden", "Hidden titles"),
    ("view", "Saved calendars"),
    ("share", "Shared pages"),
    ("play", "Episodes and films watched"),
    ("tracked", "Seasons on Distrakt"),
    ("to_watch", "Films to watch"),
    ("month_line", "Lines of monthly posts"),
    ("board", "Ranking boards"),
    ("board_item", "Ranked titles"),
];

/// Something an administrator should look at, and where.
#[derive(Serialize, ToSchema)]
pub struct Attention {
    pub text: String,
    pub to: &'static str,
}

impl App {
    /// Tries out what is saved on a settings page. None when there is nothing to try there.
    pub async fn try_settings(&self, u: &User, page: &str) -> Res<Option<Vec<Tried>>> {
        let mut out = vec![];
        let mut add = |what, r: Res<String>| {
            out.push(match r {
                Ok(said) => Tried { what, works: true, said },
                Err(f) => {
                    f.log();
                    Tried { what, works: false, said: f.message }
                }
            });
        };
        match page {
            "email" => add("Email", self.test_mail(u).await),
            "invites" => {
                if let Some(r) = self.test_invites().await {
                    add("Invitations", r);
                }
            }
            "titles" => self.test_sources().await.into_iter().for_each(|(what, r)| add(what, r)),
            "libraries" => {
                let have =
                    |what: &str, all: &[String]| if all.is_empty() { String::new() } else { format!(" {what}: {}.", all.join(", ")) };
                for kind in Library::ALL {
                    if let Some(r) = self.test_shared(kind).await {
                        add(
                            kind.label(),
                            r.map(|c| {
                                format!(
                                    "Version {} answers.{}{}",
                                    c.version,
                                    have("Quality profiles", &c.profiles),
                                    have("Folders", &c.folders)
                                )
                            }),
                        );
                    }
                }
            }
            _ => return Ok(None),
        }
        Ok(Some(out))
    }

    pub async fn upgrade(&self, by: &User) -> Res<Upgrade> {
        by.needs_admin()?;
        let note = self.note("imported").await?.and_then(|n| serde_json::from_str::<serde_json::Value>(&n).ok());
        let v = note.ok_or_else(|| Fail::new(404, "This wasn't upgraded from the previous version."))?;
        let count = |t: &str| v["moved"][t].as_u64().map(|n| n as usize);
        Ok(Upgrade {
            at: self.note("moved").await?.and_then(|m| m.parse().ok()).unwrap_or(0),
            moved: MOVED.iter().filter_map(|(t, label)| Some((label.to_string(), count(t)?))).collect(),
            left: v["left"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect(),
        })
    }

    pub async fn attention(&self) -> Res<Vec<Attention>> {
        let mut out = vec![];
        let mut add = |text: &str, to| out.push(Attention { text: text.into(), to });
        let set = |n: &str| self.setting(n).is_some();
        if !set("tmdb_api_key") {
            add("There is no TMDB key yet, so titles have few details and some are missing.", "/admin/settings/titles");
        }
        if !self.cfg.past_keys.is_empty() {
            add("Every saved secret now uses the new APP_KEY, so APP_KEY_PREVIOUS can be removed.", "/admin");
        }
        let old = self.old_passwords().await?;
        if old > 0 {
            add(&format!("{old} people haven't switched from their old password yet."), "/admin/people");
        }
        if let Some(o) = self.oidc()
            && o.admin_group.is_none()
        {
            add("Administrators are chosen here. You can use a group at your sign-in provider instead.", "/admin/settings/signin");
        }
        // Of no use any more once nothing here sends email.
        if let Some(why) = self.note("mail_failed").await?.filter(|w| !w.is_empty() && self.mails_invites()) {
            let to = if self.sends_mail() { "/admin/settings/email" } else { "/admin/settings/invites" };
            add(&format!("The last email couldn't be sent. The reason: {why}"), to);
        }
        for r in self.db.rows("SELECT name, note FROM job WHERE failed > 2", &[]).await? {
            add(&format!("The job \"{}\" keeps failing: {}", r.text(0), r.text(1)), "/admin");
        }
        Ok(out)
    }
}

async fn overview(State(app): State<Arc<App>>, Admin(u): Admin) -> Res<Html> {
    let count = async |sql: &str| app.db.count(sql, &[]).await;
    let numbers = [
        ("People", count("SELECT COUNT(*) FROM person").await?),
        ("Titles", count("SELECT COUNT(*) FROM title").await?),
        ("Dates", count("SELECT COUNT(*) FROM airing").await?),
        ("Episodes watched", count("SELECT COUNT(*) FROM play").await?),
    ];
    let jobs = app.db.rows("SELECT name, due, ran, failed, note FROM job ORDER BY name", &[]).await?;
    let attention = app.attention().await?;
    let body = html! {
        @if attention.is_empty() { p.good { "Everything is as it should be." } }
        @else {
            section.panel.stack { h2 { "Needs attention" } ul.lines { @for a in &attention { li { span.grow { (a.text) } a.btn.small href=(a.to) { "Look" } } } } }
        }
        div.cols { @for (label, n) in numbers { div.panel { h2 { (n) } p.dim { (label) } } } }
        section.panel.stack {
            h2 { "Background work" }
            div.scroll {
                table.table {
                    thead { tr { th { "Job" } th { "Last run" } th { "Next" } th { "Result" } th {} } }
                    tbody {
                        @for j in &jobs {
                            tr {
                                td { (j.text(0)) }
                                td { (ago(j.int(2))) }
                                td { @if j.int(1) <= now() { "now" } @else { "in " (span(j.int(1) - now())) } }
                                td { @if j.int(3) > 0 { span.bad { (j.text(4)) } } @else { (j.text(4)) } }
                                td { (act(&u, "/admin/jobs/run", &[("name", j.text(0))], "small", "Run now")) }
                            }
                        }
                    }
                }
            }
        }
        @if app.note("imported").await?.is_some() { p { a.btn href="/admin/upgrade" { "What came along from the previous version" } } }
        p.faint { "Distrakkl " (env!("CARGO_PKG_VERSION")) " on " (format!("{:?}", app.db.dialect())) "." }
    };
    Ok(frame(&app, &u, "/admin", "Overview", body))
}

pub fn span(seconds: i64) -> String {
    let (n, unit) = match seconds {
        ..90 => (seconds.max(1), "second"),
        90..5_400 => (seconds / 60, "minute"),
        5_400..129_600 => (seconds / 3_600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
}

pub fn ago(at: i64) -> String {
    if at == 0 { "never".into() } else { format!("{} ago", span(now() - at)) }
}

async fn activity(State(app): State<Arc<App>>, Admin(u): Admin) -> Res<Html> {
    let rows = app.db.rows("SELECT at, who, what FROM audit ORDER BY at DESC LIMIT 300", &[]).await?;
    let body = html! {
        p.dim { "What people and administrators did, for the last 180 days." }
        div.panel.scroll { table.table { tbody { @for r in &rows { tr { td.dim { (ago(r.int(0))) } td { b { (r.text(1)) } } td { (r.text(2)) } } } } } }
    };
    Ok(frame(&app, &u, "/admin/activity", "Activity", body))
}

async fn people(State(app): State<Arc<App>>, Admin(u): Admin) -> Res<Html> {
    let all = app.people().await?;
    let open = app.open_links(&u).await?;
    let body = html! {
        div.panel.scroll {
            table.table {
                thead { tr { th { "Name" } th { "Email" } th { "Last here" } th {} } }
                tbody {
                    @for p in &all {
                        tr {
                            td {
                                a href={ "/admin/people/" (p.id) } { (p.name) } " "
                                @if p.admin { span.tag.gold { "Administrator" } " " }
                                @if p.disabled { span.tag.red { "Switched off" } " " }
                                @if p.not_switched { span.tag { "Old password" } }
                                @if !p.can_sign_in { span.tag.red { "Can't sign in" } }
                            }
                            td.dim { (p.email.as_deref().unwrap_or("—")) }
                            td.dim { (ago(p.last_seen)) }
                            td { a.btn.small href={ "/admin/people/" (p.id) } { "Manage" } }
                        }
                    }
                }
            }
        }
        @let old: Vec<_> = all.iter().filter(|p| p.not_switched).collect();
        @if !old.is_empty() {
            section.panel.stack {
                h2 { "Still using an old password" }
                p { "Passwords from the previous version work once, to set up a new way of signing in, and are deleted after 90 days. " (old.len()) " still to go." }
                @let reachable = old.iter().filter(|p| p.email.is_some()).count();
                @if reachable < old.len() { p.dim { "The previous version kept no email addresses. Open each person below to fill theirs in." } }
                @if !app.sends_mail() { p.dim { "With email set up, they can all be sent a one-time link, and reminders before the end. " a href="/admin/settings/email" { "Set up email" } } }
                @else if reachable > 0 { (ask(&u, "/admin/switch", &[], &format!("Email a link to {reachable}"), &format!("Each gets a one-time link of their own at: {}.", old.iter().filter_map(|p| Some(format!("{} ({})", p.name, p.email.as_deref()?))).collect::<Vec<_>>().join(", ")), "Send them")) }
            }
        }
        @if !open.is_empty() {
            section.panel.stack {
                h2 { "One-time links not used yet" }
                ul.lines {
                    @for l in &open {
                        li {
                            span.grow { b { (if l.name.is_empty() { "Someone new" } else { &l.name }) } span.faint { ", works until " (when(&u, l.expires)) } }
                            (act(&u, "/admin/link/cancel", &[("id", &l.id)], "small", "Cancel"))
                        }
                    }
                }
            }
        }
        @let invited = app.invited(&u).await?;
        @if !invited.is_empty() {
            section.panel.stack {
                h2 { "Invited, not here yet" }
                ul.lines {
                    @for i in &invited {
                        @let to = |what: &str, label: &str| act(&u, "/admin/invite/do", &[("do", what), ("id", &i.id)], "small", label);
                        li {
                            span.grow { b { (i.email) } br; @if i.expired { span.bad { "Ran out " (when(&u, i.expires)) } } @else { span.faint { "Works until " (when(&u, i.expires)) } }
                                br; span.faint { @if let Some(e) = &i.emailed { "Emailed " (ago(e.at)) @if e.by == crate::invite::Via::App { " by this app" } @else { " by the sign-in provider" } } @else { "Not emailed" } } }
                            @if i.expired { (to("again", "Invite again")) (to("cancel", "Take off the list")) }
                            @else { (to("link", "Show the link")) @if app.mails_invites() { (to("email", "Email it again")) } (to("cancel", "Cancel")) }
                        }
                    }
                }
            }
        }
        section.panel.stack {
            h2 { "Add someone" }
            @if app.invites().is_some() {
                p.dim { "The sign-in provider makes an invitation that works once. They create their account there and arrive here signed in." }
                form.stack method="post" action="/admin/invite" {
                    (csrf(&u))
                    label { "Their email address" input name="email" type="email" required; }
                    @if app.mails_invites() { (super::shell::check("send", "yes", true, html! { "Email it to them" })) }
                    p { button.main { "Invite" } }
                }
            } @else if app.oidc().is_some() {
                p { "Anyone your sign-in provider lets through can sign in here. To add someone, give them access there. " }
                p.dim { "With Authentik or Pocket ID, you can invite people from this page. " a href="/admin/settings/invites" { "Set up invitations" } }
            } @else {
                p.dim { "Makes a link that works once, for a week. They choose a name and add a passkey." }
                form.row method="post" action="/admin/link" { (csrf(&u)) input.grow name="name" placeholder="Their name (they can change it)" maxlength="100" aria-label="Their name"; button.main { "Make a link" } }
            }
        }
    };
    Ok(frame(&app, &u, "/admin/people", "People", body))
}

async fn person(State(app): State<Arc<App>>, Admin(u): Admin, Path(id): Path<i64>) -> Res<Html> {
    let p = app.people().await?.into_iter().find(|p| p.id == id).ok_or_else(|| Fail::missing("person"))?;
    let to = format!("/admin/people/{id}");
    let links = app
        .db
        .rows("SELECT service, name, synced FROM link WHERE person = ? AND service IN ('trakt', 'simkl') ORDER BY service", &vals![id])
        .await?;
    let identities = app.identities(&u, id).await?;
    let mine = app.identities(&u, u.id).await?.into_iter().find(|i| i.current);
    let provider = app.oidc();
    let grouped = provider.as_ref().and_then(|o| o.admin_group.as_deref());
    let body = html! {
        p { a href="/admin/people" { "← People" } }
        div.cols {
            section.panel.stack {
                h2 { "About them" }
                p.dim { "Joined " (when(&u, p.joined)) ". Last here " (ago(p.last_seen)) "." }
                form.stack method="post" action=(to) {
                    (csrf(&u))
                    label { "Email address" input name="email" type="email" value=[p.email.as_deref()]; }
                    p { button name="do" value="email" { "Save" } }
                }
                @if links.is_empty() { p.dim { "No linked services." } }
                @for l in &links { p { b { (l.text(0)) } " as " (l.text(1)) span.faint { ", read " (ago(l.int(2))) } } }
            }
            section.panel.stack {
                h2 { "Signing in" }
                @if p.not_switched { p { "Still has a password from the old version. A one-time link lets them switch without it." } }
                @else if !p.can_sign_in { p.bad { "They have no way to sign in. Send them a one-time link." } }
                (act(&u, "/admin/link", &[("person", &id.to_string())], "", "Make a one-time link"))
                @if app.sends_mail() && p.email.is_some() { (act(&u, "/admin/link", &[("person", &id.to_string()), ("mail", "yes")], "", "Email them a one-time link")) }
                @if let Some(g) = grouped { p.faint { "Administrators are the members of the group \"" (g) "\" at the sign-in provider." } }
                @else if p.admin { (act(&u, &to, &[("do", "demote")], "", "Stop being an administrator")) }
                @else { (act(&u, &to, &[("do", "promote")], "", "Make an administrator")) }
                (act(&u, &to, &[("do", "sign-out")], "", "Sign them out everywhere"))
                @if p.can_sign_in && id != u.id { (ask(&u, &to, &[("do", "forget-sign-in")], "Remove their ways to sign in", "For a lost or stolen device: their passkeys, sign-in account and API keys stop working. Then send them a one-time link.", "Remove them")) }
                @if app.cfg.rehearsal { (act(&u, "/view-as", &[("person", &id.to_string())], "", "Look at the app as them")) }
            }
            @if app.oidc_entered().is_some() || !identities.is_empty() {
                section.panel.stack {
                    h2 { "Account at the sign-in provider" }
                    @if identities.is_empty() { p.dim { "None is connected yet." } }
                    ul.lines { @for i in &identities {
                        li {
                            span.grow { code.long { (i.subject) } br; span.faint { "Connected " (when(&u, i.linked)) @if !i.current { ", at " (i.issuer) ", which isn't in use" } } }
                            (ask(&u, &to, &[("do", "unlink-identity"), ("identity", &i.id)], "Disconnect", &format!("{} can't sign in with it any more, and is signed out. Nothing else changes.", p.name), "Disconnect"))
                        }
                    } }
                    @if app.oidc_entered().is_some() { details {
                        summary { "Connect one by hand" }
                        form.stack method="post" action=(to) {
                            (csrf(&u))
                            p { "Whoever has that account can then sign in as " (p.name) ". If they can open a link, a one-time link is safer, because nobody has to copy an ID." }
                            label { "Their ID at the provider" input name="subject" maxlength="191" required autocomplete="off" spellcheck="false"; span.faint { "What it sends as \"sub\", not a name or email address. In Authentik that is usually the user's UID, a long row of letters and digits." @if let Some(m) = &mine { " Yours is " code.long { (m.subject) } "." } } }
                            p { button name="do" value="link-identity" { "Connect" } }
                        }
                    } }
                }
            }
            section.panel.stack {
                h2 { "Leaving" }
                @if p.disabled { (act(&u, &to, &[("do", "enable")], "", "Switch account back on")) }
                @else { p.dim { "Switching an account off signs them out and keeps everything of theirs." } (act(&u, &to, &[("do", "disable")], "risky", "Switch account off")) }
                (ask(&u, &to, &[("do", "empty")], "Empty the account", &format!("Deletes the history, Distrakt, rankings, shared pages, calendars and linked accounts of {}, who can still sign in. This can't be undone.", p.name), "Empty it"))
                (ask(&u, &to, &[("do", "delete")], "Delete", &format!("Deletes {} and everything of theirs. This can't be undone.", p.name), "Delete everything"))
            }
        }
    };
    Ok(frame(&app, &u, "/admin/people", &p.name, body))
}

async fn change_person(State(app): State<Arc<App>>, Path(id): Path<i64>, p: Posted) -> Res<Response> {
    let p = p.admin()?;
    match p.form.get("do") {
        "email" => app.set_email(&p.user, id, p.form.get("email")).await?,
        "promote" => app.set_admin(&p.user, id, true).await?,
        "demote" => app.set_admin(&p.user, id, false).await?,
        "enable" => app.set_disabled(&p.user, id, false).await?,
        "disable" => app.set_disabled(&p.user, id, true).await?,
        "sign-out" => app.sign_out(&p.user, id).await?,
        "link-identity" => app.link_identity(&p.user, id, p.form.get("subject")).await.map(drop)?,
        "unlink-identity" => app.unlink_identity(&p.user, id, p.form.get("identity")).await?,
        "forget-sign-in" => app.forget_sign_in(&p.user, id).await?,
        "empty" => app.empty_person(&p.user, id).await?,
        "delete" => {
            app.delete_person(&p.user, id).await?;
            return Ok(Redirect::to("/admin/people").into_response());
        }
        _ => return Err(Fail::bad("Nothing was chosen.")),
    }
    Ok(p.done())
}

async fn cancel_link(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.cancel_link(&p.user, p.form.get("id")).await?;
    Ok(p.done())
}

async fn addresses(State(app): State<Arc<App>>, Admin(u): Admin) -> Res<Html> {
    let all = app.retired(&u).await?;
    let body = html! {
        p { "Addresses of shared pages that were removed or moved. Nobody but their owner can use them, because old links would then lead to a stranger's page. Release one to let anyone have it." }
        @if all.is_empty() { p.dim { "There are none." } }
        @else {
            ul.lines.panel {
                @for r in &all {
                    li {
                        span.grow { b { "/" (r.path) } br; span.faint { @if let Some(o) = &r.owner { "Was " (o) "'s" } @else { "Its owner is gone" } ", since " (when(&u, r.at)) } }
                        (act(&u, "/admin/addresses", &[("path", &r.path)], "small", "Release"))
                    }
                }
            }
        }
    };
    Ok(frame(&app, &u, "/admin/addresses", "Old addresses", body))
}

async fn release(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    app.release(&p.user, p.form.get("path")).await?;
    Ok(p.done())
}

async fn upgrade(State(app): State<Arc<App>>, Admin(u): Admin) -> Res<Html> {
    let r = app.upgrade(&u).await?;
    let body = html! {
        p { "Moved on " (when(&u, r.at)) ". The old database wasn't changed, so the previous version can still be started with it." }
        section.panel.stack {
            h2 { "Left behind" }
            @if r.left.is_empty() { p.good { "Nothing." } }
            @else { ul.lines { @for l in &r.left { li { (l) } } } }
        }
        section.panel.stack {
            h2 { "Brought along" }
            table.table { tbody { @for (what, n) in &r.moved { tr { td { (what) } td.num { (super::calendar::number(*n)) } } } } }
        }
    };
    Ok(frame(&app, &u, "/admin", "From the previous version", body))
}

async fn link(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let person = if p.form.has("person") { Some(p.form.number("person")?) } else { None };
    if let Some(id) = person.filter(|_| p.form.has("mail")) {
        let to = app.mail_link(&p.user, id).await?;
        let body = html! { p { "A one-time link is on its way to " (to) ". It works once, for a week." } p { a.btn href={ "/admin/people/" (id) } { "Done" } } };
        return Ok(frame(&app, &p.user, "/admin/people", "Link sent", body));
    }
    let link = app.sign_in_link(&p.user, person, p.form.get("name")).await?;
    let body = html! {
        (once("One-time link", &link, "Send it to that person only: whoever opens it first can use the account. It works once, for a week."))
        p { a.btn href="/admin/people" { "Done" } }
    };
    Ok(frame(&app, &p.user, "/admin/people", "One-time link", body))
}

async fn invite(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let i = app.invite(&p.user, p.form.get("email"), p.form.has("send")).await?;
    Ok(invitation(&app, &p.user, &i))
}

/// An invitation with its link, to send to someone.
fn invitation(app: &App, u: &User, i: &crate::invite::Invited) -> Html {
    let body = html! {
        @if let Some(w) = &i.warning { p.bad { (w) } }
        @if i.emailed { p.good { "It is also on its way to them by email." } }
        div.panel.stack {
            p { "Send this to that person only: whoever opens it first can create the account." }
            div.row { input.grow id="once" value=(i.link) readonly aria-label="Invitation"; button.main data-copy="#once" { "Copy" } }
            p.dim { "It works once, until " (when(u, i.expires)) ". The People page shows it until they sign in." }
        }
        div.row { a.btn href="/admin/people" { "Done" } (act(u, "/admin/invite/do", &[("do", "cancel"), ("id", &i.id)], "risky", "Cancel this invitation")) }
    };
    frame(app, u, "/admin/people", "Invitation", body)
}

async fn change_invite(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let id = p.form.get("id");
    match p.form.get("do") {
        "link" => return Ok(invitation(&app, &p.user, &app.invite_link(&p.user, id).await?).into_response()),
        "again" => {
            let who = app.invited(&p.user).await?.into_iter().find(|i| i.id == id).ok_or_else(|| Fail::missing("invitation"))?;
            return Ok(invitation(&app, &p.user, &app.invite(&p.user, &who.email, app.mails_invites()).await?).into_response());
        }
        "email" => {
            let to = app.mail_invite_again(&p.user, id).await?;
            let body = html! { p { "The invitation is on its way to " (to) "." } p { a.btn href="/admin/people" { "Done" } } };
            return Ok(frame(&app, &p.user, "/admin/people", "Email sent", body).into_response());
        }
        "cancel" => app.cancel_invite(&p.user, id).await?,
        _ => return Err(Fail::bad("Say what to do with it.")),
    }
    Ok(Redirect::to("/admin/people").into_response())
}

async fn settings(State(app): State<Arc<App>>, Admin(u): Admin, Path(which): Path<String>) -> Res<Html> {
    let (id, title, intro) = PAGES.iter().find(|p| p.0 == which).ok_or_else(|| Fail::missing("page"))?;
    let now = app.current();
    // Services only send people back to an address that was registered with them.
    let more = |name: &str| {
        let s = match name {
            "trakt_client_id" => Service::Trakt,
            "simkl_client_id" => Service::Simkl,
            _ => return html! {},
        };
        html! { " There, enter this as the redirect address: " code { (app.callback(s)) } }
    };
    let field = |s: &crate::settings::Setting| {
        let is = now.iter().find(|c| c.setting.name == s.name);
        let (value, set) = (is.and_then(|c| c.value.as_deref()).unwrap_or_default(), is.is_some_and(|c| c.set));
        html! {
            @match s.kind {
                Kind::Switch => (super::shell::check(s.name, "yes", !value.is_empty(), html! { b { (s.label) } br; span.faint { (s.help) (more(s.name)) } })),
                Kind::Secret => {
                    label {
                        (s.label)
                        input name=(s.name) type="password" autocomplete="off" placeholder=(if !set { "Not set" } else if is.is_some_and(|c| c.fixed) { "Set" } else { "Saved. Leave empty to keep it" });
                        span.faint { (s.help) (more(s.name)) }
                    }
                    @if set && is.is_some_and(|c| !c.fixed) { (super::shell::check(&format!("clear:{}", s.name), "yes", false, html! { span.faint { "Remove the saved one" } })) }
                }
                Kind::List => label { (s.label) textarea name=(s.name) rows="2" { (value) } span.faint { (s.help) (more(s.name)) } },
                _ if !choices(s.name).is_empty() => label {
                    (s.label)
                    select name=(s.name) { option value="" { "Not chosen" } @for (v, l) in choices(s.name) { option value=(v) selected[value == *v] { (l) } } }
                    span.faint { (s.help) (more(s.name)) }
                }
                _ => label {
                    (s.label)
                    input name=(s.name) value=(value) type=(match s.kind { Kind::Address => "url", Kind::Number => "number", _ => "text" });
                    span.faint { (s.help) (more(s.name)) }
                }
            }
        }
    };
    let here = SETTINGS.iter().filter(|s| s.page == *id);
    let (set, open): (Vec<_>, Vec<_>) = here.clone().filter(|s| !s.advanced).partition(|s| app.is_fixed(s));
    let rare: Vec<_> = here.clone().filter(|s| s.advanced).collect();
    let body = html! {
        p.dim { (intro) }
        form.panel.stack method="post" {
            (csrf(&u))
            @if !set.is_empty() {
                fieldset disabled { @for s in &set { (field(s)) } }
                p.dim { "These are set where the server is started, so they can't be changed here." }
            }
            @if !open.is_empty() { fieldset { @for s in &open { (field(s)) } } }
            @if !rare.is_empty() { details { summary { "Advanced" } div.stack { @for s in &rare { (field(s)) } } } }
            @if !open.is_empty() || !rare.is_empty() { p { button.main { "Save" } } }
        }
        @if *id == "invites" && app.oidc().is_none() { p { "People sign in with passkeys now, so these aren't used. Links for new people are made on the " a href="/admin/people" { "People" } " page." } }
        @if *id == "signin" { (provider(&app, &u).await?) }
        @if ["libraries", "email", "titles", "invites"].contains(id) { (act(&u, &format!("/admin/test/{id}"), &[], "", "Test what is saved")) }
    };
    Ok(frame(&app, &u, &format!("/admin/settings/{id}"), title, body))
}

/// Which way people sign in now, how to change it, and what the provider has to be told.
async fn provider(app: &App, u: &User) -> Res<Html> {
    let (on, fixed) = (app.oidc().is_some(), app.cfg.oidc.is_some());
    // They'd be taken for someone new the next time.
    let sql = "SELECT COUNT(*) FROM person p WHERE p.disabled = 0 AND p.id <> ? AND p.old_password IS NULL AND NOT EXISTS (SELECT 1 FROM identity i WHERE i.person = p.id)";
    let unknown = app.db.count(sql, &vals![u.id]).await?;
    Ok(html! {
        section.panel.stack {
            h2 { @if on { "The provider is in use" } @else { "Passkeys are in use" } }
            @if fixed { p { "The provider is set with the OIDC_ values where the server is started, so it can't be changed here." } }
            @else if on {
                p { "Everyone signs in with the provider." }
                (ask(u, "/admin/provider/leave", &[], "Go back to passkeys", "Everyone needs a passkey again. People who have none need a one-time link from the People page.", "Go back to passkeys"))
            }
            @else if app.oidc_entered().is_some() {
                p { "Sign in with the provider once to start using it. If that doesn't work, nothing changes." }
                @if unknown > 0 { p.dim { (unknown) @if unknown == 1 { " other person hasn't" } @else { " other people haven't" } " signed in with it before. Send each a one-time link from the " a href="/admin/people" { "People" } " page after switching. Without one they'd get a new, empty account." } }
                (act(u, "/admin/provider/try", &[], "main", "Sign in with it and switch over"))
            }
            @else { p.dim { "To use a provider, make a client for Distrakkl there, then fill in and save the form above." } }
        }
        section.panel.stack {
            h2 { "What the provider needs to know" }
            dl.facts-list {
                @for (what, path) in [("Redirect address", "/auth/callback"), ("Address after signing out", "/login"), ("Back-channel logout address", "/auth/backchannel-logout")] {
                    dt { (what) } dd { code { (app.cfg.link(path)) } }
                }
                dt { "Scopes" } dd { code { "openid profile email groups offline_access" } }
                dt { "Grant types" } dd { "Authorization code and refresh token" }
            }
        }
    })
}

async fn leave_provider(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let p = p.admin()?;
    Ok(match app.leave_provider(&p.user).await? {
        Some(link) => Redirect::to(&link).into_response(),
        None => p.done(),
    })
}

async fn save_settings(State(app): State<Arc<App>>, Path(which): Path<String>, p: Posted) -> Res<Response> {
    let p = p.admin()?;
    let mut values = vec![];
    for s in SETTINGS.iter().filter(|s| s.page == which && !app.is_fixed(s)) {
        let v = p.form.get(s.name);
        // A secret is never sent to the browser, so an empty box means it wasn't touched.
        if s.kind == Kind::Secret && v.is_empty() && !p.form.has(&format!("clear:{}", s.name)) {
            continue;
        }
        values.push((s.name.to_string(), v.to_string()));
    }
    app.save_settings(&p.user.name, &values).await?;
    Ok(p.done())
}

async fn run_job(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let p = p.admin()?;
    app.run_soon(p.form.get("name")).await?;
    Ok(p.done())
}

/// Tries out what is saved on a settings page, and says what came of each part.
async fn test(State(app): State<Arc<App>>, Path(which): Path<String>, p: Posted) -> Res<Html> {
    let p = p.admin()?;
    let results = app.try_settings(&p.user, &which).await?.ok_or_else(|| Fail::missing("page"))?;
    let back = format!("/admin/settings/{which}");
    let body = html! {
        section.panel.stack {
            @if results.is_empty() { p { "Nothing is filled in yet." } }
            ul.lines { @for r in &results { li { b { (r.what) } span.grow.good[r.works].bad[!r.works] { (r.said) } } } }
        }
        p { a.btn href=(back) { "Back to the settings" } }
    };
    Ok(frame(&app, &p.user, &back, "Test", body))
}

async fn mail_unswitched(State(app): State<Arc<App>>, p: Posted) -> Res<Html> {
    let n = app.mail_unswitched(&p.user).await?;
    let body = html! { p { "An email with a one-time link is on its way to " (n) @if n == 1 { " person." } @else { " people." } } p { a.btn href="/admin/people" { "Done" } } };
    Ok(frame(&app, &p.user, "/admin/people", "Emails sent", body))
}

async fn view_as(State(app): State<Arc<App>>, headers: HeaderMap, p: Posted) -> Res<Response> {
    let session = app.session_secret(&headers).unwrap_or_default();
    let person = if p.form.has("person") { Some(p.form.number("person")?) } else { None };
    app.view_as(&p.user, &session, person).await?;
    Ok(Redirect::to(if person.is_some() { "/" } else { "/admin/people" }).into_response())
}
