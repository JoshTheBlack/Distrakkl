//! Sign-in, sessions, revocation and API keys.
//!
//! With an OpenID Connect provider, the provider decides who gets in, and is asked again while
//! people are signed in, so removing someone there ends their access here. Without one, people use
//! passkeys kept by this app. The two never work side by side: otherwise someone removed at the
//! provider could come back in with an old passkey.

use crate::{
    App,
    config::Oidc,
    crypto,
    crypto::{disguise, hash, same, token, undisguise},
    error::{ApiFail, Fail, Res},
    ids::{self, now},
    passkey,
    people::Prefs,
    web::shell,
};
use axum::{
    Form, Json,
    body::Bytes,
    extract::{FromRequest, FromRequestParts, Path, Query, Request, State},
    http::{HeaderMap, HeaderName, StatusCode, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
};
use distrakkl_store::{Row, Stmt, vals};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, atomic::Ordering::Relaxed};

/// How often a signed-in session is confirmed with the provider.
const RECHECK: i64 = 5 * 60;
/// How long a session survives while the provider can't be reached at all.
const OUTAGE_GRACE: i64 = 20 * 60;
/// Sessions are kept alive by use, up to this long without any.
const SESSION_LIFE: i64 = 30 * 86_400;
/// How long the provider gets to answer.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);
const LOGIN_LIFE: i64 = 10 * 60;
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

#[derive(Clone, Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    userinfo_endpoint: Option<String>,
    end_session_endpoint: Option<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
}

#[derive(Clone)]
pub struct Provider {
    /// The issuer as it was entered.
    asked: String,
    meta: Discovery,
    keys: JwkSet,
    keys_at: i64,
}

#[derive(Serialize, Deserialize)]
struct PendingLogin {
    state: String,
    nonce: String,
    verifier: String,
    next: String,
    /// The one-time link this sign-in came from, if any.
    ticket: String,
    /// The administrator who is trying out a provider with it.
    trial: Option<i64>,
    expires: i64,
}

