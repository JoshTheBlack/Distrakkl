//! Linking a person's own Trakt and Simkl accounts, and keeping those logins working.
//!
//! Links are only ever used to read. Nothing here or in `history` changes anything at a service.

use crate::{
    App,
    auth::User,
    crypto::{pkce_challenge, same, token},
    error::{Fail, Res},
    ids::now,
    sources::s,
};
use distrakkl_store::{Stmt, vals};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;

const LINKING: i64 = 15 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Trakt,
    Simkl,
}

impl Service {
    pub const ALL: [Service; 2] = [Service::Trakt, Service::Simkl];

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|x| x.name() == s)
    }

    /// As it is stored.
    pub fn name(self) -> &'static str {
        match self {
            Service::Trakt => "trakt",
            Service::Simkl => "simkl",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Service::Trakt => "Trakt",
            Service::Simkl => "Simkl",
        }
    }

    fn token_url(self) -> &'static str {
        match self {
            Service::Trakt => "https://api.trakt.tv/oauth/token",
            Service::Simkl => "https://api.simkl.com/oauth2/token",
        }
    }

    fn revoke_url(self) -> &'static str {
        match self {
            Service::Trakt => "https://api.trakt.tv/oauth/revoke",
            Service::Simkl => "https://api.simkl.com/oauth2/revoke",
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
    /// The service refused the login, so the account has to be linked again.
    pub broken: bool,
    /// When your history was last read, or 0 if it hasn't been yet.
    pub read: i64,
    /// Episodes and films read from there.
    pub plays: i64,
}

/// What comes back with the browser, and what has to match when it does.
#[derive(Serialize, Deserialize)]
struct Pending {
    person: i64,
    service: Service,
    state: String,
    verifier: String,
    expires: i64,
}

#[derive(Serialize, Deserialize)]
struct Tokens {
    access: String,
    refresh: String,
}

fn purpose(person: i64, service: Service) -> String {
    format!("link/{person}/{}", service.name())
}

impl App {
    fn client(&self, service: Service) -> Res<(String, String)> {
        let get = |what: &str| self.setting(&format!("{}_client_{what}", service.name()));
        match (get("id"), get("secret")) {
            (Some(id), Some(secret)) => Ok((id, secret)),
            _ => Err(Fail::new(424, format!("{} isn't set up here. An administrator can do that.", service.label()))),
        }
    }

    fn callback(&self, service: Service) -> String {
        self.cfg.link(&format!("/auth/{}/callback", service.name()))
    }

    pub async fn links(&self, person: i64) -> Res<Vec<Link>> {
        let rows = self.db.rows("SELECT service, name, secret, synced FROM link WHERE person = ?", &vals![person]).await?;
        let counts = self.db.rows("SELECT service, COUNT(*) FROM play WHERE person = ? GROUP BY service", &vals![person]).await?;
        Ok(Service::ALL
            .into_iter()
            .map(|service| {
                let r = rows.iter().find(|r| r.text(0) == service.name());
                Link {
                    service,
                    offered: self.client(service).is_ok(),
                    linked: r.is_some(),
                    name: r.map_or(String::new(), |r| r.text(1).into()),
                    broken: r.is_some_and(|r| r.text(2).is_empty()),
                    read: r.map_or(0, |r| r.int(3)),
                    plays: counts.iter().find(|c| c.text(0) == service.name()).map_or(0, |c| c.int(1)),
                }
            })
            .filter(|l| l.offered || l.linked || l.plays > 0)
            .collect())
    }

    /// Where to send someone to allow the link, and what to keep in their browser meanwhile.
    pub fn start_link(&self, u: &User, service: Service) -> Res<(String, String)> {
        let (id, _) = self.client(service)?;
        let p = Pending { person: u.id, service, state: token(), verifier: token(), expires: now() + LINKING };
        let base = match service {
            Service::Trakt => "https://trakt.tv/oauth/authorize",
            Service::Simkl => "https://simkl.com/oauth2/authorize",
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
                ("scope", "media:read"),
                ("code_challenge", &pkce_challenge(&p.verifier)),
                ("code_challenge_method", "S256"),
            ]);
        }
        Ok((url.into(), self.vault.seal("linking", &serde_json::to_string(&p).unwrap_or_default())))
    }

    /// Finishes linking after the service sends the browser back.
    pub async fn finish_link(&self, u: &User, service: Service, sealed: &str, state: &str, code: &str) -> Res<()> {
        let p: Option<Pending> = self.vault.open("linking", sealed).and_then(|t| serde_json::from_str(&t).ok());
        let p = p.filter(|p| p.person == u.id && p.service == service && p.expires > now() && same(&p.state, state));
        let Some(p) = p else { return Err(Fail::bad("That took too long, or was started somewhere else. Try linking again.")) };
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
        let secret = self.seal_tokens(u.id, service, &t.0);
        let columns = ["person", "service", "remote", "name", "secret", "expires", "progress", "synced"];
        let sql = self.db.dialect().upsert("link", &["person", "service"], &columns, 1);
        self.db.run(Stmt::new(sql, vals![u.id, service.name(), remote, name, secret, t.1, "{}", 0])).await?;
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
        if status.is_client_error() && status != 429 {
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

    /// Someone's account number and name at a service. The number never changes hands; names can.
    async fn account(&self, service: Service, access: &str) -> Res<(String, String)> {
        let v: Value = match service {
            Service::Trakt => {
                let r = self.trakt("users/settings", &[], Some(access)).await?;
                crate::sources::json(r, "Trakt").await?
            }
            Service::Simkl => self.simkl("users/settings", &[], access).await?,
        };
        let u = &v["user"];
        let (id, name) = match service {
            Service::Trakt => (s(&u["ids"]["uuid"]), s(&u["username"])),
            Service::Simkl => (s(&v["account"]["id"]), s(&u["name"])),
        };
        if id.is_empty() {
            return Err(Fail::new(502, format!("{} didn't say whose account that is. Try again.", service.label())));
        }
        Ok((id, name))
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
        let Some(t) = t else { return Err(Fail::new(424, format!("Link your {} account again.", service.label()))) };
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

    async fn revoke(&self, service: Service, access: &str) {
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
        let mut steps = vec![Stmt::new("DELETE FROM link WHERE person = ? AND service = ?", vals![u.id, service.name()])];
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
