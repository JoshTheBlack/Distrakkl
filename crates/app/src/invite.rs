//! Invitations that let a new person create their account at the sign-in provider.
//!
//! OpenID Connect has no standard for this, so each provider needs its own calls. Everything else
//! in the app only knows how to create and cancel an invitation.

use crate::{
    App,
    auth::User,
    crypto,
    error::{Fail, Res},
    ids::now,
    mail::{About, Mail, UNEXPECTED},
    mail_page::{Page, Part},
};
use distrakkl_store::{Stmt, vals};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Provider {
    Authentik,
    PocketId,
}

impl Provider {
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "authentik" => Some(Self::Authentik),
            "pocket-id" | "pocketid" | "pocket_id" => Some(Self::PocketId),
            _ => None,
        }
    }

    /// As the settings write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Authentik => "authentik",
            Self::PocketId => "pocket-id",
        }
    }
}

#[derive(Clone)]
pub struct Settings {
    pub provider: Provider,
    pub url: Url,
    pub token: String,
    pub days: i64,
    /// Authentik: the enrollment flow's name in web addresses, and its ID.
    pub flow: String,
    pub flow_id: String,
    /// Pocket ID: the groups a new account joins.
    pub groups: Vec<String>,
}

#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct Invited {
    pub id: String,
    pub link: String,
    pub expires: i64,
    /// Whether it was also emailed to them.
    pub emailed: bool,
    /// Something the administrator should know, although the invitation itself works.
    pub warning: Option<String>,
}

/// Someone who was invited and hasn't signed in yet.
#[derive(serde::Serialize, utoipa::ToSchema)]
pub struct Pending {
    pub id: String,
    pub email: String,
    pub expires: i64,
    pub expired: bool,
    /// When it was last emailed, if it was.
    pub emailed: Option<Emailed>,
}

#[derive(Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct Emailed {
    pub at: i64,
    pub by: Via,
}

/// Who sent an email.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Via {
    /// This app, through its mail server.
    App,
    /// The sign-in provider.
    Provider,
}

/// How long something still works, as people would say it.
fn left(seconds: i64) -> String {
    let (n, unit) = if seconds >= 129_600 { ((seconds + 43_200) / 86_400, "days") } else { ((seconds + 1_800) / 3_600, "hours") };
    if n <= 1 { "an hour".into() } else { format!("{n} {unit}") }
}

/// What is kept about an invitation, sealed, because it holds the link.
#[derive(Serialize, Deserialize)]
struct Kept {
    email: String,
    expires: i64,
    made: Made,
    #[serde(default)]
    emailed: Option<Emailed>,
}

/// One that ran out stays on the list for a while, so that it can be sent again.
const KEEP_EXPIRED: i64 = 30 * 86400;

/// Where an address's invitation is kept. There is one for each at most.
fn place(email: &str) -> String {
    crypto::hash(&format!("invite:{}", email.trim().to_lowercase()))
}

/// Takes someone off the list of those who were invited.
pub fn arrived(email: &str) -> Stmt {
    Stmt::new("DELETE FROM ticket WHERE hash = ? AND kind = 'invite'", vals![place(email)])
}

/// What the provider needs to cancel an invitation, and the part of the link only the guest should see.
#[derive(Serialize, Deserialize)]
struct Made {
    id: String,
    secret: String,
}

impl Settings {
    fn link(&self, secret: &str) -> String {
        let base = self.url.as_str().trim_end_matches('/');
        match self.provider {
            Provider::Authentik => format!("{base}/if/flow/{}/?itoken={secret}", self.flow),
            Provider::PocketId => format!("{base}/st/{secret}"),
        }
    }

    /// Path and body that create an invitation.
    fn create(&self, email: &str, expires: i64) -> (&'static str, Value) {
        match self.provider {
            Provider::Authentik => (
                "api/v3/stages/invitation/invitations/",
                json!({
                    // The name shows up in Authentik's lists, so it doesn't carry the address.
                    "name": format!("distrakkl-{}", &crypto::token()[..12]),
                    "flow": self.flow_id,
                    "single_use": true,
                    "expires": jiff::Timestamp::from_second(expires).map(|t| t.to_string()).unwrap_or_default(),
                    "fixed_data": {"email": email, "username": email},
                }),
            ),
            Provider::PocketId => {
                ("api/signup-tokens", json!({"ttl": format!("{}h", self.days * 24), "usageLimit": 1, "userGroupIds": self.groups}))
            }
        }
    }

