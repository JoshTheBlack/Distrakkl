//! Settings an administrator changes in the app.
//!
//! This one list makes the settings pages, checks what is entered and describes the settings to
//! the API, so a setting is added by adding a line.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    net::Names,
};
use distrakkl_store::{Stmt, Val, vals};
use serde::Serialize;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    /// Encrypted, and never shown again once saved.
    Secret,
    Address,
    Number,
    Switch,
    /// Several values with commas or line breaks between them.
    List,
}

#[derive(Clone, Copy, Serialize, utoipa::ToSchema)]
pub struct Setting {
    pub name: &'static str,
    /// The page it is on.
    pub page: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    /// Kept out of the way, because few people need it.
    pub advanced: bool,
}

/// A setting and what it is now, whether that was entered in the app or where the server is started.
#[derive(Serialize, utoipa::ToSchema)]
pub struct Current {
    #[serde(flatten)]
    pub setting: Setting,
    /// Never given for a secret.
    pub value: Option<String>,
    /// Whether it is filled in.
    pub set: bool,
    /// Set where the server is started, so it can't be changed here.
    pub fixed: bool,
}

const fn s(page: &'static str, name: &'static str, kind: Kind, label: &'static str, help: &'static str) -> Setting {
    Setting { name, page, label, help, kind, advanced: false }
}

const fn rare(mut s: Setting) -> Setting {
    s.advanced = true;
    s
}

pub const PAGES: &[(&str, &str, &str)] = &[
    (
        "signin",
        "Signing in",
        "People sign in with passkeys, unless you use a sign-in provider of your own, such as Authentik, Pocket ID or Keycloak.",
    ),
    (
        "invites",
        "Invitations",
        "Lets you invite people by email while a sign-in provider is in use. The app asks the provider for an invitation that works once, and they create their account there.",
    ),
    ("titles", "Title information", "Where shows and films, their dates and their pictures come from. Everybody shares what is fetched."),
    ("content", "What is kept", "Anything switched off here is never stored, for anybody. Shows someone already follows are always kept."),
    (
        "libraries",
        "Sonarr, Radarr and Seerr",
        "Send titles to your own servers. Only administrators see these buttons; other people can connect servers of their own.",
    ),
    ("email", "Email", "Optional. Used for account messages, and for anything people choose to be sent."),
    ("network", "Network", "Which addresses people may connect the app to."),
];

