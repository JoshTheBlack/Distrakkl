//! Sign-in, sessions, revocation and API keys.
//!
//! With an OpenID Connect provider, the provider decides who gets in, and is asked again while
//! people are signed in, so removing someone there ends their access here. Without one, people use
//! passkeys kept by this app. The two never work side by side: otherwise someone removed at the
//! provider could come back in with an old passkey.

mod doors;
mod provider;
mod requests;

pub use doors::{join, join_once, login_page, logout, old_login, passkey_add, passkey_login, passkey_options};
pub use provider::{PROVIDER_ON, Provider, backchannel_logout, callback, start, try_provider, welcome, welcome_done};
pub use requests::{Admin, Fields, KeyAdmin, KeyUser, Posted, encode, safe_next, upload};

use crate::{
    App,
    crypto::{disguise, hash, token},
    error::{Fail, Res},
    ids::{self, now},
    people::{self, Prefs},
};
use axum::http::{HeaderMap, HeaderName, header};
use distrakkl_store::{Row, Stmt, vals};
use provider::{Check, Tokens};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering::Relaxed;

/// How often a signed-in session is confirmed with the provider.
const RECHECK: i64 = 5 * 60;
/// How long a session survives while the provider can't be reached at all.
const OUTAGE_GRACE: i64 = 20 * 60;
/// Sessions are kept alive by use, up to this long without any.
const SESSION_LIFE: i64 = 30 * 86_400;
/// How long the provider is left alone after it didn't answer. Everyone waiting for the same
/// silence would make the app unusable meanwhile.
const AWAY: i64 = 30;
/// API keys stop working once the provider hasn't vouched for their owner for this long. Using a
/// key has the owner's session confirmed too, so this is only reached after signing out everywhere.
const KEY_OWNER_LIMIT: i64 = 14 * 86_400;
/// The same after the provider has ended someone's last session here. That can mean they signed out
/// there, or that they no longer have an account, and it doesn't say which.
const KEY_ENDED_LIMIT: i64 = 86_400;
/// How old the provider's word about a key's owner may be before it is asked again.
const KEY_RECHECK: i64 = 15 * 60;

#[derive(Clone)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub admin: bool,
    pub zone: jiff::tz::TimeZone,
    pub zone_name: String,
    pub picture: Option<String>,
    pub prefs: Prefs,
    /// Empty for API keys, which browsers never send on their own and so need no such token.
    pub csrf: String,
    /// The same, as it is written into this one page.
    pub form_token: String,
    /// The administrator looking through this person's eyes, on a rehearsal copy.
    pub seen_by: Option<String>,
}

impl User {
    pub fn today(&self) -> i64 {
        distrakkl_rules::day::of_moment(now(), &self.zone)
    }

    pub fn needs_admin(&self) -> Res<()> {
        if self.admin { Ok(()) } else { Err(Fail::new(403, "Only administrators can do this.")) }
    }
}

pub const PERSON: &str = "p.id, p.name, p.admin, p.zone, p.picture, p.prefs, p.disabled";

fn user(r: &Row, at: usize) -> User {
    let zone = r.text(at + 3);
    User {
        id: r.int(at),
        name: r.text(at + 1).into(),
        admin: r.flag(at + 2),
        zone: jiff::tz::TimeZone::get(zone).unwrap_or(jiff::tz::TimeZone::UTC),
        zone_name: zone.into(),
        picture: r.opt_text(at + 4).map(String::from),
        prefs: serde_json::from_str(r.text(at + 5)).unwrap_or_default(),
        csrf: String::new(),
        form_token: String::new(),
        seen_by: None,
    }
}

#[derive(Deserialize)]
pub struct Next {
    #[serde(default)]
    next: String,
    #[serde(default)]
    ticket: String,
}

fn login_failed(detail: impl ToString) -> Fail {
    Fail::new(400, "Sign-in could not be completed. Please try again.").detail(detail)
}

/// What a one-time link is for.
#[derive(Clone, Serialize, Deserialize, Default)]
pub struct Ticket {
    /// Whose account it opens. None makes a new one.
    #[serde(default)]
    pub person: Option<i64>,
    #[serde(default)]
    pub admin: bool,
    #[serde(default)]
    pub name: String,
}

pub type Cookie = (HeaderName, String);