    fn read(&self, v: &Value) -> Option<Made> {
        let safe = |v: &Value| {
            v.as_str()
                .map(String::from)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
                .filter(|t| !t.is_empty() && t.len() <= 200 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        };
        match self.provider {
            Provider::Authentik => safe(&v["pk"]).map(|id| Made { secret: id.clone(), id }),
            Provider::PocketId => Some(Made { id: safe(&v["id"])?, secret: safe(&v["token"])? }),
        }
    }
}

impl App {
    /// How to invite people at the provider, while there is one.
    pub fn invites(&self) -> Option<Settings> {
        self.invites_entered().filter(|_| self.oidc().is_some())
    }

    /// What is filled in, whether or not a provider is in use. What the server was started with
    /// goes before what is entered in the app.
    fn invites_entered(&self) -> Option<Settings> {
        if let Some(i) = &self.cfg.invites {
            return Some(i.clone());
        }
        let provider = Provider::parse(&self.setting("invite_provider")?)?;
        let need = |name: &str, by: Provider| if provider == by { self.setting(name) } else { Some(String::new()) };
        Some(Settings {
            provider,
            url: Url::parse(&self.setting("invite_url")?).ok()?,
            token: self.setting("invite_token")?,
            days: self.setting("invite_days").and_then(|d| d.parse().ok()).unwrap_or(3),
            flow: need("invite_flow", Provider::Authentik)?,
            flow_id: need("invite_flow_id", Provider::Authentik)?,
            // Pocket ID silently ignores groups it doesn't know, but a new account in none is of no use.
            groups: crate::settings::words(&need("invite_groups", Provider::PocketId)?),
        })
    }

    /// Where someone looks after their account at the sign-in provider. None for whoever has none
    /// there, and when nobody knows the address.
    pub async fn account_page(&self, u: &User) -> Res<Option<String>> {
        let Some(o) = self.oidc() else { return Ok(None) };
        let known = || {
            let i = self.invites_entered().filter(|i| i.provider == Provider::Authentik)?;
            crate::config::page(&format!("{}/if/user/", i.url.as_str().trim_end_matches('/')))
        };
        let Some(page) = self.cfg.account_url.clone().or_else(|| self.setting("account_url")).or_else(known) else { return Ok(None) };
        let mine = self.db.rows("SELECT issuer FROM identity WHERE person = ?", &vals![u.id]).await?;
        let same = |issuer: &str| issuer.trim_end_matches('/') == o.issuer.trim_end_matches('/');
        Ok(mine.iter().any(|r| same(r.text(0))).then_some(page))
    }

    /// Makes an invitation at the provider and cancels it again.
    pub async fn test_invites(&self) -> Option<Res<String>> {
        let i = self.invites_entered()?;
        let try_it = async {
            let (path, body) = i.create("nobody@example.com", now() + 3600);
            let made = self.invite_call(&i, Method::POST, path, Some(body)).await?;
            let made = i.read(&made).ok_or_else(|| Fail::new(502, "The sign-in provider's answer couldn't be read."))?;
            self.delete_remote(&i, &made.id).await?;
            Ok("Made an invitation and cancelled it again. To be sure of the rest, invite an address of your own.".to_string())
        };
        Some(try_it.await)
    }

