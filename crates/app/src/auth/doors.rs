//! The ways in and out: passkeys, one-time links and passwords from the previous version.

use super::{
    Next, Posted, Ticket, cookie, login_failed, provider::Tokens, requests::Fields, requests::check_csrf, requests::from_here, safe_next,
};
use crate::{
    App,
    crypto::hash,
    error::{ApiFail, Fail, Res},
    ids::{self, now},
    passkey,
    web::shell,
};
use axum::{
    Form, Json,
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{IntoResponse, Redirect, Response},
};
use distrakkl_store::{Stmt, vals};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

impl App {
    pub(super) fn site(&self) -> (String, String) {
        (self.cfg.host().into(), self.cfg.origin())
    }

    pub async fn old_passwords(&self) -> Res<i64> {
        Ok(self.db.count("SELECT COUNT(*) FROM person WHERE old_password IS NOT NULL", &[]).await?)
    }

    /// Checks a user name and password from the previous version, slowly and a few times only.
    pub(super) async fn old_person(&self, handle: &str, password: &str) -> Res<i64> {
        let handle = handle.trim().to_lowercase();
        self.allow_guess(&handle)?;
        let row = self.db.row("SELECT id, old_password FROM person WHERE handle = ? AND disabled = 0", &vals![&handle]).await?;
        let (id, stored) = row.map(|r| (r.int(0), r.text(1).to_string())).unwrap_or_default();
        let password = password.to_string();
        // One at a time: each check is made to use a lot of memory, and an anonymous visitor can ask for one.
        let _turn = self.guessing.lock().await;
        let ok = tokio::task::spawn_blocking(move || {
            use argon2::{Argon2, PasswordVerifier, password_hash::PasswordHash};
            // Someone who doesn't exist takes just as long as someone who does.
            const NOBODY: &str = "$argon2id$v=19$m=65536,t=3,p=4$c29tZXNhbHRzb21lc2FsdA$RdescudvJCsgt3ub1b7dWRWJTmaaJObG4Sx3G1eDHQo";
            let known = !stored.is_empty();
            let hash = PasswordHash::new(if known { &stored } else { NOBODY });
            hash.is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok()) && known
        });
        if ok.await.unwrap_or(false) {
            Ok(id)
        } else {
            Err(Fail::new(403, "That user name and password don't match, or have already been used to switch over."))
        }
    }

    pub(super) fn passkeys_on(&self, headers: &HeaderMap) -> Res<()> {
        if self.oidc().is_some() {
            return Err(Fail::bad("People sign in with the provider here, not with passkeys."));
        }
        if from_here(self, headers) { Ok(()) } else { Err(login_failed("request from another site")) }
    }
}

pub async fn login_page(State(app): State<Arc<App>>, Query(q): Query<Next>, headers: HeaderMap) -> Res<Response> {
    let next = safe_next(&q.next);
    if app.session_user(&headers).await?.is_some() {
        return Ok(Redirect::to(next).into_response());
    }
    let old = app.old_passwords().await? > 0;
    Ok(shell::login(next, app.oidc().is_some(), old, app.sign_in_note().as_deref()).into_response())
}

/// Without a provider, the old password is swapped for a one-time link that adds a passkey.
pub async fn old_login(State(app): State<Arc<App>>, headers: HeaderMap, Form(f): Form<Vec<(String, String)>>) -> Res<Response> {
    if !from_here(&app, &headers) {
        return Err(login_failed("form from another site"));
    }
    let f = Fields(f);
    let id = app.old_person(f.get("handle"), f.get("password")).await?;
    let link = app.make_ticket(&Ticket { person: Some(id), ..Default::default() }, 1).await?;
    Ok(Redirect::to(link.strip_prefix(&app.cfg.origin()).unwrap_or("/")).into_response())
}

pub async fn join(State(app): State<Arc<App>>, Path(secret): Path<String>) -> Res<Response> {
    let t = app.ticket(&secret).await?;
    let name = match t.person {
        Some(id) => {
            app.db.row("SELECT name FROM person WHERE id = ?", &vals![id]).await?.map(|r| r.text(0).to_string()).unwrap_or_default()
        }
        None => t.name.clone(),
    };
    Ok(shell::join(&secret, &name, t.person.is_some(), app.oidc().is_some()).into_response())
}

/// Signs someone in with their one-time link alone, for a device that can't make a passkey. The link
/// could have added one for good, so this gives away nothing more. It uses up the old password too,
/// or that would keep handing out new links.
pub async fn join_once(State(app): State<Arc<App>>, headers: HeaderMap, Path(secret): Path<String>) -> Res<Response> {
    app.passkeys_on(&headers)?;
    let t = app.ticket(&secret).await?;
    let person = t.person.ok_or_else(|| Fail::bad("A new account needs a passkey."))?;
    app.db.batch(&[App::use_ticket(&secret), Stmt::new("UPDATE person SET old_password = NULL WHERE id = ?", vals![person])]).await?;
    let session = app.start_session(person, "", &Tokens::default()).await?;
    app.record(&app.person_name(person).await?, "Signed in with a one-time link").await;
    Ok(([session], Redirect::to("/account?tab=sign-in")).into_response())
}

pub async fn logout(State(app): State<Arc<App>>, headers: HeaderMap, _p: Posted) -> Res<Response> {
    let mut to = "/login".to_string();
    if let Some(c) = cookie(&headers, app.session_cookie()) {
        let id = hash(&c);
        let row = app.db.row("SELECT tokens FROM session WHERE hash = ?", &vals![&id]).await?;
        app.db.run(Stmt::new("DELETE FROM session WHERE hash = ?", vals![&id])).await?;
        let tokens: Option<Tokens> = row.and_then(|r| app.vault.open("session", r.text(0))).and_then(|t| serde_json::from_str(&t).ok());
        if let Some(t) = tokens
            && let Some(out) = app.way_out(&t).await
        {
            to = out;
        }
    }
    Ok(([app.set_cookie(app.session_cookie(), "", 0)], Redirect::to(&to)).into_response())
}