/// Someone the provider vouched for who hasn't said yet whether they are new here.
#[derive(Serialize, Deserialize)]
struct Newcomer {
    issuer: String,
    subject: String,
    name: String,
    handle: String,
    /// Only when the provider checked that it's theirs.
    email: Option<String>,
    /// The address as the provider passed it on, which is no proof of anything.
    #[serde(default)]
    said: Option<String>,
    admin: bool,
    sid: String,
    tokens: Tokens,
    next: String,
    expires: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Tokens {
    access: String,
    refresh: Option<String>,
    id: String,
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
}

enum Check {
    /// Still welcome, with new tokens if they were renewed, and what the provider says about them now.
    Valid(Option<Tokens>, Value),
    Ended,
    /// No answer. Tokens that were renewed before that still have to be kept, as the old ones may no longer work.
    Unreachable(Option<Tokens>),
}

fn login_failed(detail: impl ToString) -> Fail {
    Fail::new(400, "Sign-in could not be completed. Please try again.").detail(detail)
}

fn provider_down(e: impl ToString) -> Fail {
    Fail::new(502, "The sign-in service is not responding. Please try again shortly.").detail(e)
}

/// Whether an answer says to come back later. That is no refusal, however much its number looks like one.
fn later(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 425 | 429)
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

/// Says that the provider entered in the app is in use.
pub const PROVIDER_ON: &str = "oidc_on";

impl App {
    /// The provider people sign in with, or nothing while they use passkeys.
    pub fn oidc(&self) -> Option<Arc<Oidc>> {
        self.sign_in.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn must_oidc(&self) -> Res<Arc<Oidc>> {
        self.oidc().ok_or_else(|| Fail::missing("page"))
    }

    /// The provider that is filled in, whether or not it's in use. What the server was started
    /// with goes before what is entered in the app.
    pub fn oidc_entered(&self) -> Option<Oidc> {
        if let Some(o) = &self.cfg.oidc {
            return Some(o.clone());
        }
        Some(Oidc {
            issuer: self.setting("oidc_issuer")?,
            client_id: self.setting("oidc_client_id")?,
            client_secret: self.setting("oidc_client_secret"),
            admin_group: self.setting("oidc_admin_group"),
        })
    }

    /// Goes back to passkeys. Whoever does it has to be able to get in afterwards, so without a
    /// passkey they get a link to make one.
    pub async fn leave_provider(&self, u: &User) -> Res<Option<String>> {
        if self.cfg.oidc.is_some() {
            return Err(Fail::bad("The provider is set where the server is started, so it can only be taken out there."));
        }
        if self.oidc().is_none() {
            return Err(Fail::bad("People already sign in with passkeys."));
        }
        let keys = self.db.count("SELECT COUNT(*) FROM passkey WHERE person = ?", &vals![u.id]).await?;
        let link = if keys == 0 { Some(self.make_ticket(&Ticket { person: Some(u.id), ..Default::default() }, 1).await?) } else { None };
        self.save_note(PROVIDER_ON, "").await?;
        self.load_settings().await?;
        self.record(&u.name, "Went back to passkeys").await;
        Ok(link)
    }

    /// Starts using the provider, now that this administrator has signed in with it.
    async fn use_provider(&self, headers: &HeaderMap, person: i64, who: &Newcomer, by_group: Option<bool>) -> Res<Cookie> {
        let me = self.session_user(headers).await?.filter(|u| u.id == person && u.admin);
        let me = me.ok_or_else(|| Fail::new(403, "You were signed out here meanwhile. Sign in again, and try the provider once more."))?;
        if by_group == Some(false) {
            return Err(Fail::bad(
                "The provider let you in, but you aren't in the administrators' group you entered, so you'd have lost your rights here. Nothing was changed. The provider also has to pass on the groups.",
            ));
        }
        let sql = "SELECT person FROM identity WHERE issuer = ? AND subject = ?";
        let known = self.db.row(sql, &vals![&who.issuer, &who.subject]).await?.map(|r| r.int(0));
        if known.is_some_and(|k| k != me.id) {
            return Err(Fail::bad("That account at the provider belongs to someone else here. Nothing was changed."));
        }
        if known.is_none() {
            let sql = "INSERT INTO identity (issuer, subject, person, created) VALUES (?, ?, ?, ?)";
            self.db.run(Stmt::new(sql, vals![&who.issuer, &who.subject, me.id, now()])).await?;
        }
        self.save_note(PROVIDER_ON, "yes").await?;
        self.load_settings().await?;
        self.record(&me.name, "Switched to the sign-in provider").await;
        self.start_session(me.id, &who.sid, &who.tokens).await
    }

    fn site(&self) -> (String, String) {
        (self.cfg.host().into(), self.cfg.origin())
    }

    /// The provider's name for itself, which is part of every identity.
    pub async fn issuer(&self) -> Res<String> {
        let o = self.oidc_entered().ok_or_else(|| Fail::bad("No sign-in provider is set up."))?;
        Ok(self.provider(&o).await?.meta.issuer)
    }

    async fn provider(&self, o: &Oidc) -> Res<Provider> {
        let mut slot = self.provider.lock().await;
        let issuer = &o.issuer;
        if let Some(p) = slot.as_ref().filter(|p| p.asked == *issuer) {
            return Ok(p.clone());
        }
        let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
        let meta: Discovery = self.get_provider_json(&url).await?;
        if meta.issuer.trim_end_matches('/') != issuer.trim_end_matches('/') {
            return Err(provider_down("the discovery document names a different issuer"));
        }
        if self.cfg.https() {
            let all =
                [Some(&meta.authorization_endpoint), Some(&meta.token_endpoint), Some(&meta.jwks_uri), meta.userinfo_endpoint.as_ref()];
            if all.into_iter().flatten().any(|u| !u.starts_with("https://")) {
                return Err(provider_down("the discovery document lists an address without https"));
            }
        }
        let keys = self.get_provider_json(&meta.jwks_uri).await?;
        let p = Provider { asked: issuer.clone(), meta, keys, keys_at: now() };
        *slot = Some(p.clone());
        Ok(p)
    }

    async fn get_provider_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Res<T> {
        let r = self.net.trusted().get(url).timeout(PATIENCE).send().await.and_then(|r| r.error_for_status()).map_err(provider_down)?;
        r.json().await.map_err(provider_down)
    }

    /// Checks the signature, issuer, audience and (when it must have one) expiry of a provider's token.
    async fn verify_token(&self, o: &Oidc, jwt: &str, need_expiry: bool) -> Res<Value> {
        let head = jsonwebtoken::decode_header(jwt).map_err(login_failed)?;
        // Only public-key signatures. Accepting shared-secret ones would let the client secret forge sign-ins.
        if matches!(head.alg, Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512) {
            return Err(login_failed("token uses a shared-secret signature"));
        }
        let mut p = self.provider(o).await?;
        let find = |p: &Provider| match &head.kid {
            Some(kid) => p.keys.find(kid).cloned(),
            None if p.keys.keys.len() == 1 => p.keys.keys.first().cloned(),
            None => None,
        };
        let mut key = find(&p);
        // Providers rotate keys. The time limit stops made-up key numbers from causing a fetch each time.
        if key.is_none() && now() - p.keys_at > 60 {
            p.keys = self.get_provider_json(&p.meta.jwks_uri).await?;
            p.keys_at = now();
            *self.provider.lock().await = Some(p.clone());
            key = find(&p);
        }
        let key = key.ok_or_else(|| login_failed("token signed by an unknown key"))?;
        let mut rules = Validation::new(head.alg);
        rules.set_audience(&[&o.client_id]);
        rules.set_issuer(&[&p.meta.issuer]);
        rules.set_required_spec_claims(if need_expiry { &["exp", "iss", "aud", "sub"][..] } else { &["iss", "aud"][..] });
        rules.leeway = 60;
        let key = DecodingKey::from_jwk(&key).map_err(login_failed)?;
        Ok(jsonwebtoken::decode::<Value>(jwt, &key, &rules).map_err(login_failed)?.claims)
    }

    /// `Ok(None)` means the provider answered and refused.
    async fn ask_for_tokens(&self, o: &Oidc, meta: &Discovery, form: &[(&str, &str)]) -> Res<Option<TokenReply>> {
        let mut form = form.to_vec();
        let mut req = self.net.trusted().post(&meta.token_endpoint).timeout(PATIENCE);
        let methods = &meta.token_endpoint_auth_methods_supported;
        match &o.client_secret {
            // Basic is the standard's default when the provider doesn't list its methods.
            Some(s) if methods.is_empty() || methods.iter().any(|m| m == "client_secret_basic") => {
                let enc = |v: &str| url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>();
                req = req.basic_auth(enc(&o.client_id), Some(enc(s)));
            }
            Some(s) => form.extend([("client_id", o.client_id.as_str()), ("client_secret", s.as_str())]),
            None => form.push(("client_id", &o.client_id)),
        }
        let r = req.form(&form).send().await.map_err(provider_down)?;
        if r.status().is_client_error() && !later(r.status()) {
            let status = r.status().as_u16();
            let why = r.json::<Value>().await.unwrap_or_default();
            // Then it's this app that was refused, as after a change of its secret, and nobody has to go for that.
            if why["error"] == "invalid_client" {
                return Err(provider_down("the provider doesn't accept the client ID or secret"));
            }
            tracing::info!(status, "the provider refused a token request");
            return Ok(None);
        }
        r.error_for_status().map_err(provider_down)?.json().await.map(Some).map_err(provider_down)
    }

    /// What the provider says about whoever an access token is for. `Ok(None)` means it refused.
    async fn user_info(&self, url: &str, access: &str) -> Res<Option<Value>> {
        let r = self.net.trusted().get(url).timeout(PATIENCE).bearer_auth(access).send().await.map_err(provider_down)?;
        if r.status().is_client_error() && !later(r.status()) {
            return Ok(None);
        }
        r.error_for_status().map_err(provider_down)?.json().await.map(Some).map_err(provider_down)
    }

    fn no_answer(f: Fail, renewed: Option<Tokens>) -> Check {
        f.log();
        Check::Unreachable(renewed)
    }

    async fn confirm(&self, o: &Oidc, subjects: &[String], t: &Tokens) -> Check {
        let p = match self.provider(o).await {
            Ok(p) => p,
            Err(f) => return Self::no_answer(f, None),
        };
        let mut access = t.access.clone();
        let mut renewed = None;
        // Renewing is what proves somebody is still allowed in: some providers keep answering
        // questions about a person who has been switched off for as long as the old token lasts.
        if let Some(refresh) = &t.refresh {
            match self.ask_for_tokens(o, &p.meta, &[("grant_type", "refresh_token"), ("refresh_token", refresh)]).await {
                Ok(Some(r)) => {
                    access = r.access_token.clone();
                    renewed = Some(Tokens {
                        access: r.access_token,
                        refresh: r.refresh_token.or_else(|| t.refresh.clone()),
                        id: r.id_token.unwrap_or_else(|| t.id.clone()),
                    });
                }
                Ok(None) => return Check::Ended,
                Err(f) => return Self::no_answer(f, None),
            }
        }
        let Some(url) = &p.meta.userinfo_endpoint else {
            // Then the renewed ID token has to say it.
            let Some(t) = renewed else { return Check::Ended };
            return match self.verify_token(o, &t.id, true).await {
                Ok(claims) => Check::Valid(Some(t), claims),
                Err(_) => Check::Ended,
            };
        };
        match self.user_info(url, &access).await {
            Ok(Some(v)) if subjects.iter().any(|s| same(s, v["sub"].as_str().unwrap_or_default())) => Check::Valid(renewed, v),
            Ok(_) => Check::Ended,
            Err(f) => Self::no_answer(f, renewed),
        }
    }

    /// Whether the provider says this person is an administrator. None when it's left to the app.
    fn admin_by_group(o: &Oidc, claims: &Value) -> Option<bool> {
        let wanted = o.admin_group.as_ref()?;
        // Some providers leave the list out for somebody who is in no group at all, so a missing
        // list has to count as an empty one. Otherwise the last group could never be taken away.
        let groups = &claims["groups"];
        let has = |g: &str| wanted.split(',').any(|w| w.trim() == g);
        Some(groups.as_array().map_or_else(|| groups.as_str().is_some_and(has), |a| a.iter().filter_map(Value::as_str).any(has)))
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
            let issuer = self.provider(o).await.map(|p| p.meta.issuer).unwrap_or(o.issuer.clone());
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

    pub async fn user(&self, id: i64) -> Res<Option<User>> {
        Ok(self.db.row(&format!("SELECT {PERSON} FROM person p WHERE p.id = ?"), &vals![id]).await?.map(|r| user(&r, 0)))
    }

    /// The secret that names the session a request belongs to.
    pub fn session_secret(&self, headers: &HeaderMap) -> Option<String> {
        cookie(headers, self.session_cookie())
    }

    fn login_cookie(&self) -> &'static str {
        if self.cfg.https() { "__Host-login" } else { "login" }
    }

    pub fn set_cookie(&self, name: &str, value: &str, age: i64) -> Cookie {
        let secure = if self.cfg.https() { "; Secure" } else { "" };
        (header::SET_COOKIE, format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure}"))
    }

    /// Where the provider lives, which the browser must be allowed to send people to. That goes for
    /// one that is still being set up as well: trying it out starts with a form here.
    pub fn provider_origin(&self) -> Option<String> {
        url::Url::parse(&self.oidc_entered()?.issuer).ok().map(|u| u.origin().ascii_serialization())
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

    // ---- One-time links ----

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
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(100).collect();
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

/// Only addresses on this site, so that a crafted link can't send someone elsewhere after sign-in.
pub fn safe_next(next: &str) -> &str {
    let ok = next.starts_with('/') && !next.starts_with("//") && !next.contains(['\\', '\r', '\n', '\t']);
    if ok { next } else { "/" }
}

pub fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

// ---- Who is making the request ----

impl FromRequestParts<Arc<App>> for User {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Response> {
        match app.session_user(&parts.headers).await {
            Ok(Some(u)) => app.allow(u.id).map(|_| u).map_err(IntoResponse::into_response),
            Ok(None) => {
                // A lost form can't be sent again after signing in, so only pages come back to where they were.
                let next = if parts.method == "GET" { parts.uri.path_and_query().map_or("/", |p| p.as_str()) } else { "/" };
                let to = format!("/login?next={}", encode(next));
                // Part of a page can't be replaced with the sign-in page; the whole page has to go there.
                if parts.headers.contains_key("hx-request") {
                    return Err((StatusCode::UNAUTHORIZED, [("hx-redirect", to)]).into_response());
                }
                Err(Redirect::to(&to).into_response())
            }
            Err(e) => Err(e.into_response()),
        }
    }
}

pub struct Admin(pub User);

impl FromRequestParts<Arc<App>> for Admin {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, Response> {
        let u = User::from_request_parts(parts, app).await?;
        u.needs_admin().map(|_| Admin(u)).map_err(IntoResponse::into_response)
    }
}

/// Someone calling the API with a key. Cookies are ignored there on purpose: a browser sends
/// cookies on its own, which would let other sites make requests in the person's name.
pub struct KeyUser(pub User);

impl FromRequestParts<Arc<App>> for KeyUser {
    type Rejection = ApiFail;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, ApiFail> {
        let (u, writes) = app.key_user(&parts.headers).await?.ok_or_else(|| Fail::new(401, "A valid API key is required."))?;
        app.allow(u.id)?;
        if parts.method != "GET" && !writes {
            return Err(Fail::new(403, "This key can only read.").into());
        }
        Ok(KeyUser(u))
    }
}

/// The same, for an administrator.
pub struct KeyAdmin(pub User);

impl FromRequestParts<Arc<App>> for KeyAdmin {
    type Rejection = ApiFail;
    async fn from_request_parts(parts: &mut Parts, app: &Arc<App>) -> Result<Self, ApiFail> {
        let KeyUser(u) = KeyUser::from_request_parts(parts, app).await?;
        u.needs_admin()?;
        Ok(KeyAdmin(u))
    }
}

/// Fields of a submitted form.
#[derive(Default)]
pub struct Fields(pub Vec<(String, String)>);

impl Fields {
    pub fn get(&self, name: &str) -> &str {
        self.0.iter().find(|(n, _)| n == name).map_or("", |(_, v)| v.trim())
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.0.iter().filter(move |(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.iter().any(|(n, _)| n == name)
    }

    pub fn number(&self, name: &str) -> Res<i64> {
        self.get(name).parse().map_err(|_| Fail::bad("That form is incomplete. Reload the page and try again."))
    }
}

pub fn from_here(app: &App, headers: &HeaderMap) -> bool {
    headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()).is_none_or(|o| o == app.cfg.origin())
}

pub fn check_csrf(app: &App, headers: &HeaderMap, user: &User, sent: &str) -> Res<()> {
    if !from_here(app, headers) || user.csrf.is_empty() || !undisguise(sent).is_some_and(|s| same(&user.csrf, &s)) {
        return Err(Fail::new(403, "This page has expired. Go back, reload it and try again."));
    }
    Ok(())
}

/// A form from this site's own page. Building one proves that, so a handler can't receive a form
/// without the check having passed.
pub struct Posted {
    pub user: User,
    pub form: Fields,
    /// Sent by htmx, which wants only the changed part of the page back.
    pub part: bool,
    pub back: String,
}

impl FromRequest<Arc<App>> for Posted {
    type Rejection = Response;
    async fn from_request(req: Request, app: &Arc<App>) -> Result<Self, Response> {
        let (mut parts, body) = req.into_parts();
        let user = User::from_request_parts(&mut parts, app).await?;
        let headers = parts.headers.clone();
        let list = Form::<Vec<(String, String)>>::from_request(Request::from_parts(parts, body), app).await;
        let form = Fields(list.map_err(IntoResponse::into_response)?.0);
        let sent = headers.get("x-csrf").and_then(|v| v.to_str().ok()).unwrap_or(form.get("csrf"));
        check_csrf(app, &headers, &user, sent).map_err(IntoResponse::into_response)?;
        let back = headers.get(header::REFERER).and_then(|v| v.to_str().ok()).and_then(|r| r.strip_prefix(&app.cfg.origin()));
        let back = safe_next(back.unwrap_or("/")).to_string();
        Ok(Posted { user, form, part: headers.contains_key("hx-request"), back })
    }
}

impl Posted {
    pub fn admin(self) -> Res<Self> {
        self.user.needs_admin().map(|_| self)
    }

    /// Back to the page the form was on.
    pub fn done(&self) -> Response {
        Redirect::to(&self.back).into_response()
    }
}

// ---- Pages ----

/// Reads a form with a file in it. The usual check can't read that kind, so it's done here.
/// Returns the other fields and the file.
pub async fn upload(app: &App, headers: &HeaderMap, u: &User, mut form: axum::extract::Multipart) -> Res<(Fields, Vec<u8>)> {
    let bad = |e: axum::extract::multipart::MultipartError| Fail::bad("The file didn't arrive whole. It can be up to 20 MB.").detail(e);
    let (mut fields, mut file) = (vec![], vec![]);
    while let Some(f) = form.next_field().await.map_err(bad)? {
        match (f.name().unwrap_or("").to_string(), f.file_name().is_some()) {
            (_, true) => file = f.bytes().await.map_err(bad)?.to_vec(),
            (name, false) => fields.push((name, f.text().await.map_err(bad)?)),
        }
    }
    let fields = Fields(fields);
    check_csrf(app, headers, u, fields.get("csrf"))?;
    Ok((fields, file))
}

#[derive(Deserialize)]
pub struct Next {
    #[serde(default)]
    next: String,
    #[serde(default)]
    ticket: String,
}

pub async fn login_page(State(app): State<Arc<App>>, Query(q): Query<Next>, headers: HeaderMap) -> Res<Response> {
    let next = safe_next(&q.next);
    if app.session_user(&headers).await?.is_some() {
        return Ok(Redirect::to(next).into_response());
    }
    let old = app.old_passwords().await? > 0;
    Ok(shell::login(next, app.oidc().is_some(), old).into_response())
}

pub async fn start(State(app): State<Arc<App>>, Query(q): Query<Next>) -> Res<Response> {
    let o = app.must_oidc()?;
    go_to_provider(&app, &o, q, None).await
}

/// An administrator signs in with a provider that isn't in use yet. When that works it is from then on.
pub async fn try_provider(State(app): State<Arc<App>>, p: Posted) -> Res<Response> {
    let p = p.admin()?;
    if app.oidc().is_some() {
        return Err(Fail::bad("The provider is in use already."));
    }
    let o = app.oidc_entered().ok_or_else(|| Fail::bad("Enter and save at least the issuer and the client ID first."))?;
    if app.cfg.https() && !o.issuer.starts_with("https://") {
        // Without encryption, anyone on the way could read the client secret and forge sign-ins.
        return Err(Fail::bad("The issuer has to start with https://."));
    }
    let next = Next { next: "/admin/settings/signin".into(), ticket: String::new() };
    go_to_provider(&app, &o, next, Some(p.user.id)).await
}

async fn go_to_provider(app: &App, o: &Oidc, q: Next, trial: Option<i64>) -> Res<Response> {
    let p = app.provider(o).await?;
    let login = PendingLogin {
        state: token(),
        nonce: token(),
        verifier: token(),
        next: safe_next(&q.next).into(),
        ticket: q.ticket.chars().take(100).collect(),
        trial,
        expires: now() + LOGIN_LIFE,
    };
    let mut scope = "openid email profile".to_string();
    // Without offline_access, some providers give tokens that can't be renewed.
    for extra in ["offline_access", "groups"] {
        if p.meta.scopes_supported.iter().any(|s| s == extra) {
            scope.push(' ');
            scope.push_str(extra);
        }
    }
    let mut url = url::Url::parse(&p.meta.authorization_endpoint).map_err(provider_down)?;
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", &o.client_id),
        ("redirect_uri", &app.cfg.link("/auth/callback")),
        ("scope", &scope),
        ("state", &login.state),
        ("nonce", &login.nonce),
        ("code_challenge", &crypto::pkce_challenge(&login.verifier)),
        ("code_challenge_method", "S256"),
    ]);
    // Kept in a sealed cookie, so abandoned sign-ins leave nothing behind on the server.
    let sealed = app.vault.seal("login", &serde_json::to_string(&login).unwrap_or_default());
    Ok(([app.set_cookie(app.login_cookie(), &sealed, LOGIN_LIFE)], Redirect::to(url.as_str())).into_response())
}

#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

fn go(next: &str, cookies: impl IntoIterator<Item = Cookie>) -> Res<Response> {
    let mut r = Redirect::to(safe_next(next)).into_response();
    for (k, v) in cookies {
        r.headers_mut().append(k, v.parse().map_err(login_failed)?);
    }
    Ok(r)
}

pub async fn callback(State(app): State<Arc<App>>, Query(q): Query<Callback>, headers: HeaderMap) -> Res<Response> {
    let login: PendingLogin = cookie(&headers, app.login_cookie())
        .and_then(|c| app.vault.open("login", &c))
        .and_then(|c| serde_json::from_str(&c).ok())
        .filter(|l: &PendingLogin| l.expires > now())
        .ok_or_else(|| login_failed("no sign-in in progress"))?;
    if !same(&login.state, q.state.as_deref().unwrap_or_default()) {
        return Err(login_failed("state does not match"));
    }
    if let Some(e) = q.error {
        return Err(login_failed(format!("provider answered {e:?}")));
    }
    let o = if login.trial.is_some() { Arc::new(app.oidc_entered().ok_or_else(|| Fail::missing("provider"))?) } else { app.must_oidc()? };
    let p = app.provider(&o).await?;
    let form = [
        ("grant_type", "authorization_code"),
        ("code", q.code.as_deref().unwrap_or_default()),
        ("redirect_uri", &app.cfg.link("/auth/callback")),
        ("code_verifier", &login.verifier),
    ];
    let reply = app.ask_for_tokens(&o, &p.meta, &form).await?.ok_or_else(|| login_failed("code refused"))?;
    let id_token = reply.id_token.ok_or_else(|| login_failed("no ID token"))?;
    let mut claims = app.verify_token(&o, &id_token, true).await?;
    if !same(claims["nonce"].as_str().unwrap_or_default(), &login.nonce) {
        return Err(login_failed("nonce does not match"));
    }
    let subject = claims["sub"].as_str().unwrap_or_default().to_string();
    let sid = claims["sid"].as_str().map(hash).unwrap_or_default();
    // Many providers give names and groups only when asked separately. That counts only if it is
    // about the same person.
    if let Some(url) = &p.meta.userinfo_endpoint {
        let info = app.user_info(url, &reply.access_token).await?.ok_or_else(|| login_failed("user information refused"))?;
        if App::admin_by_group(&o, &claims) == Some(true) && info["groups"].is_null() {
            tracing::warn!(
                "The sign-in provider names someone's groups when they sign in, but not when asked again. Administrators will lose that role within minutes. Have it include the groups in its user information too."
            );
        }
        if let (true, Some(all), Some(more)) = (info["sub"].as_str() == Some(&subject), claims.as_object_mut(), info.as_object()) {
            more.iter().for_each(|(k, v)| {
                all.entry(k.clone()).or_insert(v.clone());
            });
        }
    }
    let email = claims["email"].as_str().map(str::to_lowercase).filter(|e| e.len() < 190);
    let verified = claims["email_verified"] == true || claims["email_verified"] == "true";
    let handle = claims["preferred_username"].as_str().or(email.as_deref()).unwrap_or(&subject).to_string();
    let who = Newcomer {
        issuer: p.meta.issuer.clone(),
        subject,
        name: claims["name"].as_str().unwrap_or(&handle).chars().take(100).collect(),
        handle,
        said: email.clone(),
        email: email.filter(|_| verified),
        admin: App::admin_by_group(&o, &claims).unwrap_or(false),
        sid,
        tokens: Tokens { access: reply.access_token, refresh: reply.refresh_token, id: id_token },
        next: login.next,
        expires: now() + LOGIN_LIFE,
    };
    let clear = app.set_cookie(app.login_cookie(), "", 0);
    if let Some(person) = login.trial {
        let session = app.use_provider(&headers, person, &who, App::admin_by_group(&o, &claims)).await?;
        return go(&who.next, [session, clear]);
    }

    let sql = "SELECT p.id, p.disabled, p.name FROM identity i JOIN person p ON p.id = i.person WHERE i.issuer = ? AND i.subject = ?";
    if let Some(r) = app.db.row(sql, &vals![&who.issuer, &who.subject]).await? {
        if r.flag(1) {
            return Err(Fail::new(403, "Your account here has been switched off. Ask an administrator."));
        }
        let mut changes = vec![Stmt::new(
            "UPDATE person SET email = COALESCE(?, email), old_password = NULL WHERE id = ?",
            vals![who.email.clone(), r.int(0)],
        )];
        if let Some(admin) = App::admin_by_group(&o, &claims) {
            changes.push(Stmt::new("UPDATE person SET admin = ? WHERE id = ?", vals![admin, r.int(0)]));
        }
        app.db.batch(&changes).await?;
        let session = app.start_session(r.int(0), &who.sid, &who.tokens).await?;
        app.record(r.text(2), "Signed in").await;
        return go(&who.next, [session, clear]);
    }
    if !login.ticket.is_empty() {
        let ticket = app.ticket(&login.ticket).await?;
        return app.settle(who, ticket.person, ticket.admin, Some(&login.ticket)).await;
    }
    // Someone from before the move would otherwise end up with a second, empty account.
    if app.unconnected().await? {
        let sealed = app.vault.seal("newcomer", &serde_json::to_string(&who).unwrap_or_default());
        // Tokens can be larger than a cookie may be, so this one waits on the server.
        let key = token();
        app.db
            .run(Stmt::new(
                "INSERT INTO ticket (hash, kind, person, data, expires) VALUES (?, 'newcomer', NULL, ?, ?)",
                vals![hash(&key), sealed, who.expires],
            ))
            .await?;
        return go("/welcome", [app.set_cookie(app.login_cookie(), &key, LOGIN_LIFE)]);
    }
    app.settle(who, None, false, None).await
}

impl App {
    pub async fn old_passwords(&self) -> Res<i64> {
        Ok(self.db.count("SELECT COUNT(*) FROM person WHERE old_password IS NOT NULL", &[]).await?)
    }

    /// Whether anyone's account from before the provider is still waiting to be connected to it.
    async fn unconnected(&self) -> Res<bool> {
        let sql = "SELECT COUNT(*) FROM person p WHERE p.disabled = 0 AND NOT EXISTS (SELECT 1 FROM identity i WHERE i.person = p.id)";
        Ok(self.db.count(sql, &[]).await? > 0)
    }

    /// Ties a provider's account to a person here, making the person if there isn't one yet.
    async fn settle(&self, who: Newcomer, person: Option<i64>, admin: bool, ticket: Option<&str>) -> Res<Response> {
        let mut steps: Vec<Stmt> = ticket.map(Self::use_ticket).into_iter().collect();
        let id = match person {
            Some(id) => {
                steps.push(Stmt::new(
                    "UPDATE person SET old_password = NULL, email = COALESCE(?, email) WHERE id = ?",
                    vals![who.email.clone(), id],
                ));
                // Passkeys belong to installations without a provider.
                steps.push(Stmt::new("DELETE FROM passkey WHERE person = ?", vals![id]));
                id
            }
            None => {
                let (id, make) = self.new_person(&who.name, &who.handle, who.email.as_deref(), admin || who.admin, "UTC").await?;
                steps.push(make);
                id
            }
        };
        steps.push(Stmt::new(
            "INSERT INTO identity (issuer, subject, person, created) VALUES (?, ?, ?, ?)",
            vals![&who.issuer, &who.subject, id, now()],
        ));
        // Many providers never say an address was checked, and this only shortens a list.
        steps.extend(who.said.as_deref().map(crate::invite::arrived));
        self.db.batch(&steps).await?;
        self.record(&who.name, if person.is_some() { "Linked their account to the sign-in provider" } else { "Joined" }).await;
        let session = self.start_session(id, &who.sid, &who.tokens).await?;
        go(&who.next, [session, self.set_cookie(self.login_cookie(), "", 0)])
    }

    async fn newcomer(&self, headers: &HeaderMap) -> Res<(String, Newcomer)> {
        let gone = || Fail::new(400, "This took too long. Please sign in again.");
        let key = cookie(headers, self.login_cookie()).ok_or_else(gone)?;
        let row =
            self.db.row("SELECT data FROM ticket WHERE hash = ? AND kind = 'newcomer' AND expires > ?", &vals![hash(&key), now()]).await?;
        let who = row.and_then(|r| self.vault.open("newcomer", r.text(0))).and_then(|d| serde_json::from_str(&d).ok());
        who.map(|w| (key, w)).ok_or_else(gone)
    }

    /// Checks a user name and password from the previous version, slowly and a few times only.
    async fn old_person(&self, handle: &str, password: &str) -> Res<i64> {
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
}

/// Asks someone the provider vouched for whether they had an account before the move.
pub async fn welcome(State(app): State<Arc<App>>, headers: HeaderMap) -> Res<Response> {
    let (_, who) = app.newcomer(&headers).await?;
    Ok(shell::welcome(&who.name, app.old_passwords().await? > 0).into_response())
}

/// These forms come from people who have no session yet, so there is no token to check. The cookie
/// isn't sent with requests from other sites, and the browser names the page the form was on.
pub async fn welcome_done(State(app): State<Arc<App>>, headers: HeaderMap, Form(f): Form<Vec<(String, String)>>) -> Res<Response> {
    if !from_here(&app, &headers) {
        return Err(login_failed("form from another site"));
    }
    let f = Fields(f);
    let (key, who) = app.newcomer(&headers).await?;
    let person = if f.has("new") { None } else { Some(app.old_person(f.get("handle"), f.get("password")).await?) };
    app.settle(who, person, false, Some(&key)).await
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

// ---- Passkeys ----

impl App {
    fn passkeys_on(&self, headers: &HeaderMap) -> Res<()> {
        if self.oidc().is_some() {
            return Err(Fail::bad("People sign in with the provider here, not with passkeys."));
        }
        if from_here(self, headers) { Ok(()) } else { Err(login_failed("request from another site")) }
    }
}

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

// ---- Signing out ----

pub async fn logout(State(app): State<Arc<App>>, headers: HeaderMap, _p: Posted) -> Res<Response> {
    let mut to = "/login".to_string();
    if let Some(c) = cookie(&headers, app.session_cookie()) {
        let id = hash(&c);
        let row = app.db.row("SELECT tokens FROM session WHERE hash = ?", &vals![&id]).await?;
        app.db.run(Stmt::new("DELETE FROM session WHERE hash = ?", vals![&id])).await?;
        let tokens: Option<Tokens> = row.and_then(|r| app.vault.open("session", r.text(0))).and_then(|t| serde_json::from_str(&t).ok());
        if let Some(o) = app.oidc()
            && let (Some(t), Ok(p)) = (tokens.filter(|t| !t.id.is_empty()), app.provider(&o).await)
            && let Some(mut url) = p.meta.end_session_endpoint.as_deref().and_then(|u| url::Url::parse(u).ok())
        {
            url.query_pairs_mut().extend_pairs([("id_token_hint", t.id.as_str()), ("post_logout_redirect_uri", &app.cfg.link("/login"))]);
            to = url.into();
        }
    }
    Ok(([app.set_cookie(app.session_cookie(), "", 0)], Redirect::to(&to)).into_response())
}

#[derive(Deserialize)]
pub struct LogoutNotice {
    logout_token: String,
}

/// The provider calls this directly when someone's access ends. The signed token is the proof, so
/// no cookie is involved.
pub async fn backchannel_logout(State(app): State<Arc<App>>, Form(f): Form<LogoutNotice>) -> Response {
    let outcome = async {
        let c = app.verify_token(&*app.must_oidc()?, &f.logout_token, false).await?;
        let recent = c["iat"].as_f64().is_some_and(|t| (now() as f64 - t).abs() < 600.0);
        let is_logout = c["events"]["http://schemas.openid.net/event/backchannel-logout"].is_object();
        // The nonce rule stops an ordinary ID token from being passed off as a logout notice.
        if !recent || !is_logout || !c["nonce"].is_null() {
            return Err(login_failed("not a valid logout notice"));
        }
        let theirs = "person IN (SELECT person FROM identity WHERE issuer = ? AND subject = ?)";
        let iss = c["iss"].as_str().unwrap_or_default();
        let (which, args) = match (c["sid"].as_str(), c["sub"].as_str()) {
            (Some(sid), Some(sub)) => (format!("sid = ? AND {theirs}"), vals![hash(sid), iss, sub].to_vec()),
            (Some(sid), None) => ("sid = ?".into(), vals![hash(sid)].to_vec()),
            (None, Some(sub)) => (theirs.into(), vals![iss, sub].to_vec()),
            _ => return Err(login_failed("logout notice names nobody")),
        };
        let people = app.db.rows(&format!("SELECT DISTINCT person FROM session WHERE {which}"), &args).await?;
        let mut steps = vec![Stmt::new(format!("DELETE FROM session WHERE {which}"), args)];
        // Without a session there is nothing left to ask the provider with, so their API keys don't get the usual time.
        let sql =
            "UPDATE person SET seen = ? WHERE id = ? AND seen > ? AND NOT EXISTS (SELECT 1 FROM session s WHERE s.person = person.id)";
        let seen = now() - KEY_OWNER_LIMIT + KEY_ENDED_LIMIT;
        steps.extend(people.iter().map(|p| Stmt::new(sql, vals![seen, p.int(0), seen])));
        let ended = app.db.batch(&steps).await?[0];
        tracing::info!(ended, "the provider ended sessions");
        Ok(())
    };
    match outcome.await {
        Ok(()) => (StatusCode::OK, Bytes::new()).into_response(),
        Err(e) => {
            e.log();
            (StatusCode::BAD_REQUEST, Bytes::from_static(b"{\"error\":\"invalid_request\"}")).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_stays_on_this_site() {
        for bad in ["https://evil.test", "//evil.test", "/\\evil.test", "/\t/evil.test", "", "javascript:alert(1)"] {
            assert_eq!(safe_next(bad), "/", "{bad}");
        }
        assert_eq!(safe_next("/calendar?x=2"), "/calendar?x=2");
    }
}