pub const SETTINGS: &[Setting] = &[
    s(
        "signin",
        "oidc_issuer",
        Kind::Address,
        "Issuer",
        "The provider's address for this app, such as https://login.example.com/application/o/distrakkl/.",
    ),
    s("signin", "oidc_client_id", Kind::Text, "Client ID", "From the client you make for Distrakkl at the provider."),
    s("signin", "oidc_client_secret", Kind::Secret, "Client secret", "From the same place. Leave it empty for a public client."),
    s(
        "signin",
        "oidc_admin_group",
        Kind::Text,
        "Administrators' group",
        "Members of this group at the provider are administrators here, and nobody else is. Leave it empty to choose them here.",
    ),
    s(
        "signin",
        "account_url",
        Kind::Address,
        "People's own page at the provider",
        "Where they look after their passkeys and name, linked from their account page. With Authentik set up under Invitations, leave it empty to use the page there.",
    ),
    s(
        "signin",
        "sign_up_url",
        Kind::Address,
        "Sign-up page at the provider",
        "Puts a Sign up button beside Sign in. With Authentik it's the address of a flow, such as https://login.example.com/if/flow/sign-up/. Who may sign up is decided there. Leave it empty if people only come by invitation.",
    ),
    s("invites", "invite_provider", Kind::Text, "Provider", "Those that can make invitations for an app."),
    s("invites", "invite_url", Kind::Address, "Its address", "The one people open, such as https://login.example.com."),
    s(
        "invites",
        "invite_token",
        Kind::Secret,
        "Key",
        "In Authentik, a token of a service account that may add invitations and nothing else. In Pocket ID, an API key.",
    ),
    s("invites", "invite_days", Kind::Number, "Days an invitation works", "From 1 to 30, or 3 when it's empty."),
    s("invites", "invite_flow", Kind::Text, "Authentik: enrollment flow", "Its slug, as it is in web addresses, such as distrakkl-invite."),
    s("invites", "invite_flow_id", Kind::Text, "Authentik: ID of that flow", "The long one with dashes."),
    s("invites", "invite_groups", Kind::List, "Pocket ID: groups", "The IDs of the groups a new account joins."),
    s(
        "titles",
        "tmdb_api_key",
        Kind::Secret,
        "TMDB key",
        "The \"API Read Access Token\" or \"API Key\" from your account at themoviedb.org. The app needs this one.",
    ),
    s(
        "titles",
        "simkl_client_id",
        Kind::Text,
        "Simkl client ID",
        "Lets people link their Simkl account. Simkl's public calendar is used even without it.",
    ),
    s(
        "titles",
        "simkl_client_secret",
        Kind::Secret,
        "Simkl client secret",
        "From the same page as the client ID, at simkl.com/settings/developer.",
    ),
    s(
        "titles",
        "trakt_client_id",
        Kind::Text,
        "Trakt client ID",
        "Adds Trakt's calendars, and lets people link their Trakt account. Leave it empty and Trakt is never contacted.",
    ),
    s(
        "titles",
        "trakt_client_secret",
        Kind::Secret,
        "Trakt client secret",
        "From the same page as the client ID, at trakt.tv/oauth/applications.",
    ),
    rare(s(
        "titles",
        "region",
        Kind::Text,
        "Country for film dates",
        "Two letters, such as US. Films show this country's cinema date where one is known.",
    )),
    rare(s(
        "titles",
        "tmdb_language",
        Kind::Text,
        "Language of names and descriptions",
        "As TMDB writes it, such as en-US, de-DE or pt-BR. English when it's empty. Titles take a few days to change.",
    )),
    rare(s(
        "titles",
        "no_simkl_calendar",
        Kind::Switch,
        "Don't use Simkl's calendar",
        "What it already told the app stays until it's out of date.",
    )),
    rare(s("titles", "zone", Kind::Text, "Time zone for new people", "Such as Europe/London. Used until someone picks their own.")),
    s("content", "never_genres", Kind::List, "Genres", "Such as: news, talk-show, soap."),
    s(
        "content",
        "never_languages",
        Kind::List,
        "Languages",
        "Two-letter codes, such as: hi, zh, ru. Write unknown for titles that don't say.",
    ),
    s(
        "content",
        "only_languages",
        Kind::List,
        "Only these languages",
        "When this is filled in, titles in every other language are left out.",
    ),
    s(
        "content",
        "never_countries",
        Kind::List,
        "Countries",
        "Two-letter codes, such as: in, cn, tr. Write unknown for titles that don't say.",
    ),
    s(
        "content",
        "never_without_poster",
        Kind::Switch,
        "Leave out titles without a poster",
        "They are nearly always obscure or incomplete. One that gains a poster is picked up later.",
    ),
    s("content", "never_ages", Kind::List, "Age ratings", "American ones, such as: tv-y, tv-y7, nc-17. Write unknown for unrated titles."),
    s("content", "never_forms", Kind::List, "Kinds of show", "Of: scripted, miniseries, documentary, reality, talk-show, news, video."),
    s("content", "never_keywords", Kind::List, "Keywords", "TMDB's, such as: christmas, wrestling."),
    s(
        "content",
        "never_incomplete",
        Kind::Switch,
        "Leave out titles that hardly say anything",
        "Those missing at least two of country, language and poster.",
    ),
    rare(s(
        "content",
        "never_single",
        Kind::Switch,
        "Leave out titles only one service lists",
        "Useful with Trakt set up as well. With fewer services this leaves out much more.",
    )),
    rare(s(
        "content",
        "never_without_network",
        Kind::Switch,
        "Leave out shows that only TMDB lists, without a network",
        "Mostly web series that people added themselves.",
    )),
    s("libraries", "sonarr_url", Kind::Address, "Sonarr address", "Such as http://192.168.1.10:8989."),
    s("libraries", "sonarr_api_key", Kind::Secret, "Sonarr key", "In Sonarr, under Settings, General."),
    s("libraries", "sonarr_profile", Kind::Text, "Sonarr quality profile", "Its name. Leave it empty for the first one."),
    s("libraries", "sonarr_folder", Kind::Text, "Sonarr folder", "The root folder new shows go to. Leave it empty for the first one."),
    s("libraries", "radarr_url", Kind::Address, "Radarr address", "Such as http://192.168.1.10:7878."),
    s("libraries", "radarr_api_key", Kind::Secret, "Radarr key", "In Radarr, under Settings, General."),
    s("libraries", "radarr_profile", Kind::Text, "Radarr quality profile", "Its name. Leave it empty for the first one."),
    s("libraries", "radarr_folder", Kind::Text, "Radarr folder", "The root folder new films go to. Leave it empty for the first one."),
    s(
        "libraries",
        "radarr_available",
        Kind::Text,
        "When Radarr may look for a film",
        "Once it's out digitally or on disc, unless you choose something else.",
    ),
    s("libraries", "seer_url", Kind::Address, "Seerr address", "Such as http://192.168.1.10:5055."),
    s("libraries", "seer_api_key", Kind::Secret, "Seerr key", "In Seerr, under Settings, General."),
    s("email", "smtp_host", Kind::Text, "Mail server", "Such as smtp.mailgun.org. Leave it empty to send no email at all."),
    s("email", "smtp_port", Kind::Number, "Port", "587 for most services, or 465."),
    s("email", "smtp_user", Kind::Text, "User name", ""),
    s("email", "smtp_password", Kind::Secret, "Password", ""),
    s("email", "mail_from", Kind::Text, "Sender", "The address messages come from, such as tv@example.com."),
    s(
        "network",
        "protected_domains",
        Kind::List,
        "Protected domains",
        "Only administrators may connect the app to these names and anything under them. List your own domains, so that nobody can reach your private services through the app.",
    ),
    s(
        "network",
        "approved_names",
        Kind::List,
        "Approved names",
        "Private or protected names that everyone may connect to, one by one, such as sonarr.example.com.",
    ),
];