// ---- Passkeys ----

#[derive(Deserialize)]
pub struct Ask {
    /// "get" to sign in, "create" to add a passkey.
    what: String,
    #[serde(default)]
    ticket: String,
    #[serde(default)]
    name: String,
}

pub async fn passkey_options(State(app): State<Arc<App>>, headers: HeaderMap, Json(ask): Json<Ask>) -> Result<Json<Value>, ApiFail> {
    app.passkeys_on(&headers)?;
    let (host, origin) = app.site();
    let site = passkey::Site { host: &host, origin: &origin };
    let challenge = app.challenges.ask();
    if ask.what == "get" {
        return Ok(Json(passkey::get_options(&site, &challenge)));
    }
    let (person, name) = if ask.ticket.is_empty() {
        let u = app.session_user(&headers).await?.ok_or_else(|| Fail::new(401, "Sign in first."))?;
        (u.id, u.name)
    } else {
        let t = app.ticket(&ask.ticket).await?;
        (t.person.unwrap_or_else(ids::next), if t.name.is_empty() { ask.name } else { t.name })
    };
    let have = app.db.rows("SELECT id FROM passkey WHERE person = ?", &vals![person]).await?;
    let have: Vec<String> = have.iter().map(|r| r.text(0).into()).collect();
    Ok(Json(passkey::create_options(&site, &challenge, person, &name, &have)))
}

#[derive(Deserialize)]
pub struct NewPasskey {
    #[serde(default)]
    ticket: String,
    /// What a new person wants to be called, and their time zone.
    #[serde(default)]
    name: String,
    #[serde(default)]
    zone: String,
    /// What to call the passkey itself.
    #[serde(default)]
    label: String,
    #[serde(default)]
    csrf: String,
    reply: passkey::Reply,
}

pub async fn passkey_add(State(app): State<Arc<App>>, headers: HeaderMap, Json(n): Json<NewPasskey>) -> Result<Response, ApiFail> {
    app.passkeys_on(&headers)?;
    let (host, origin) = app.site();
    let (id, key) = passkey::register(&passkey::Site { host: &host, origin: &origin }, &app.challenges, &n.reply)?;
    let label: String = n.label.trim().chars().take(60).collect();
    let label = if label.is_empty() { "Passkey".to_string() } else { label };
    let data = serde_json::to_string(&key).unwrap_or_default();
    let keep = |person: i64| {
        Stmt::new(
            "INSERT INTO passkey (id, person, name, data, created, used) VALUES (?, ?, ?, ?, ?, ?)",
            vals![id, person, label, data, now(), now()],
        )
    };
    if n.ticket.is_empty() {
        let u = app.session_user(&headers).await?.ok_or_else(|| Fail::new(401, "Sign in first."))?;
        check_csrf(&app, &headers, &u, &n.csrf)?;
        app.db.run(keep(u.id)).await?;
        app.record(&u.name, "Added a passkey").await;
        return Ok(Json(json!({"next": "/account?tab=sign-in"})).into_response());
    }
    let t = app.ticket(&n.ticket).await?;
    let mut steps = vec![App::use_ticket(&n.ticket)];
    let person = match t.person {
        Some(p) => {
            steps.push(Stmt::new("UPDATE person SET old_password = NULL WHERE id = ?", vals![p]));
            p
        }
        None => {
            let name = if n.name.trim().is_empty() { &t.name } else { &n.name };
            let (id, make) = app.new_person(name, "", None, t.admin, &n.zone).await?;
            steps.push(make);
            id
        }
    };
    steps.push(keep(person));
    app.db.batch(&steps).await?;
    let session = app.start_session(person, "", &Tokens::default()).await?;
    app.record(&app.person_name(person).await?, if t.person.is_some() { "Added a passkey with a one-time link" } else { "Joined" }).await;
    Ok(([session], Json(json!({"next": "/"}))).into_response())
}

pub async fn passkey_login(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(reply): Json<passkey::Reply>,
) -> Result<Response, ApiFail> {
    app.passkeys_on(&headers)?;
    let sql = "SELECT k.data, p.id, p.name FROM passkey k JOIN person p ON p.id = k.person WHERE k.id = ? AND p.disabled = 0";
    let row = app.db.row(sql, &vals![reply.id.as_str()]).await?;
    let row = row.ok_or_else(|| Fail::new(403, "Distrakkl doesn't know that passkey. If you have another one for this site, try again and pick that. You can delete this one from your device."))?;
    let mut key: passkey::Key = serde_json::from_str(row.text(0)).map_err(login_failed)?;
    let (host, origin) = app.site();
    key.count = passkey::verify(&passkey::Site { host: &host, origin: &origin }, &app.challenges, &reply, &key)?;
    let data = serde_json::to_string(&key).unwrap_or_default();
    app.db
        .batch(&[
            Stmt::new("UPDATE passkey SET data = ?, used = ? WHERE id = ?", vals![data, now(), reply.id]),
            // Someone who has a passkey has no more use for the old password.
            Stmt::new("UPDATE person SET old_password = NULL WHERE id = ?", vals![row.int(1)]),
        ])
        .await?;
    let session = app.start_session(row.int(1), "", &Tokens::default()).await?;
    app.record(row.text(2), "Signed in").await;
    Ok(([session], Json(json!({"next": "/"}))).into_response())
}
