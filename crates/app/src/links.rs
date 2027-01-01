//! Linking a person's own Trakt, Simkl and TMDB accounts, and keeping those logins working.
//!
//! Links are used to read what people watched. Only `watchlist` changes anything at a service, and
//! only for those who ask for it. TMDB keeps no history, so a watchlist is all it is linked for.

use crate::{
    App,
    auth::User,
    crypto::{pkce_challenge, same, token},
    error::{Fail, Res},
    ids::now,
    net, pictures,
    sources::s,
};
use distrakkl_store::{Stmt, vals};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

const LINKING: i64 = 15 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Trakt,
    Simkl,
    Tmdb,
}

impl Service {
    pub const ALL: [Service; 3] = [Service::Trakt, Service::Simkl, Service::Tmdb];

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|x| x.name() == s)
    }

    /// As it is stored.
    pub fn name(self) -> &'static str {
        match self {
            Service::Trakt => "trakt",
            Service::Simkl => "simkl",
            Service::Tmdb => "tmdb",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Service::Trakt => "Trakt",
            Service::Simkl => "Simkl",
            Service::Tmdb => "TMDB",
        }
    }

    fn token_url(self) -> &'static str {
        match self {
            Service::Trakt => "https://api.trakt.tv/oauth/token",
            Service::Simkl => "https://api.simkl.com/oauth2/token",
            Service::Tmdb => "https://api.themoviedb.org/4/auth/access_token",
        }
    }

    fn revoke_url(self) -> &'static str {
        match self {
            Service::Trakt => "https://api.trakt.tv/oauth/revoke",
            Service::Simkl => "https://api.simkl.com/oauth2/revoke",
            Service::Tmdb => "https://api.themoviedb.org/4/auth/access_token",
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Link {
    pub service: Service,
    /// Whether an administrator has set this service up.
    pub offered: bool,
    pub linked: bool,
    /// The account's name there.
    pub name: String,
    /// There is no login that works any more, so the account has to be linked again.
    pub broken: bool,
    /// When your history was last read, or 0 if it hasn't been yet.
    pub read: i64,
    /// Episodes and films read from there.
    pub plays: i64,
    /// Whether what you mark as watching is put on your watchlist there.
    pub watchlist: bool,
    /// Titles still to be put on it.
    pub waiting: i64,
    /// Its history is being read right now.
    pub busy: bool,
    /// How far that is, or what came of the last time since the app started.
    pub reading: Option<String>,
}

/// What comes back with the browser, and what has to match when it does.
#[derive(Serialize, Deserialize)]
struct Pending {
    person: i64,
    service: Service,
    state: String,
    /// What only this browser and the service know: a secret of ours, or TMDB's request.
    verifier: String,
    expires: i64,
    /// Whether they are also switching on their watchlist.
    lists: bool,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    access: String,
    refresh: String,
}

fn purpose(person: i64, service: Service) -> String {
    format!("link/{person}/{}", service.name())
}

/// The address of a picture, if the service keeps it itself. Either may name any address at all,
/// such as at whoever someone signed up with, and those aren't fetched.
fn own_picture(service: Service, address: &str) -> Option<url::Url> {
    let host = if service == Service::Trakt { "media.trakt.tv" } else { "simkl.in" };
    let url = url::Url::parse(address).ok()?;
    (url.scheme() == "https" && url.host_str() == Some(host) && url.port().is_none()).then_some(url)
}

impl App {
    fn client(&self, service: Service) -> Res<(String, String)> {
        let get = |what: &str| self.setting(&format!("{}_client_{what}", service.name()));
        match (get("id"), get("secret")) {
            (Some(id), Some(secret)) => Ok((id, secret)),
            _ => Err(Fail::new(424, format!("{} isn't set up here. An administrator can do that.", service.label()))),
        }
    }

    /// The address to register with a service, for sending people back after they allowed the link.
    pub fn callback(&self, service: Service) -> String {
        self.cfg.way_back(&format!("/auth/{}/callback", service.name()))
    }

    /// TMDB's long kind of key, the only one that can link people's accounts.
    fn tmdb_token(&self) -> Option<String> {
        self.setting("tmdb_api_key").filter(|k| k.len() > 60)
    }

    fn offers(&self, service: Service) -> bool {
        if service == Service::Tmdb { self.tmdb_token().is_some() } else { self.client(service).is_ok() }
    }

    pub async fn links(&self, person: i64) -> Res<Vec<Link>> {
        let sql = "SELECT l.service, l.name, l.secret, l.synced, l.lists, (SELECT COUNT(*) FROM (SELECT person, title FROM tracked WHERE state <> 'dismissed' UNION SELECT person, title FROM to_watch UNION SELECT person, title FROM backlog) w WHERE w.person = l.person AND NOT EXISTS (SELECT 1 FROM listed x WHERE x.person = l.person AND x.service = l.service AND x.title = w.title)) FROM link l WHERE l.person = ?";
        let rows = self.db.rows(sql, &vals![person]).await?;
        let counts = self.db.rows("SELECT service, COUNT(*) FROM play WHERE person = ? GROUP BY service", &vals![person]).await?;
        let reading = self.reading.lock().unwrap_or_else(|e| e.into_inner());
        Ok(Service::ALL
            .into_iter()
            .map(|service| {
                let r = rows.iter().find(|r| r.text(0) == service.name());
                let read = reading.get(&(person, service)).filter(|_| r.is_some()).cloned();
                Link {
                    service,
                    offered: self.offers(service),
                    linked: r.is_some(),
                    name: r.map_or(String::new(), |r| r.text(1).into()),
                    broken: r.is_some_and(|r| self.vault.open(&purpose(person, service), r.text(2)).is_none()),
                    read: r.map_or(0, |r| r.int(3)),
                    plays: counts.iter().find(|c| c.text(0) == service.name()).map_or(0, |c| c.int(1)),
                    watchlist: r.is_some_and(|r| r.flag(4)),
                    waiting: r.filter(|r| r.flag(4)).map_or(0, |r| r.int(5)),
                    busy: read.as_ref().is_some_and(|r| r.busy),
                    reading: read.map(|r| r.says),
                }
            })
            .filter(|l| l.offered || l.linked || l.plays > 0)
            .collect())
    }

    /// Where to send someone to allow the link, and what to keep in their browser meanwhile.
    pub async fn start_link(&self, u: &User, service: Service, lists: bool) -> Res<(String, String)> {
        let mut p = Pending { person: u.id, service, state: token(), verifier: token(), expires: now() + LINKING, lists };
        let seal = |p: &Pending| self.vault.seal("linking", &serde_json::to_string(p).unwrap_or_default());
        if service == Service::Tmdb {
            // TMDB hands back nothing of its own, so what proves the way back goes in the address.
            let back = format!("{}?state={}", self.callback(service), p.state);
            let v = self.tmdb_v(Method::POST, "4/auth/request_token", None, &json!({"redirect_to": back})).await?;
            p.verifier = s(&v["request_token"]);
            if p.verifier.is_empty() {
                return Err(Fail::new(502, "TMDB isn't answering properly. Try again later."));
            }
            p.lists = true;
            return Ok((format!("https://www.themoviedb.org/auth/access?request_token={}", crate::auth::encode(&p.verifier)), seal(&p)));
        }
        let (id, _) = self.client(service)?;
        let base = match service {
            Service::Trakt => "https://trakt.tv/oauth/authorize",
            _ => "https://simkl.com/oauth2/authorize",
        };
        let mut url = url::Url::parse(base).map_err(|e| Fail::new(500, "That service can't be reached.").detail(e))?;
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", &id),
            ("redirect_uri", &self.callback(service)),
            ("state", &p.state),
        ]);
        if service == Service::Simkl {
            url.query_pairs_mut().extend_pairs([
                ("scope", if lists { "media:read media:write" } else { "media:read" }),
                ("code_challenge", &pkce_challenge(&p.verifier)),
                ("code_challenge_method", "S256"),
            ]);
        }
        Ok((url.into(), seal(&p)))
    }

    /// Finishes linking after the service sends the browser back.
    pub async fn finish_link(&self, u: &User, service: Service, sealed: &str, state: &str, code: &str) -> Res<()> {
        let p: Option<Pending> = self.vault.open("linking", sealed).and_then(|t| serde_json::from_str(&t).ok());
        let p = p.filter(|p| p.person == u.id && p.service == service && p.expires > now() && same(&p.state, state));
        let Some(p) = p else { return Err(Fail::bad("That took too long, or was started somewhere else. Try linking again.")) };
        if service == Service::Tmdb {
            let v = self.tmdb_v(Method::POST, "4/auth/access_token", None, &json!({"request_token": p.verifier})).await?;
            let (access, remote) = (s(&v["access_token"]), s(&v["account_id"]));
            if access.is_empty() || remote.is_empty() || !remote.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err(Fail::bad("TMDB says you didn't allow it, so nothing was linked."));
            }
            let me = self.tmdb_v(Method::GET, "3/account", Some(&access), &Value::Null).await?;
            // It works until it is taken back.
            let t = (Tokens { access, refresh: String::new() }, i64::MAX / 2);
            return self.keep_link(u, service, t, remote, s(&me["username"]), true).await;
        }
        let mut form = json!({"grant_type": "authorization_code", "code": code, "redirect_uri": self.callback(service)});
        if service == Service::Simkl {
            form["code_verifier"] = p.verifier.into();
        }
        let t = self.tokens(service, form).await?;
        let (remote, name) = match self.account(service, &t.0.access).await {
            Ok(a) => a,
            Err(f) => {
                self.revoke(service, &t.0.access).await;
                return Err(f);
            }
        };
        self.keep_link(u, service, t, remote, name, p.lists).await
    }

    async fn keep_link(&self, u: &User, service: Service, t: (Tokens, i64), remote: String, name: String, lists: bool) -> Res<()> {
        let secret = self.seal_tokens(u.id, service, &t.0);
        let columns = ["person", "service", "remote", "name", "secret", "expires", "progress", "synced", "lists"];
        let sql = self.db.dialect().upsert("link", &["person", "service"], &columns, 1);
        self.db.run(Stmt::new(sql, vals![u.id, service.name(), remote, name, secret, t.1, "{}", 0, lists])).await?;
        if lists {
            self.run_soon("Watchlists").await?;
        }
        self.record(&u.name, &format!("linked {}", service.label())).await;
        Ok(())
    }

    fn seal_tokens(&self, person: i64, service: Service, t: &Tokens) -> String {
        self.vault.seal(&purpose(person, service), &serde_json::to_string(t).unwrap_or_default())
    }

    /// Asks a service for a login, with what proves the right to one. Returns it and when it ends.
    async fn tokens(&self, service: Service, mut form: Value) -> Res<(Tokens, i64)> {
        let (id, secret) = self.client(service)?;
        form["client_id"] = id.into();
        form["client_secret"] = secret.into();
        let r = self.net.trusted().post(service.token_url());
        let r = if service == Service::Trakt { r.json(&form) } else { r.form(&form) };
        let r = r
            .send()
            .await
            .map_err(|e| Fail::new(502, format!("{} isn't answering. Try again later.", service.label())).detail(e.without_url()))?;
        let status = r.status();
        if status.is_client_error() && status != 429 && status != 408 {
            // Then it's the app that was refused, not the person, whose login still counts.
            if r.json::<Value>().await.is_ok_and(|v| v["error"] == "invalid_client") {
                let why = format!("{} doesn't accept the app's own key any more. An administrator has to look at it.", service.label());
                return Err(Fail::new(502, why).detail(status));
            }
            return Err(Fail::new(424, format!("{} no longer accepts this login. Link the account again.", service.label())).detail(status));
        }
        let v: Value = crate::sources::json(r, service.label()).await?;
        let (access, refresh) = (s(&v["access_token"]), s(&v["refresh_token"]));
        if access.is_empty() {
            return Err(Fail::new(502, format!("{} isn't answering properly. Try again later.", service.label())).detail(status));
        }
        // A login that doesn't say when it ends is tried until it is refused.
        let expires = v["expires_in"].as_i64().map_or(i64::MAX / 2, |n| now() + n);
        Ok((Tokens { access, refresh }, expires))
    }

    /// What Trakt or Simkl says about the account a login is for.
    async fn about_account(&self, service: Service, access: &str) -> Res<Value> {
        match service {
            Service::Trakt => crate::sources::json(self.trakt("users/settings", &[], Some(access)).await?, "Trakt").await,
            _ => self.simkl("users/settings", &[], access).await,
        }
    }

    /// Someone's account number and name at a service. The number never changes hands; names can.
    async fn account(&self, service: Service, access: &str) -> Res<(String, String)> {
        let v = self.about_account(service, access).await?;
        let u = &v["user"];
        let (id, name) = match service {
            Service::Trakt => (s(&u["ids"]["uuid"]), s(&u["username"])),
            _ => (s(&v["account"]["id"]), s(&u["name"])),
        };
        if id.is_empty() {
            return Err(Fail::new(502, format!("{} didn't say whose account that is. Try again.", service.label())));
        }
        Ok((id, name))
    }

    /// Someone's picture at a service they've linked, as it is there now.
    async fn picture_at(&self, u: &User, service: Service) -> Res<Vec<u8>> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("Linked accounts aren't used on a rehearsal copy."));
        }
        if service == Service::Tmdb {
            return Err(Fail::bad("TMDB doesn't share pictures."));
        }
        let mut v = self.about_account(service, &self.login_for(u.id, service).await?).await;
        if v.as_ref().is_err_and(|f| f.status == 424) && self.doubt_login(u.id, service).await {
            v = self.about_account(service, &self.login_for(u.id, service).await?).await;
        }
        let v = v?;
        let at = if service == Service::Trakt { &v["user"]["images"]["avatar"]["full"] } else { &v["user"]["avatar"] };
        let none = || Fail::bad(format!("{} has no picture of yours that can be used here. You can upload one instead.", service.label()));
        let url = own_picture(service, &s(at)).ok_or_else(none)?;
        let r = self.net.trusted().get(url).send().await.and_then(|r| r.error_for_status());
        let r = r.map_err(|e| none().detail(e.without_url()))?;
        net::read(r, pictures::MOST).await.map_err(|e| none().detail(e))
    }

    /// What `picture_from` would take over, to look at first.
    pub async fn preview_from(&self, u: &User, service: Service) -> Res<Vec<u8>> {
        self.draw_picture(self.picture_at(u, service).await?).await
    }

    /// Takes over someone's picture from a service they've linked.
    pub async fn picture_from(&self, u: &User, service: Service) -> Res<()> {
        self.set_picture(u, self.picture_at(u, service).await?).await
    }

    /// Has a login renewed at its next use, after the service refused it. Services end one before
    /// its time now and then, such as when another app renewed it, and renewing says for certain
    /// whether it still counts. False if that was done already.
    pub async fn doubt_login(&self, person: i64, service: Service) -> bool {
        let sql = "UPDATE link SET expires = 0 WHERE person = ? AND service = ? AND secret <> '' AND expires > 0";
        self.db.run(Stmt::new(sql, vals![person, service.name()])).await.is_ok_and(|n| n > 0)
    }

    /// A login that works right now, renewed first if it is about to end.
    pub async fn login_for(&self, person: i64, service: Service) -> Res<String> {
        // One at a time: a service may accept each renewal only once, and renewing twice at the
        // same moment would lose the login.
        let _turn = self.renewing.lock().await;
        let sql = "SELECT secret, expires FROM link WHERE person = ? AND service = ?";
        let r = self.db.row(sql, &vals![person, service.name()]).await?.ok_or_else(|| Fail::bad("That account isn't linked."))?;
        let old = r.text(0);
        let t: Option<Tokens> = self.vault.open(&purpose(person, service), old).and_then(|t| serde_json::from_str(&t).ok());
        let Some(t) = t else {
            let why = format!("{} no longer accepts this login. Link it again under Your account, Connections.", service.label());
            return Err(Fail::new(424, why));
        };
        if r.int(1) > now() + 300 {
            return Ok(t.access);
        }
        let renewed = self
            .tokens(service, json!({"grant_type": "refresh_token", "refresh_token": t.refresh, "redirect_uri": self.callback(service)}))
            .await;
        match renewed {
            Ok((new, expires)) => {
                let new = Tokens { refresh: if new.refresh.is_empty() { t.refresh } else { new.refresh }, ..new };
                let sql = "UPDATE link SET secret = ?, expires = ? WHERE person = ? AND service = ? AND secret = ?";
                self.db.run(Stmt::new(sql, vals![self.seal_tokens(person, service, &new), expires, person, service.name(), old])).await?;
                Ok(new.access)
            }
            Err(f) => {
                if f.status == 424 {
                    // Kept as a link without a login, so that the person is told what happened.
                    let sql = "UPDATE link SET secret = '' WHERE person = ? AND service = ? AND secret = ?";
                    self.db.run(Stmt::new(sql, vals![person, service.name(), old])).await?;
                }
                Err(f)
            }
        }
    }

    /// A request about someone's TMDB account: with their login, or with the app's own key while
    /// there is none yet.
    pub async fn tmdb_v(&self, method: Method, path: &str, login: Option<&str>, body: &Value) -> Res<Value> {
        let own = self
            .tmdb_token()
            .ok_or_else(|| Fail::new(424, "An administrator has to enter TMDB's long key, the \"API Read Access Token\", first."))?;
        let r = crate::sources::ask(&self.paces.tmdb, "TMDB", || {
            let r =
                self.net.trusted().request(method.clone(), format!("https://api.themoviedb.org/{path}")).bearer_auth(login.unwrap_or(&own));
            if body.is_null() { r } else { r.json(body) }
        })
        .await?;
        crate::sources::json(r, "TMDB").await
    }

    async fn revoke(&self, service: Service, access: &str) {
        if service == Service::Tmdb {
            if let Err(f) = self.tmdb_v(Method::DELETE, "4/auth/access_token", None, &json!({"access_token": access})).await {
                f.log();
            }
            return;
        }
        let Ok((id, secret)) = self.client(service) else { return };
        let form = json!({"token": access, "client_id": id, "client_secret": secret});
        let r = self.net.trusted().post(service.revoke_url());
        let r = if service == Service::Trakt { r.json(&form) } else { r.form(&form) };
        if let Err(e) = r.send().await {
            tracing::warn!("{} couldn't be told that a link ended: {}", service.label(), e.without_url());
        }
    }

    /// Ends a link. What was read from there stays unless `forget` is set.
    pub async fn unlink(&self, u: &User, service: Service, forget: bool) -> Res<()> {
        let secret = self.db.row("SELECT secret FROM link WHERE person = ? AND service = ?", &vals![u.id, service.name()]).await?;
        let mut steps = vec![
            Stmt::new("DELETE FROM link WHERE person = ? AND service = ?", vals![u.id, service.name()]),
            // What was put on the watchlist stays there, and is theirs from now on.
            Stmt::new("DELETE FROM listed WHERE person = ? AND service = ?", vals![u.id, service.name()]),
        ];
        if forget {
            steps.push(Stmt::new("DELETE FROM play WHERE person = ? AND service = ?", vals![u.id, service.name()]));
        }
        self.db.batch(&steps).await?;
        let open =
            secret.and_then(|r| self.vault.open(&purpose(u.id, service), r.text(0))).and_then(|t| serde_json::from_str::<Tokens>(&t).ok());
        if let (Some(t), false) = (open, self.cfg.rehearsal) {
            self.revoke(service, &t.access).await;
        }
        self.record(&u.name, &format!("unlinked {}", service.label())).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_only_fetched_from_the_service_itself() {
        assert!(own_picture(Service::Trakt, "https://media.trakt.tv/a.png").is_some());
        assert!(own_picture(Service::Simkl, "https://simkl.in/avatars/1.jpg").is_some());
        for bad in [
            "http://media.trakt.tv/a.png",
            "https://media.trakt.tv@evil.test/a.png",
            "https://media.trakt.tv:8443/a",
            "https://simkl.in/a",
            "",
        ] {
            assert!(own_picture(Service::Trakt, bad).is_none(), "{bad}");
        }
    }
}
