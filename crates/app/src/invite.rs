//! Invitations that let a new person create their account at the sign-in provider.
//!
//! OpenID Connect has no standard for this, so each provider needs its own calls. Everything else
//! in the app only knows how to create and cancel an invitation.

use crate::{
    App, crypto,
    error::{Fail, Res},
    ids::now,
    mail::Mail,
};
use reqwest::Method;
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
}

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
    pub link: String,
    /// Send this back to cancel the invitation.
    pub cancel: String,
    pub expires: i64,
    /// Whether it was also emailed to them.
    pub emailed: bool,
    /// Something the administrator should know, although the invitation itself works.
    pub warning: Option<String>,
}

/// What the provider needs to cancel an invitation, and the part of the link only the guest should see.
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
    pub fn invites(&self) -> Option<&Settings> {
        self.cfg.invites.as_ref().filter(|_| self.oidc().is_some())
    }

    async fn invite_call(&self, i: &Settings, method: Method, path: &str, body: Option<Value>) -> Res<Value> {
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

    /// Asks the provider for an invitation that works once.
    pub async fn invite(&self, email: &str, send: bool) -> Res<Invited> {
        let Some(i) = self.invites() else { return Err(Fail::bad("Invitations aren't set up.")) };
        let email = email.trim();
        if email.len() > 190
            || !email.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.'))
            || email.contains(char::is_whitespace)
        {
            return Err(Fail::bad("Enter an email address."));
        }
        if self.cfg.rehearsal {
            return Err(Fail::bad("This is a rehearsal copy, so it doesn't send invitations."));
        }
        let expires = now() + i.days * 86400;
        let (path, body) = i.create(email, expires);
        let answer = self.invite_call(i, Method::POST, path, Some(body)).await?;
        let made = i.read(&answer).ok_or_else(|| Fail::new(502, "The sign-in provider's answer couldn't be read."))?;
        let link = i.link(&made.secret);
        let (mut emailed, mut warning) = (false, None);
        if send {
            match self.mail_invite(i, email, &link, &made.id).await {
                Ok(()) => emailed = true,
                Err(f) => {
                    f.log();
                    warning = Some("The invitation works, but it couldn't be emailed. Please send the link yourself.".into());
                }
            }
        }
        // Sealed, because in Authentik this ID is also the secret in the link.
        Ok(Invited { link, cancel: self.vault.seal("invite", &made.id), expires, emailed, warning })
    }

    /// Whether anything here can email an invitation. Pocket ID can't.
    pub fn mails_invites(&self) -> bool {
        self.sends_mail() || self.invites().is_some_and(|i| i.provider == Provider::Authentik)
    }

    async fn mail_invite(&self, i: &Settings, email: &str, link: &str, id: &str) -> Res<()> {
        if self.sends_mail() {
            let body = format!(
                "Hello,\n\nYou've been invited to Distrakkl, for keeping track of what's on and what you've watched. Create your account here:\n\n{link}\n\nThen sign in at {}\n\nThe invitation works once, for {} days. If you weren't expecting it, you can ignore it.\n",
                self.cfg.link("/"),
                i.days
            );
            return self.queue_mail(&Mail { to: email.into(), subject: "Your invitation to Distrakkl".into(), body, stop: None }).await;
        }
        if i.provider != Provider::Authentik {
            return Err(Fail::bad("Set up email in the settings first."));
        }
        let path = format!("api/v3/stages/invitation/invitations/{id}/send_email/");
        self.invite_call(i, Method::POST, &path, Some(json!({"email_addresses": [email]}))).await.map(drop)
    }

    /// Cancels an invitation that hasn't been used yet.
    pub async fn cancel_invite(&self, sealed: &str) -> Res<()> {
        let (Some(i), Some(id)) = (self.invites(), self.vault.open("invite", sealed)) else { return Err(Fail::missing("invitation")) };
        self.delete_remote(i, &id).await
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
    fn odd_answers_never_reach_the_page() {
        assert!(settings(Provider::Authentik).read(&json!({"pk": "x/../y?<b>"})).is_none());
        assert!(settings(Provider::PocketId).read(&json!({"id": "x"})).is_none());
    }
}