/// The secret of a new one-time link, and the link.
pub fn ticket_for(cfg: &crate::config::Config) -> (String, String) {
    let secret = token();
    let link = cfg.link(&format!("/join/{secret}"));
    (secret, link)
}

pub fn keep_ticket(secret: &str, t: &Ticket, days: i64) -> Stmt {
    let data = serde_json::to_string(t).unwrap_or_default();
    Stmt::new(
        "INSERT INTO ticket (hash, kind, person, data, expires) VALUES (?, 'join', ?, ?, ?)",
        vals![hash(secret), t.person, data, now() + days * 86_400],
    )
}

/// The API key a request came with.
fn api_key(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ")
}

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.to_string())
}

impl App {
    pub async fn user(&self, id: i64) -> Res<Option<User>> {
        Ok(self.db.row(&format!("SELECT {PERSON} FROM person p WHERE p.id = ?"), &vals![id]).await?.map(|r| user(&r, 0)))
    }

    pub async fn session_user(&self, headers: &HeaderMap) -> Res<Option<User>> {
        let Some(cookie) = cookie(headers, self.session_cookie()) else { return Ok(None) };
        let id = hash(&cookie);
        let sql = format!(
            "SELECT s.csrf, s.tokens, s.checked, s.expires, s.viewing_as, {PERSON} FROM session s JOIN person p ON p.id = s.person WHERE s.hash = ? AND s.expires > ? AND p.disabled = 0"
        );
        let find = || async { self.db.row(&sql, &vals![&id, now()]).await };
        let Some(mut row) = find().await? else { return Ok(None) };
        if now() - row.int(2) > RECHECK {
            // Tokens can often be renewed only once, so two requests must not do it at the same time.
            let _one_at_a_time = self.recheck.lock().await;
            match find().await? {
                Some(fresh) => row = fresh,
                None => return Ok(None),
            }
            if now() - row.int(2) > RECHECK {
                if !self.recheck_session(&id, &row).await? {
                    return Ok(None);
                }
                // What was just learned counts for this request already.
                let Some(fresh) = find().await? else { return Ok(None) };
                row = fresh;
            }
        }
        let mut u = user(&row, 5);
        let csrf = row.text(0).to_string();
        if let (true, true, Some(other)) = (self.cfg.rehearsal, u.admin, row.opt_int(4)) {
            let sql = format!("SELECT {PERSON} FROM person p WHERE p.id = ?");
            if let Some(r) = self.db.row(&sql, &vals![other]).await? {
                u = User { seen_by: Some(u.name), ..user(&r, 0) };
            }
        }
        (u.form_token, u.csrf) = (disguise(&csrf), csrf);
        Ok(Some(u))
    }

    /// False when the session has ended, or can't be vouched for now.
    async fn recheck_session(&self, id: &str, row: &Row) -> Res<bool> {
        let person = row.int(5);
        let mut changes = vec![Stmt::new("UPDATE person SET seen = ? WHERE id = ?", vals![now(), person])];
        if let Some(o) = &self.oidc() {
            let tokens = self.vault.open("session", row.text(1)).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let sql = "SELECT subject FROM identity WHERE person = ? AND issuer = ?";
            let issuer = self.issuer_of(o).await.unwrap_or(o.issuer.clone());
            let subjects: Vec<String> = self.db.rows(sql, &vals![person, issuer]).await?.iter().map(|r| r.text(0).into()).collect();
            let keep = |t: &Tokens| {
                let sealed = self.vault.seal("session", &serde_json::to_string(t).unwrap_or_default());
                Stmt::new("UPDATE session SET tokens = ? WHERE hash = ?", vals![sealed, id])
            };
            let answer =
                if now() < self.provider_away.load(Relaxed) { Check::Unreachable(None) } else { self.confirm(o, &subjects, &tokens).await };
            if matches!(answer, Check::Unreachable(_)) {
                self.provider_away.fetch_max(now() + AWAY, Relaxed);
            }
            match answer {
                Check::Valid(renewed, claims) => {
                    changes.extend(renewed.as_ref().map(keep));
                    if let Some(admin) = Self::admin_by_group(o, &claims) {
                        changes.push(Stmt::new("UPDATE person SET admin = ? WHERE id = ?", vals![admin, person]));
                    }
                }
                Check::Unreachable(renewed) => {
                    if let Some(t) = &renewed {
                        self.db.run(keep(t)).await?;
                    }
                    // Past that the session waits, and goes on once the provider answers again.
                    return Ok(now() - row.int(2) < OUTAGE_GRACE);
                }
                Check::Ended => {
                    self.db
                        .batch(&[
                            Stmt::new("DELETE FROM session WHERE hash = ?", vals![id]),
                            // Their API keys stop as well, until they sign in again.
                            Stmt::new("UPDATE person SET seen = 0 WHERE id = ?", vals![person]),
                        ])
                        .await?;
                    return Ok(false);
                }
            }
        }
        changes.push(Stmt::new("UPDATE session SET checked = ?, expires = ? WHERE hash = ?", vals![now(), now() + SESSION_LIFE, id]));
        self.db.batch(&changes).await?;
        Ok(true)
    }