    async fn invite_call(&self, i: &Settings, method: Method, path: &str, body: Option<Value>) -> Res<Value> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("This is a rehearsal copy, so it leaves invitations alone."));
        }
        if self.cfg.https() && i.url.scheme() != "https" {
            // Anyone on the way could read the key otherwise.
            return Err(Fail::bad("The provider's address has to start with https://."));
        }
        let mut r = self.net.trusted().request(method, format!("{}/{path}", i.url.as_str().trim_end_matches('/')));
        r = match i.provider {
            Provider::Authentik => r.bearer_auth(&i.token),
            Provider::PocketId => r.header("X-API-Key", &i.token),
        };
        if let Some(b) = body {
            r = r.json(&b);
        }
        let r = r.send().await.map_err(|e| Fail::new(502, "The sign-in provider isn't answering.").detail(e.without_url()))?;
        let status = r.status().as_u16();
        if (200..300).contains(&status) {
            return Ok(r.json().await.unwrap_or_default());
        }
        // The answer explains what is misconfigured, which belongs in the log rather than on the page.
        let why: String = r.text().await.unwrap_or_default().chars().take(300).collect();
        Err(match status {
            404 => Fail::new(404, "The sign-in provider couldn't find what the app asked for."),
            401 | 403 => Fail::new(502, "The sign-in provider refused the app's invitation key."),
            429 => Fail::new(503, "The sign-in provider is busy. Please try again in a minute."),
            _ => Fail::new(502, "The sign-in provider didn't accept the invitation."),
        }
        .detail(format!("{status} {why}")))
    }

    /// Asks the provider for an invitation that works once. One made earlier for the same address stops working.
    pub async fn invite(&self, by: &User, email: &str, send: bool) -> Res<Invited> {
        by.needs_admin()?;
        let Some(i) = self.invites() else { return Err(Fail::bad("Invitations aren't set up.")) };
        let email = crate::people::email(email)?.ok_or_else(|| Fail::bad("Enter an email address."))?;
        let sql = "SELECT COUNT(*) FROM person p JOIN identity i ON i.person = p.id WHERE LOWER(p.email) = ?";
        if self.db.count(sql, &vals![&email]).await? > 0 {
            return Err(Fail::bad("Someone with that address has an account here already."));
        }
        let id = place(&email);
        let before = self.kept(&id).await.ok();
        let expires = now() + i.days * 86400;
        let (path, body) = i.create(&email, expires);
        let answer = self.invite_call(&i, Method::POST, path, Some(body)).await?;
        let made = i.read(&answer).ok_or_else(|| Fail::new(502, "The sign-in provider's answer couldn't be read."))?;
        let kept = Kept { email, expires, made, emailed: None };
        if let Err(f) = self.keep(&id, &kept).await {
            // Nobody could find it here again, so it must not go on working there.
            self.delete_remote(&i, &kept.made.id).await.unwrap_or_else(|f| f.log());
            return Err(f);
        }
        let (mut emailed, mut warning) = (false, None);
        if let Some(old) = before.filter(|b| b.expires > now())
            && let Err(f) = self.delete_remote(&i, &old.made.id).await
        {
            f.log();
            warning = Some("This invitation works, but the earlier one couldn't be cancelled. It works until it runs out.".into());
        }
        self.record(&by.name, &format!("Invited {}", kept.email)).await;
        if send {
            match self.mail_invite(by, &i, &kept).await {
                Ok(()) => emailed = true,
                Err(f) => {
                    f.log();
                    warning = Some("The invitation works, but it couldn't be emailed. Please send the link yourself.".into());
                }
            }
        }
        Ok(Invited { id, link: i.link(&kept.made.secret), expires, emailed, warning })
    }

    async fn keep(&self, id: &str, k: &Kept) -> Res<()> {
        let data = serde_json::to_string(k).map_err(|e| Fail::bad("The invitation couldn't be saved.").detail(e))?;
        let add = "INSERT INTO ticket (hash, kind, person, data, expires) VALUES (?, 'invite', NULL, ?, ?)";
        self.db.batch(&[arrived(&k.email), Stmt::new(add, vals![id, self.vault.seal("invite", &data), k.expires + KEEP_EXPIRED])]).await?;
        Ok(())
    }

    fn unseal(&self, data: &str) -> Option<Kept> {
        serde_json::from_str(&self.vault.open("invite", data)?).ok()
    }

    async fn kept(&self, id: &str) -> Res<Kept> {
        let row = self.db.row("SELECT data FROM ticket WHERE hash = ? AND kind = 'invite'", &vals![id]).await?;
        row.and_then(|r| self.unseal(r.text(0))).ok_or_else(|| Fail::missing("invitation"))
    }

    /// Everyone who was invited and hasn't signed in yet.
    pub async fn invited(&self, by: &User) -> Res<Vec<Pending>> {
        by.needs_admin()?;
        let rows =
            self.db.rows("SELECT hash, data FROM ticket WHERE kind = 'invite' AND expires > ? ORDER BY expires", &vals![now()]).await?;
        let one = |r: &distrakkl_store::Row| {
            let k = self.unseal(r.text(1))?;
            Some(Pending { id: r.text(0).into(), email: k.email, expires: k.expires, expired: k.expires <= now(), emailed: k.emailed })
        };
        Ok(rows.iter().filter_map(one).collect())
    }

    /// An invitation that still works, and how to send it.
    async fn working(&self, by: &User, id: &str) -> Res<(Settings, Kept)> {
        by.needs_admin()?;
        let k = self.kept(id).await?;
        let i = self.invites().ok_or_else(|| Fail::bad("Invitations aren't set up."))?;
        if k.expires <= now() { Err(Fail::bad("That invitation has run out. Invite them again.")) } else { Ok((i, k)) }
    }

    /// The link of an invitation, for whoever sends it themselves.
    pub async fn invite_link(&self, by: &User, id: &str) -> Res<Invited> {
        let (i, k) = self.working(by, id).await?;
        Ok(Invited { id: id.into(), link: i.link(&k.made.secret), expires: k.expires, emailed: false, warning: None })
    }

    /// Emails an invitation once more. Returns who it goes to.
    pub async fn mail_invite_again(&self, by: &User, id: &str) -> Res<String> {
        let (i, k) = self.working(by, id).await?;
        self.mail_invite(by, &i, &k).await?;
        Ok(k.email)
    }

    /// Whether anything here can email an invitation. Pocket ID can't.
    pub fn mails_invites(&self) -> bool {
        self.sends_mail() || self.invites().is_some_and(|i| i.provider == Provider::Authentik)
    }

    /// Whether an invitation is still the one its address has.
    pub async fn invite_stands(&self, id: &str, made: &str) -> Res<bool> {
        Ok(self.kept(id).await.is_ok_and(|k| k.made.id == made && k.expires > now()))
    }

    /// Remembers that an invitation was emailed, unless another has taken its place.
    pub async fn invite_mailed(&self, id: &str, made: &str, by: Via) -> Res<()> {
        let Some(row) = self.db.row("SELECT data FROM ticket WHERE hash = ? AND kind = 'invite'", &vals![id]).await? else { return Ok(()) };
        let Some(mut k) = self.unseal(row.text(0)).filter(|k| k.made.id == made) else { return Ok(()) };
        k.emailed = Some(Emailed { at: now(), by });
        let data = serde_json::to_string(&k).map_err(|e| Fail::bad("The invitation couldn't be saved.").detail(e))?;
        let sql = "UPDATE ticket SET data = ? WHERE hash = ? AND data = ?";
        Ok(self.db.run(Stmt::new(sql, vals![self.vault.seal("invite", &data), id, row.text(0)])).await.map(drop)?)
    }

    async fn mail_invite(&self, by: &User, i: &Settings, k: &Kept) -> Res<()> {
        let id = place(&k.email);
        let about = About { invite: Some((id.clone(), k.made.id.clone())), ..About::new(&by.name, "the invitation") };
        if self.sends_mail() {
            let left = left(k.expires - now());
            let page = Page {
                preview: format!("You've been added to Distrakkl. Set up your passkey to see what's coming up. The link expires in {left}."),
                headline: "Your calendar is ready.".into(),
                parts: vec![Part::Text("You've been invited to Distrakkl. Use the button below, tell us your name, and set up a passkey. Your device will ask you to confirm with your face, fingerprint or PIN. There's no password to remember.".into())],
                button: Some(("Accept the invitation".into(), i.link(&k.made.secret))),
                small: format!("The link works once and expires in {left}."),
                footer: UNEXPECTED.into(),
            };
            return self
                .queue_mail(&Mail { to: k.email.clone(), subject: "You're invited to Distrakkl".into(), page, about, stop: None })
                .await;
        }
        if i.provider != Provider::Authentik {
            return Err(Fail::bad("Set up email in the settings first."));
        }
        let path = format!("api/v3/stages/invitation/invitations/{}/send_email/", k.made.id);
        let done = self.invite_call(i, Method::POST, &path, Some(json!({"email_addresses": [k.email]}))).await;
        self.mailed(&k.email, &about, done.as_ref().map(drop).map_err(|f| f.message.as_str()), false).await?;
        done?;
        self.invite_mailed(&id, &k.made.id, Via::Provider).await
    }

    /// Cancels an invitation that hasn't been used, or takes one that ran out off the list.
    pub async fn cancel_invite(&self, by: &User, id: &str) -> Res<()> {
        by.needs_admin()?;
        let k = self.kept(id).await?;
        if k.expires > now() {
            let i = self.invites().ok_or_else(|| Fail::bad("Invitations aren't set up, so the provider can't be told to cancel it."))?;
            self.delete_remote(&i, &k.made.id).await?;
        }
        self.db.run(arrived(&k.email)).await?;
        self.record(&by.name, &format!("Cancelled the invitation of {}", k.email)).await;
        Ok(())
    }

    async fn delete_remote(&self, i: &Settings, id: &str) -> Res<()> {
        let path = match i.provider {
            Provider::Authentik => format!("api/v3/stages/invitation/invitations/{id}/"),
            Provider::PocketId => format!("api/signup-tokens/{id}"),
        };
        match self.invite_call(i, Method::DELETE, &path, None).await {
            // Used and expired invitations are already gone.
            // A provider that has moved this address also says 404, and then nothing was cancelled.
            Err(f) if f.status == 404 && !f.detail.contains("endpoint not found") => Ok(()),
            r => r.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(provider: Provider) -> Settings {
        Settings {
            provider,
            url: "https://login.test/".parse().unwrap(),
            token: "t".into(),
            days: 3,
            flow: "join".into(),
            flow_id: "f1".into(),
            groups: vec!["g1".into()],
        }
    }

    #[test]
    fn authentik_invitations_are_single_use_and_fix_the_address() {
        let i = settings(Provider::Authentik);
        let (path, body) = i.create("a@b.test", 1_800_000_000);
        assert_eq!(path, "api/v3/stages/invitation/invitations/");
        assert_eq!((&body["single_use"], &body["flow"], &body["expires"]), (&json!(true), &json!("f1"), &json!("2027-01-15T08:00:00Z")));
        assert_eq!(body["fixed_data"], json!({"email": "a@b.test", "username": "a@b.test"}));
        assert!(!body["name"].as_str().unwrap().contains("a@b"));
        let made = i.read(&json!({"pk": "0b5c-1"})).unwrap();
        assert_eq!(i.link(&made.secret), "https://login.test/if/flow/join/?itoken=0b5c-1");
    }

    #[test]
    fn pocket_id_invitations_are_single_use_and_join_the_group() {
        let i = settings(Provider::PocketId);
        let (path, body) = i.create("a@b.test", 0);
        assert_eq!(path, "api/signup-tokens");
        assert_eq!(body, json!({"ttl": "72h", "usageLimit": 1, "userGroupIds": ["g1"]}));
        let made = i.read(&json!({"id": "x1", "token": "AbC"})).unwrap();
        assert_eq!((made.id.as_str(), i.link(&made.secret).as_str()), ("x1", "https://login.test/st/AbC"));
    }

    #[test]
    fn time_left_is_said_in_round_numbers() {
        assert_eq!([3 * 86_400 - 2, 129_600, 86_400 - 2, 7_200, 60].map(left), ["3 days", "2 days", "24 hours", "2 hours", "an hour"]);
    }

    #[test]
    fn odd_answers_never_reach_the_page() {
        assert!(settings(Provider::Authentik).read(&json!({"pk": "x/../y?<b>"})).is_none());
        assert!(settings(Provider::PocketId).read(&json!({"id": "x"})).is_none());
    }
}