pub type Values = Arc<BTreeMap<String, String>>;

pub fn find(name: &str) -> Option<&'static Setting> {
    SETTINGS.iter().find(|s| s.name == name)
}

/// The values a setting can have, when there are only a few.
pub fn choices(name: &str) -> &'static [(&'static str, &'static str)] {
    match name {
        "radarr_available" => crate::libraries::AVAILABLE,
        "invite_provider" => &[("authentik", "Authentik"), ("pocket-id", "Pocket ID")],
        _ => &[],
    }
}

pub fn purpose(name: &str) -> String {
    format!("setting/{name}")
}

pub fn words(list: &str) -> Vec<String> {
    list.split([',', '\n', '\r']).map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect()
}

/// The form a value is kept in, or why it isn't acceptable.
fn check(s: &Setting, value: &str) -> Res<String> {
    let v = value.trim();
    let no = |why: &str| Err(Fail::bad(format!("{}: {why}", s.label)));
    if v.len() > 10_000 {
        return no("that is too long.");
    }
    if v.is_empty() {
        return Ok(String::new());
    }
    match s.name {
        n if !choices(n).is_empty() && !choices(n).iter().any(|c| c.0 == v) => {
            return no(&format!("write {}.", choices(n).iter().map(|c| c.0).collect::<Vec<_>>().join(" or ")));
        }
        "invite_days" if !v.parse().is_ok_and(|d: u16| (1..=30).contains(&d)) => return no("enter a number from 1 to 30."),
        // They become part of an address.
        "invite_flow" | "invite_flow_id" if !v.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) => {
            return no("it only has letters, digits, - and _.");
        }
        "zone" if jiff::tz::TimeZone::get(v).is_err() => return no("that isn't a time zone the app knows, such as Europe/London."),
        "tmdb_language" if !(v.len() <= 10 && v.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-')) => return no("write it as en-US."),
        "account_url" | "sign_up_url" => return crate::config::page(v).map_or_else(|| no(&format!("enter {}.", crate::config::PAGE)), Ok),
        _ => {}
    }
    match s.kind {
        Kind::Address => match url::Url::parse(v) {
            Ok(u)
                if matches!(u.scheme(), "http" | "https")
                    && u.host_str().is_some()
                    && u.username().is_empty()
                    && u.password().is_none() =>
            {
                Ok(v.trim_end_matches('/').into())
            }
            _ => no("enter an address starting with http:// or https://."),
        },
        Kind::Number if v.parse::<u16>().is_err() => no("enter a number."),
        Kind::Switch => Ok(if matches!(v, "on" | "true" | "yes" | "1") { "yes".into() } else { String::new() }),
        Kind::List => Ok(words(v).join(", ")),
        // A line break in one of these could add a header or a command of its own further on.
        _ if v.contains(char::is_control) => no("line breaks aren't allowed."),
        _ => Ok(v.into()),
    }
}