    /// Has the provider confirm someone who is using an API key, by way of their latest session.
    /// Afterwards the person has to be read again. False when nobody vouches for them.
    async fn recheck_owner(&self, person: i64) -> Res<bool> {
        let sql = format!(
            "SELECT s.csrf, s.tokens, s.checked, s.expires, s.viewing_as, {PERSON}, s.hash FROM session s JOIN person p ON p.id = s.person WHERE s.person = ? AND s.expires > ? ORDER BY s.checked DESC LIMIT 1"
        );
        let find = || async { self.db.row(&sql, &vals![person, now()]).await };
        let due = |r: &Row| now() - r.int(2) > KEY_RECHECK;
        if !find().await?.is_some_and(|r| due(&r)) {
            return Ok(true);
        }
        let _one_at_a_time = self.recheck.lock().await;
        let Some(row) = find().await?.filter(due) else { return Ok(true) };
        self.recheck_session(row.text(12), &row).await
    }

    async fn key_user(&self, headers: &HeaderMap) -> Res<Option<(User, bool)>> {
        let Some(key) = api_key(headers) else { return Ok(None) };
        let sql = format!(
            "SELECT k.id, k.writes, k.used, {PERSON} FROM api_key k JOIN person p ON p.id = k.person WHERE k.hash = ? AND (k.expires = 0 OR k.expires > ?) AND p.disabled = 0 AND p.seen > ?"
        );
        let limit = if self.oidc().is_some() { now() - KEY_OWNER_LIMIT } else { -1 };
        let find = || async { self.db.row(&sql, &vals![hash(key), now(), limit]).await };
        let Some(mut row) = find().await? else { return Ok(None) };
        if self.oidc().is_some() {
            if !self.recheck_owner(row.int(3)).await? {
                return Ok(None);
            }
            // They may just have lost their rights, or their place here.
            let Some(fresh) = find().await? else { return Ok(None) };
            row = fresh;
        }
        // Noted at most once a minute: it is there to spot forgotten keys, not to count requests.
        if now() - row.int(2) > 60 {
            self.db.run(Stmt::new("UPDATE api_key SET used = ? WHERE id = ?", vals![now(), row.int(0)])).await?;
        }
        Ok(Some((user(&row, 3), row.flag(1))))
    }

    /// When the key of a request stops working; 0 for never.
    pub async fn key_ends(&self, headers: &HeaderMap) -> Res<i64> {
        let sql = "SELECT expires FROM api_key WHERE hash = ?";
        let row = self.db.row(sql, &vals![hash(api_key(headers).unwrap_or_default())]).await?;
        Ok(row.ok_or_else(|| Fail::missing("key"))?.int(0))
    }

