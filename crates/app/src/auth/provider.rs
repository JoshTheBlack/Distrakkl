//! Signing in with an OpenID Connect provider, and hearing from it whether someone is still welcome.

use super::{
    Cookie, KEY_ENDED_LIMIT, KEY_OWNER_LIMIT, Next, Posted, Ticket, User, arrival::discord_picture, cookie, login_failed, requests::Fields,
    requests::from_here, safe_next,
};
use crate::{
    App,
    config::Oidc,
    crypto::{self, hash, same, token},
    error::{Fail, Res},
    ids::now,
    people::tidy,
    web::shell,
};
use axum::{
    Form,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Redirect, Response},
};
use distrakkl_store::{Stmt, vals};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, jwk::JwkSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// How long the provider gets to answer.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

const LOGIN_LIFE: i64 = 10 * 60;

/// How long the browser remembers one that took too long, to start it again as it was.
const LOGIN_KEPT: i64 = 24 * 60 * 60;

/// Marks a sign-in that was started again by itself, which is done only once.
const AGAIN: &str = "again.";

/// Says that the provider entered in the app is in use.
pub const PROVIDER_ON: &str = "oidc_on";

#[derive(Clone, Deserialize)]
pub(super) struct Discovery {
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
pub(super) struct PendingLogin {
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
pub(super) struct Newcomer {
    issuer: String,
    subject: String,
    name: String,
    handle: String,
    /// Only when the provider checked that it's theirs.
    email: Option<String>,
    /// The address as the provider passed it on, which is no proof of anything.
    #[serde(default)]
    said: Option<String>,
    /// Their name at Discord, if they came by way of that.
    #[serde(default)]
    discord: Option<String>,
    /// The address of a picture to start with.
    #[serde(default)]
    picture: Option<String>,
    admin: bool,
    sid: String,
    tokens: Tokens,
    next: String,
    expires: i64,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Tokens {
    access: String,
    refresh: Option<String>,
    id: String,
}

#[derive(Deserialize)]
pub(super) struct TokenReply {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
}

pub(super) enum Check {
    /// Still welcome, with new tokens if they were renewed, and what the provider says about them now.
    Valid(Option<Tokens>, Value),
    Ended,
    /// No answer. Tokens that were renewed before that still have to be kept, as the old ones may no longer work.
    Unreachable(Option<Tokens>),
}

pub(super) fn provider_down(e: impl ToString) -> Fail {
    Fail::new(502, "The sign-in service is not responding. Please try again shortly.").detail(e)
}

/// Whether an answer says to come back later. That is no refusal, however much its number looks like one.
pub(super) fn later(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 425 | 429)
}

impl App {
    /// The provider people sign in with, or nothing while they use passkeys.
    pub fn oidc(&self) -> Option<Arc<Oidc>> {
        self.sign_in.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(super) fn must_oidc(&self) -> Res<Arc<Oidc>> {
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
    pub(super) async fn use_provider(&self, headers: &HeaderMap, person: i64, who: &Newcomer, by_group: Option<bool>) -> Res<Cookie> {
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

    /// The provider's name for itself, which is part of every identity.
    pub async fn issuer(&self) -> Res<String> {
        let o = self.oidc_entered().ok_or_else(|| Fail::bad("No sign-in provider is set up."))?;
        self.issuer_of(&o).await
    }

    pub(super) async fn issuer_of(&self, o: &Oidc) -> Res<String> {
        Ok(self.provider(o).await?.meta.issuer)
    }

    pub(super) async fn provider(&self, o: &Oidc) -> Res<Provider> {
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

    pub(super) async fn get_provider_json<T: serde::de::DeserializeOwned>(&self, url: &str) -> Res<T> {
        let r = self.net.trusted().get(url).timeout(PATIENCE).send().await.and_then(|r| r.error_for_status()).map_err(provider_down)?;
        r.json().await.map_err(provider_down)
    }

    /// Checks the signature, issuer, audience and (when it must have one) expiry of a provider's token.
    pub(super) async fn verify_token(&self, o: &Oidc, jwt: &str, need_expiry: bool) -> Res<Value> {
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
    pub(super) async fn ask_for_tokens(&self, o: &Oidc, meta: &Discovery, form: &[(&str, &str)]) -> Res<Option<TokenReply>> {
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
    pub(super) async fn user_info(&self, url: &str, access: &str) -> Res<Option<Value>> {
        let r = self.net.trusted().get(url).timeout(PATIENCE).bearer_auth(access).send().await.map_err(provider_down)?;
        if r.status().is_client_error() && !later(r.status()) {
            return Ok(None);
        }
        r.error_for_status().map_err(provider_down)?.json().await.map(Some).map_err(provider_down)
    }

    pub(super) fn no_answer(f: Fail, renewed: Option<Tokens>) -> Check {
        f.log();
        Check::Unreachable(renewed)
    }

    pub(super) async fn confirm(&self, o: &Oidc, subjects: &[String], t: &Tokens) -> Check {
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
    pub(super) fn admin_by_group(o: &Oidc, claims: &Value) -> Option<bool> {
        let wanted = o.admin_group.as_ref()?;
        // Some providers leave the list out for somebody who is in no group at all, so a missing
        // list has to count as an empty one. Otherwise the last group could never be taken away.
        let groups = &claims["groups"];
        let has = |g: &str| wanted.split(',').any(|w| w.trim() == g);
        Some(groups.as_array().map_or_else(|| groups.as_str().is_some_and(has), |a| a.iter().filter_map(Value::as_str).any(has)))
    }

    /// Where to send someone who signs out here, so that they are signed out at the provider too.
    pub(super) async fn way_out(&self, t: &Tokens) -> Option<String> {
        let p = self.provider(&*self.oidc()?).await.ok().filter(|_| !t.id.is_empty())?;
        let mut url = url::Url::parse(p.meta.end_session_endpoint.as_deref()?).ok()?;
        url.query_pairs_mut().extend_pairs([("id_token_hint", t.id.as_str()), ("post_logout_redirect_uri", &self.cfg.link("/login"))]);
        Some(url.into())
    }

    pub(super) fn login_cookie(&self) -> &'static str {
        if self.cfg.https() { "__Host-login" } else { "login" }
    }

    /// Where the provider lives, which the browser must be allowed to send people to. That goes for
    /// one that is still being set up as well: trying it out starts with a form here.
    pub fn provider_origin(&self) -> Option<String> {
        url::Url::parse(&self.oidc_entered()?.issuer).ok().map(|u| u.origin().ascii_serialization())
    }

    /// Whether anyone's account from before the provider is still waiting to be connected to it.
    pub(super) async fn unconnected(&self) -> Res<bool> {
        let sql = "SELECT COUNT(*) FROM person p WHERE p.disabled = 0 AND NOT EXISTS (SELECT 1 FROM identity i WHERE i.person = p.id)";
        Ok(self.db.count(sql, &[]).await? > 0)
    }

    /// Ties a provider's account to a person here, making the person if there isn't one yet.
    pub(super) async fn settle(self: &Arc<Self>, who: Newcomer, person: Option<i64>, admin: bool, ticket: Option<&str>) -> Res<Response> {
        let mut tries = 0;
        let id = loop {
            let (id, steps) = self.settling(&who, person, admin, ticket).await?;
            match self.db.batch(&steps).await {
                Ok(_) => break id,
                // Someone else may have taken the same user name a moment ago. Nothing was written, so it can be done over.
                Err(_) if person.is_none() && tries < 2 => tries += 1,
                Err(e) => return Err(e.into()),
            }
        };
        self.record(&who.name, if person.is_some() { "Linked their account to the sign-in provider" } else { "Joined" }).await;
        // An account from before the move only gets one from somebody who came by way of Discord.
        let wanted = person.is_none() || who.discord.is_some();
        if let Some(url) = who.picture.as_deref().and_then(discord_picture).filter(|_| wanted) {
            self.welcome_picture(id, url).await;
        }
        let session = self.start_session(id, &who.sid, &who.tokens).await?;
        go(&who.next, [session, self.set_cookie(self.login_cookie(), "", 0)])
    }

    /// The number of the person an account is tied to, and the statements that do it.
    async fn settling(&self, who: &Newcomer, person: Option<i64>, admin: bool, ticket: Option<&str>) -> Res<(i64, Vec<Stmt>)> {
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
        steps.extend(self.keep_discord(id, who.discord.as_deref(), who.picture.as_deref()));
        Ok((id, steps))
    }

    pub(super) async fn newcomer(&self, headers: &HeaderMap) -> Res<(String, Newcomer)> {
        let gone = || Fail::new(400, "This took too long. Please sign in again.");
        let key = cookie(headers, self.login_cookie()).ok_or_else(gone)?;
        let row =
            self.db.row("SELECT data FROM ticket WHERE hash = ? AND kind = 'newcomer' AND expires > ?", &vals![hash(&key), now()]).await?;
        let who = row.and_then(|r| self.vault.open("newcomer", r.text(0))).and_then(|d| serde_json::from_str(&d).ok());
        who.map(|w| (key, w)).ok_or_else(gone)
    }
}

// ---- What browsers and the provider ask for ----

pub async fn start(State(app): State<Arc<App>>, Query(q): Query<Next>) -> Res<Response> {
    let o = app.must_oidc()?;
    let (cookie, url) = to_provider(&app, &o, q, None, "").await?;
    Ok(([cookie], Redirect::to(url.as_str())).into_response())
}

/// To the provider's page for new people, from where they carry on to an ordinary sign-in.
pub async fn sign_up(State(app): State<Arc<App>>, Query(q): Query<Next>) -> Res<Response> {
    let o = app.must_oidc()?;
    let page = app.sign_up_url().ok_or_else(|| Fail::missing("sign-up page"))?;
    let page = url::Url::parse(&page).map_err(provider_down)?;
    let (cookie, url) = to_provider(&app, &o, q, None, "").await?;
    Ok(([cookie], Redirect::to(by_way_of(page, &url).as_str())).into_response())
}

/// A sign-up page that is told which sign-in to go on to. Authentik wants to know both that
/// request, as if it had come in on this page, and where to go when it's done.
fn by_way_of(mut page: url::Url, sign_in: &url::Url) -> url::Url {
    let next = if page.origin() == sign_in.origin() { &sign_in[url::Position::BeforePath..] } else { sign_in.as_str() };
    page.query_pairs_mut().extend_pairs(sign_in.query_pairs()).append_pair("next", next);
    page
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
    let (cookie, url) = to_provider(&app, &o, next, Some(p.user.id), "").await?;
    Ok(([cookie], Redirect::to(url.as_str())).into_response())
}

/// Starts a sign-in: what to keep in the browser meanwhile, and the address to go to.
async fn to_provider(app: &App, o: &Oidc, q: Next, trial: Option<i64>, mark: &str) -> Res<(Cookie, url::Url)> {
    let p = app.provider(o).await?;
    let login = PendingLogin {
        state: format!("{mark}{}", token()),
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
    Ok((app.set_cookie(app.login_cookie(), &sealed, LOGIN_KEPT), url))
}

#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

pub(super) fn go(next: &str, cookies: impl IntoIterator<Item = Cookie>) -> Res<Response> {
    let mut r = Redirect::to(safe_next(next)).into_response();
    for (k, v) in cookies {
        r.headers_mut().append(k, v.parse().map_err(login_failed)?);
    }
    Ok(r)
}

/// Signs someone in afresh who comes back with nothing that fits, such as after a long time at the
/// provider or with a second tab open. What they came back with is never used.
async fn start_again(app: &App, before: Option<PendingLogin>, state: &str) -> Res<Response> {
    // Without cookies it would never fit, and a trial is for the administrator to repeat.
    if state.starts_with(AGAIN) || before.as_ref().is_some_and(|l| l.trial.is_some()) {
        return Err(login_failed("no sign-in in progress that this belongs to"));
    }
    let q = before.map_or_else(|| Next { next: String::new(), ticket: String::new() }, |l| Next { next: l.next, ticket: l.ticket });
    let (cookie, url) = to_provider(app, &*app.must_oidc()?, q, None, AGAIN).await?;
    Ok(([cookie], Redirect::to(url.as_str())).into_response())
}

pub async fn callback(State(app): State<Arc<App>>, Query(q): Query<Callback>, headers: HeaderMap) -> Res<Response> {
    let state = q.state.as_deref().unwrap_or_default();
    let kept: Option<PendingLogin> =
        cookie(&headers, app.login_cookie()).and_then(|c| app.vault.open("login", &c)).and_then(|c| serde_json::from_str(&c).ok());
    let login = match kept {
        Some(l) if l.expires > now() && same(&l.state, state) => l,
        other => return start_again(&app, other, state).await,
    };
    if q.error.as_deref() == Some("access_denied") {
        return Err(Fail::new(
            403,
            "Your sign-in provider didn't let you in. If you don't have an account yet, you may need an invitation.",
        ));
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
        discord: claims["discord_username"].as_str().map(|d| tidy(d, 100)).filter(|d| !d.is_empty()),
        picture: claims["picture"].as_str().filter(|p| p.len() <= 191 && discord_picture(p).is_some()).map(String::from),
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
        // Their name and picture here stay as they are, whatever they're called there by now.
        changes.extend(app.keep_discord(r.int(0), who.discord.as_deref(), who.picture.as_deref()));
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
    fn signing_up_leads_on_to_the_same_sign_in() {
        let sign_in = url::Url::parse("https://login.test/o/authorize/?client_id=a&scope=openid+email&state=s").unwrap();
        let to = |page: &str| by_way_of(url::Url::parse(page).unwrap(), &sign_in).to_string();
        assert_eq!(
            to("https://login.test/if/flow/join/"),
            "https://login.test/if/flow/join/?client_id=a&scope=openid+email&state=s&next=%2Fo%2Fauthorize%2F%3Fclient_id%3Da%26scope%3Dopenid%2Bemail%26state%3Ds"
        );
        // Elsewhere, only the full address leads back.
        assert!(to("https://club.test/join?x=1").starts_with("https://club.test/join?x=1&client_id=a&"));
        assert!(to("https://club.test/join").contains("&next=https%3A%2F%2Flogin.test%2Fo%2Fauthorize%2F%3F"));
    }
}