impl App {
    pub fn settings(&self) -> Values {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn setting(&self, name: &str) -> Option<String> {
        self.settings().get(name).cloned()
    }

    /// Whether a setting comes from where the server is started. Those of a provider or mail server
    /// belong together: what was entered in the app isn't used then, not even for one that is
    /// missing there.
    pub fn is_fixed(&self, s: &Setting) -> bool {
        match s.page {
            _ if s.name == "account_url" => self.cfg.account_url.is_some(),
            _ if s.name == "sign_up_url" => self.cfg.sign_up_url.is_some(),
            "signin" => self.cfg.oidc.is_some(),
            "invites" => self.cfg.invites.is_some(),
            "email" => self.cfg.mail.is_some(),
            _ => false,
        }
    }

    /// Where people sign up at the sign-in provider themselves, if they can.
    pub fn sign_up_url(&self) -> Option<String> {
        self.cfg.sign_up_url.clone().or_else(|| self.setting("sign_up_url"))
    }

    /// What a setting is in effect.
    fn in_effect(&self, s: &Setting) -> Option<String> {
        if !self.is_fixed(s) {
            return self.setting(s.name);
        }
        let (o, i, m) = (self.cfg.oidc.as_ref(), self.cfg.invites.as_ref(), self.cfg.mail.as_ref());
        match s.name {
            "account_url" => self.cfg.account_url.clone(),
            "sign_up_url" => self.cfg.sign_up_url.clone(),
            "oidc_issuer" => o.map(|o| o.issuer.clone()),
            "oidc_client_id" => o.map(|o| o.client_id.clone()),
            "oidc_client_secret" => o.and_then(|o| o.client_secret.clone()),
            "oidc_admin_group" => o.and_then(|o| o.admin_group.clone()),
            "invite_provider" => i.map(|i| i.provider.name().into()),
            "invite_url" => i.map(|i| i.url.as_str().trim_end_matches('/').into()),
            "invite_token" => i.map(|i| i.token.clone()),
            "invite_days" => i.map(|i| i.days.to_string()),
            "invite_flow" => i.map(|i| i.flow.clone()),
            "invite_flow_id" => i.map(|i| i.flow_id.clone()),
            "invite_groups" => i.map(|i| i.groups.join(", ")),
            "smtp_host" => m.map(|m| m.host.clone()),
            "smtp_port" => m.map(|m| m.port.to_string()),
            "smtp_user" => m.and_then(|m| m.login.as_ref()).map(|l| l.0.clone()),
            "smtp_password" => m.and_then(|m| m.login.as_ref()).map(|l| l.1.clone()),
            "mail_from" => m.map(|m| m.from.clone()),
            _ => None,
        }
        .filter(|v| !v.is_empty())
    }

    /// Every setting with what it is now.
    pub fn current(&self) -> Vec<Current> {
        let one = |s: &Setting| {
            let value = self.in_effect(s);
            Current { setting: *s, set: value.is_some(), value: value.filter(|_| s.kind != Kind::Secret), fixed: self.is_fixed(s) }
        };
        SETTINGS.iter().map(one).collect()
    }

    /// Seals everything again that was sealed with an earlier key, so that key is no longer needed.
    pub async fn renew_secrets(&self) -> Res<usize> {
        let mut steps = vec![];
        let mut renew = |purpose: &str, sealed: &str, sql: &'static str, key: &[Val]| {
            if let Some(new) = self.vault.renew(purpose, sealed) {
                steps.push(Stmt::new(sql, [vec![new.into()], key.to_vec()].concat()));
            }
        };
        for r in self.db.rows("SELECT name, value FROM setting", &[]).await? {
            if find(r.text(0)).is_some_and(|s| s.kind == Kind::Secret) {
                renew(&purpose(r.text(0)), r.text(1), "UPDATE setting SET value = ? WHERE name = ?", &vals![r.text(0)]);
            }
        }
        for r in self.db.rows("SELECT person, service, secret FROM link WHERE secret <> ''", &[]).await? {
            let key = vals![r.int(0), r.text(1)];
            // A service people watch on, or a server of their own: the two are named differently.
            for what in ["link", "library"] {
                let purpose = format!("{what}/{}/{}", r.int(0), r.text(1));
                renew(&purpose, r.text(2), "UPDATE link SET secret = ? WHERE person = ? AND service = ?", &key);
            }
        }
        for r in self.db.rows("SELECT hash, tokens FROM session", &[]).await? {
            renew("session", r.text(1), "UPDATE session SET tokens = ? WHERE hash = ?", &vals![r.text(0)]);
        }
        for r in self.db.rows("SELECT hash, data FROM ticket WHERE kind = 'invite'", &[]).await? {
            renew("invite", r.text(1), "UPDATE ticket SET data = ? WHERE hash = ?", &vals![r.text(0)]);
        }
        for r in self.db.rows("SELECT id, secret FROM hook", &[]).await? {
            renew(&format!("hook/{}", r.int(0)), r.text(1), "UPDATE hook SET secret = ? WHERE id = ?", &vals![r.int(0)]);
        }
        for r in self.db.rows("SELECT id, body FROM mail", &[]).await? {
            renew("mail", r.text(1), "UPDATE mail SET body = ? WHERE id = ?", &vals![r.int(0)]);
        }
        let n = steps.len();
        self.db.batch(&steps).await?;
        Ok(n)
    }