    /// The `__Host-` prefix makes browsers refuse the cookie unless it is secure and tied to this exact host.
    fn session_cookie(&self) -> &'static str {
        if self.cfg.https() { "__Host-session" } else { "session" }
    }

    /// The secret that names the session a request belongs to.
    pub fn session_secret(&self, headers: &HeaderMap) -> Option<String> {
        cookie(headers, self.session_cookie())
    }

    pub fn set_cookie(&self, name: &str, value: &str, age: i64) -> Cookie {
        let secure = if self.cfg.https() { "; Secure" } else { "" };
        (header::SET_COOKIE, format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}"))
    }

    async fn start_session(&self, person: i64, sid: &str, tokens: &Tokens) -> Res<Cookie> {
        let cookie = token();
        let sealed = self.vault.seal("session", &serde_json::to_string(tokens).unwrap_or_default());
        let sid = Some(sid).filter(|s| !s.is_empty());
        self.db
            .batch(&[
                Stmt::new("DELETE FROM session WHERE expires < ?", vals![now()]),
                Stmt::new(
                    "INSERT INTO session (hash, person, csrf, sid, tokens, checked, expires, viewing_as) VALUES (?, ?, ?, ?, ?, ?, ?, NULL)",
                    vals![hash(&cookie), person, token(), sid, sealed, now(), now() + SESSION_LIFE],
                ),
                Stmt::new("UPDATE person SET seen = ? WHERE id = ?", vals![now(), person]),
            ])
            .await?;
        Ok(self.set_cookie(self.session_cookie(), &cookie, SESSION_LIFE))
    }
}

// ---- One-time links and new people ----

impl App {
    /// Makes a link that works once. Only its fingerprint is kept.
    pub async fn make_ticket(&self, t: &Ticket, days: i64) -> Res<String> {
        let (secret, link) = ticket_for(&self.cfg);
        self.db.batch(&[Stmt::new("DELETE FROM ticket WHERE expires < ?", vals![now()]), keep_ticket(&secret, t, days)]).await?;
        Ok(link)
    }

    async fn ticket(&self, secret: &str) -> Res<Ticket> {
        let sql = "SELECT data FROM ticket t WHERE hash = ? AND kind = 'join' AND expires > ? AND NOT EXISTS (SELECT 1 FROM person p WHERE p.id = t.person AND p.disabled = 1)";
        let row = self.db.row(sql, &vals![hash(secret), now()]).await?;
        let gone = || Fail::new(404, "This link has expired or was already used. Ask an administrator for a new one.");
        row.and_then(|r| serde_json::from_str(r.text(0)).ok()).ok_or_else(gone)
    }

    /// The statement that uses a ticket up. Nothing else in the same batch happens if it was used before.
    fn use_ticket(secret: &str) -> Stmt {
        Stmt::new("DELETE FROM ticket WHERE hash = ? AND expires > ?", vals![hash(secret), now()]).expect(1)
    }

    /// The statements for a new person, and the number they'll have.
    async fn new_person(&self, name: &str, handle: &str, email: Option<&str>, admin: bool, zone: &str) -> Res<(i64, Stmt)> {
        let id = ids::next();
        let name = people::tidy(name, 100);
        let name = if name.is_empty() { "New person".into() } else { name };
        let base: String = if handle.trim().is_empty() { &name } else { handle }.trim().to_lowercase().chars().take(80).collect();
        let taken = self.db.count("SELECT COUNT(*) FROM person WHERE handle = ?", &vals![&base]).await? > 0;
        let handle = if taken { format!("{base}-{}", id % 100_000) } else { base };
        let usual = self.setting("zone");
        let zone = if jiff::tz::TimeZone::get(zone).is_ok() { zone } else { usual.as_deref().unwrap_or("UTC") };
        let prefs = serde_json::to_string(&Prefs::fresh()).unwrap_or_default();
        Ok((
            id,
            Stmt::new(
                "INSERT INTO person (id, name, handle, email, admin, disabled, zone, picture, old_password, prefs, created, seen) VALUES (?, ?, ?, ?, ?, 0, ?, NULL, NULL, ?, ?, ?)",
                vals![id, name, handle, email, admin, zone, prefs, now(), now()],
            ),
        ))
    }

    /// On a new installation nobody can sign in yet, so the log shows a link that makes the first
    /// administrator. Reading the log takes access to the server, which is the proof needed.
    pub async fn first_run(&self) -> Res<()> {
        let sql = "SELECT COUNT(*) FROM person WHERE admin = 1 AND disabled = 0";
        if self.db.count(sql, &[]).await? > 0 || self.oidc().is_some_and(|o| o.admin_group.is_some()) {
            return Ok(());
        }
        let link = self.make_ticket(&Ticket { admin: true, ..Default::default() }, 1).await?;
        tracing::warn!("There is no administrator yet. Open this address within a day to become the first: {link}");
        Ok(())
    }
}