    pub async fn load_settings(&self) -> Res<()> {
        let mut all = BTreeMap::new();
        for r in self.db.rows("SELECT name, value FROM setting", &[]).await? {
            let name = r.text(0).to_string();
            let value = match find(&name).map(|s| s.kind) {
                Some(Kind::Secret) => match self.vault.open(&purpose(&name), r.text(1)) {
                    Some(v) => v,
                    None => {
                        tracing::error!(name, "a saved secret can't be opened with this APP_KEY; enter it again in the settings");
                        continue;
                    }
                },
                _ => r.text(1).to_string(),
            };
            if !value.is_empty() {
                all.insert(name, value);
            }
        }
        let list = |n: &str| all.get(n).map(|v| words(v)).unwrap_or_default();
        let mut protected = list("protected_domains");
        protected.push(self.cfg.host().to_string());
        *self.net.names.write().unwrap_or_else(|e| e.into_inner()) = Names { protected, approved: list("approved_names") };
        let on = self.cfg.oidc.is_some() || all.get(crate::auth::PROVIDER_ON).is_some_and(|v| v == "yes");
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(all);
        *self.sign_in.write().unwrap_or_else(|e| e.into_inner()) = self.oidc_entered().filter(|_| on).map(Arc::new);
        Ok(())
    }

    /// Saves several at once: all of them, or none if one isn't acceptable.
    pub async fn save_settings(&self, by: &User, values: &[(String, String)]) -> Res<()> {
        by.needs_admin()?;
        let (mut rows, mut names, mut changed) = (vec![], vec![], vec![]);
        for (name, value) in values {
            let s = find(name).ok_or_else(|| Fail::missing("setting"))?;
            let v = check(s, value)?;
            if self.is_fixed(s) {
                if self.in_effect(s).unwrap_or_default().trim_end_matches('/') == v.trim_end_matches('/') {
                    continue;
                }
                return Err(Fail::bad(format!("\"{}\" is set where the server is started, so it can't be changed here.", s.label)));
            }
            if self.setting(name).unwrap_or_default() != v {
                names.push(s.label);
                changed.push(s.name);
                let kept = if s.kind == Kind::Secret && !v.is_empty() { self.vault.seal(&purpose(name), &v) } else { v };
                rows.push(vals![name, kept].to_vec());
            }
        }
        if rows.is_empty() {
            return Ok(());
        }
        // Everyone's sign-in hangs on these, so they only change while passkeys work.
        let held = ["oidc_issuer", "oidc_client_id", "oidc_admin_group"];
        if self.cfg.oidc.is_none() && self.oidc().is_some() && changed.iter().any(|c| held.contains(c)) {
            return Err(Fail::bad("The provider is in use. Go back to passkeys first, then change it and try it again."));
        }
        // A saved secret must never follow to another address. Otherwise somebody who took over an
        // administrator's session could have it sent to a server of their own.
        for (address, secret) in SENT_TO {
            if self.setting(secret).is_some() && follows(&self.setting(address).unwrap_or_default(), address, secret, values) {
                let label = |n| find(n).map_or("", |s| s.label);
                return Err(Fail::bad(format!("{} changed, so enter \"{}\" again too.", label(address), label(secret))));
            }
        }
        self.db.upsert_many("setting", &["name"], &["name", "value"], rows).await?;
        self.load_settings().await?;
        for (names, jobs) in FEEDS {
            if changed.iter().any(|c| names.contains(c)) {
                for j in *jobs {
                    self.run_soon(j).await?;
                }
            }
        }
        self.record(&by.name, &format!("Changed settings: {}", names.join(", "))).await;
        Ok(())
    }

    /// Notes the app keeps for itself, such as which introduction to show or when something was last fetched.
    pub async fn note(&self, name: &str) -> Res<Option<String>> {
        Ok(self.db.row("SELECT value FROM setting WHERE name = ?", &vals![name]).await?.map(|r| r.text(0).to_string()))
    }

    pub async fn save_note(&self, name: &str, value: &str) -> Res<()> {
        Ok(self.db.upsert_many("setting", &["name"], &["name", "value"], vec![vals![name, value].to_vec()]).await?)
    }
}

/// Whether these changes would have a saved secret sent to an address it wasn't entered for. One that
/// was taken out counts as another address, or taking it out first would be a way around this.
fn follows(old: &str, address: &str, secret: &str, values: &[(String, String)]) -> bool {
    let elsewhere = |v: &str| !v.is_empty() && v != old;
    values.iter().any(|v| v.0 == address && elsewhere(v.1.trim().trim_end_matches('/'))) && !values.iter().any(|v| v.0 == secret)
}

/// Which address each secret is sent to.
const SENT_TO: [(&str, &str); 6] = [
    ("oidc_issuer", "oidc_client_secret"),
    ("invite_url", "invite_token"),
    ("sonarr_url", "sonarr_api_key"),
    ("radarr_url", "radarr_api_key"),
    ("seer_url", "seer_api_key"),
    ("smtp_host", "smtp_password"),
];

/// The work that has something new to do after a setting changed.
const FEEDS: &[(&[&str], &[&str])] = &[
    (&["tmdb_api_key"], &["TMDB calendar", "TMDB changes", "TMDB details"]),
    (&["trakt_client_id"], &["Trakt calendar"]),
    (
        &["region", "never_genres", "never_languages", "only_languages", "never_countries", "never_without_poster"],
        &["Simkl calendar", "Trakt calendar", "TMDB calendar"],
    ),
    (&["no_simkl_calendar"], &["Simkl calendar"]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_checked_and_tidied() {
        let f = |n, v| check(find(n).unwrap(), v).map_err(|f| f.message);
        assert_eq!(f("sonarr_url", " http://10.0.0.2:8989/ ").as_deref(), Ok("http://10.0.0.2:8989"));
        assert!(f("sonarr_url", "javascript:alert(1)").is_err());
        assert!(f("sonarr_url", "http://me:pw@10.0.0.2").is_err());
        assert_eq!(f("never_genres", "News,\n Soap,,").as_deref(), Ok("news, soap"));
        assert!(f("mail_from", "a@b.test\nBcc: x@y.test").is_err());
        assert_eq!(f("never_without_poster", "on").as_deref(), Ok("yes"));
        assert!(f("smtp_port", "99999").is_err());
        assert!(f("invite_days", "31").is_err() && f("invite_flow", "a/../b").is_err() && f("invite_provider", "okta").is_err());
        assert!(f("zone", "Mars/Base").is_err() && f("zone", "Europe/London").is_ok());
        assert_eq!(f("account_url", "https://login.test/if/user/").as_deref(), Ok("https://login.test/if/user/"));
        assert!(f("account_url", "http://login.test/if/user/").is_err());
        assert!(f("tmdb_language", "en&x=1").is_err());
    }

    #[test]
    fn a_saved_secret_never_goes_to_another_address() {
        let f = |old: &str, sent: &[(&str, &str)]| {
            let sent: Vec<_> = sent.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect();
            follows(old, "sonarr_url", "sonarr_api_key", &sent)
        };
        let (a, b) = ("http://a.test", "http://b.test");
        assert!(f(a, &[("sonarr_url", b)]));
        assert!(f("", &[("sonarr_url", b)]), "after the first address was taken out");
        assert!(f(a, &[("sonarr_url", a), ("sonarr_url", b)]), "named twice");
        assert!(!f(a, &[("sonarr_url", b), ("sonarr_api_key", "new")]));
        assert!(!f(a, &[("sonarr_url", "http://a.test/ ")]) && !f(a, &[("sonarr_url", "")]) && !f(a, &[]));
    }

    #[test]
    fn names_used_elsewhere_exist() {
        assert!(SENT_TO.iter().all(|(a, s)| find(a).is_some() && find(s).is_some_and(|s| s.kind == Kind::Secret)));
        assert!(FEEDS.iter().flat_map(|f| f.0).all(|n| find(n).is_some()));
        assert!(FEEDS.iter().flat_map(|f| f.1).all(|j| crate::jobs::JOBS.iter().any(|x| x.0 == *j)));
    }

    #[test]
    fn every_setting_has_one_name_and_a_page() {
        let mut names: Vec<_> = SETTINGS.iter().map(|s| s.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), SETTINGS.len());
        assert!(SETTINGS.iter().all(|s| PAGES.iter().any(|p| p.0 == s.page)));
    }
}
