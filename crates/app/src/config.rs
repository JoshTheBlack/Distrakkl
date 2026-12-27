//! Settings from the environment. Any of them can instead be read from a file by adding `_FILE` to
//! its name, which is how Docker and Kubernetes hand over secrets without showing them in the
//! output of `docker inspect`.
//!
//! Only what the app needs in order to start, or what must not be changeable by someone who takes
//! over an administrator's session, is set here. Everything else is on the settings pages.

use crate::{invite, mail};
use url::Url;

pub struct Config {
    pub app_url: Url,
    pub app_key: String,
    /// What the previous version sealed its secrets with.
    pub old_keys: Vec<String>,
    /// Earlier values of APP_KEY, while saved secrets move to the present one.
    pub past_keys: Vec<String>,
    pub port: u16,
    pub data_dir: String,
    pub database_url: String,
    /// The provider people sign in with, when it is set here instead of in the app.
    pub oidc: Option<Oidc>,
    pub invites: Option<invite::Settings>,
    pub mail: Option<mail::Settings>,
    /// Where people look after their account at the sign-in provider.
    pub account_url: Option<String>,
    /// Where people sign up at the sign-in provider themselves.
    pub sign_up_url: Option<String>,
    /// Where uploaded files go. Without it they go in the data folder.
    pub s3: Option<S3>,
    /// This is a copy for trying things out: nothing leaves it, and administrators may look at the
    /// app as someone else.
    pub rehearsal: bool,
}

#[derive(Clone)]
pub struct Oidc {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    /// Members of this group at the provider are administrators here, and nobody else is.
    pub admin_group: Option<String>,
}

pub struct S3 {
    pub bucket: Url,
    pub region: String,
    pub key: String,
    pub secret: String,
}

fn var(name: &str) -> Result<Option<String>, String> {
    let value = match std::env::var(format!("{name}_FILE")) {
        Ok(path) if !path.is_empty() => Some(std::fs::read_to_string(&path).map_err(|e| format!("{name}_FILE: {e}"))?),
        _ => std::env::var(name).ok(),
    };
    Ok(value.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
}

/// The value of whichever name is set. Later names are what the previous version called it, so that
/// an existing setup keeps working.
fn any(names: &[&str]) -> Result<Option<String>, String> {
    for n in names {
        if let Some(v) = var(n)? {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

fn required(names: &[&str]) -> Result<String, String> {
    any(names)?.ok_or_else(|| format!("{} is not set", names[0]))
}

fn number<T: std::str::FromStr>(name: &str, or: T) -> Result<T, String> {
    var(name)?.map_or(Ok(or), |v| v.parse().map_err(|_| format!("{name} is not a number")))
}

fn address(name: &str, value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|e| format!("{name}: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(format!("{name} must be a full web address, such as https://tv.example.com"));
    }
    Ok(url)
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let app_url = address("APP_URL", &required(&["APP_URL", "PUBLIC_BASE_URL"])?)?;
        let https = app_url.scheme() == "https";
        let app_key = required(&["APP_KEY", "ENCRYPTION_KEY"])?;
        if app_key.len() < 32 {
            return Err("APP_KEY must be at least 32 characters. `openssl rand -base64 32` makes a good one.".into());
        }
        let oidc = match var("OIDC_ISSUER")? {
            Some(issuer) => {
                address("OIDC_ISSUER", &issuer)?;
                // Without encryption, anyone on the way could read the client secret and forge sign-ins.
                if https && !issuer.starts_with("https://") {
                    return Err("OIDC_ISSUER must use https".into());
                }
                Some(Oidc {
                    issuer,
                    client_id: required(&["OIDC_CLIENT_ID"])?,
                    client_secret: var("OIDC_CLIENT_SECRET")?,
                    admin_group: any(&["OIDC_ADMIN_GROUP", "OIDC_ADMIN_GROUPS"])?,
                })
            }
            None => None,
        };
        let data_dir = var("DATA_DIR")?.unwrap_or_else(|| "/data".into());
        let old: Vec<String> = [any(&["ENCRYPTION_KEY"])?, var("ENCRYPTION_KEY_PREVIOUS")?]
            .into_iter()
            .flatten()
            .flat_map(|k| k.split(',').map(String::from).collect::<Vec<_>>())
            .collect();
        let past_keys: Vec<String> = var("APP_KEY_PREVIOUS")?.iter().flat_map(|k| k.split(',')).map(|k| k.trim().to_string()).collect();
        if past_keys.iter().any(|k| k.len() < 32) {
            return Err("APP_KEY_PREVIOUS must be the whole of the earlier key.".into());
        }
        let s3 = match var("S3_URL")? {
            Some(u) => Some(S3 {
                bucket: address("S3_URL", &u)?,
                region: var("S3_REGION")?.unwrap_or_else(|| "us-east-1".into()),
                key: required(&["S3_KEY"])?,
                secret: required(&["S3_SECRET"])?,
            }),
            None => None,
        };
        Ok(Self {
            s3,
            port: number("PORT", 8080)?,
            database_url: var("DATABASE_URL")?.unwrap_or_else(|| format!("sqlite:{data_dir}/distrakkl.db")),
            data_dir,
            invites: invites(https)?,
            mail: mail()?,
            account_url: var("ACCOUNT_URL")?.map(|v| page(&v).ok_or(format!("ACCOUNT_URL must be {PAGE}"))).transpose()?,
            sign_up_url: var("SIGN_UP_URL")?.map(|v| page(&v).ok_or(format!("SIGN_UP_URL must be {PAGE}"))).transpose()?,
            rehearsal: var("REHEARSAL")?.as_deref() == Some("true"),
            old_keys: old,
            past_keys,
            app_url,
            app_key,
            oidc,
        })
    }

    pub fn https(&self) -> bool {
        self.app_url.scheme() == "https"
    }

    pub fn origin(&self) -> String {
        self.app_url.origin().ascii_serialization()
    }

    pub fn link(&self, path: &str) -> String {
        format!("{}{path}", self.origin())
    }

    /// An address for other services to send the browser back to. Trakt doesn't take "localhost",
    /// only the number it stands for; `web::at_home` brings the browser back from there.
    pub fn way_back(&self, path: &str) -> String {
        let mut to = self.app_url.clone();
        if self.host() == "localhost" {
            let _ = to.set_host(Some("127.0.0.1"));
        }
        format!("{}{path}", to.origin().ascii_serialization())
    }

    pub fn host(&self) -> &str {
        self.app_url.host_str().unwrap_or("localhost")
    }
}

/// What `page` takes, in words.
pub const PAGE: &str = "a full address starting with https://, without a user name or password";

/// An address that is safe to give people as a link.
pub fn page(value: &str) -> Option<String> {
    let u = Url::parse(value).ok()?;
    let plain = u.scheme() == "https" && u.host_str().is_some() && u.username().is_empty() && u.password().is_none();
    plain.then(|| u.into())
}

fn mail() -> Result<Option<mail::Settings>, String> {
    let Some(host) = var("SMTP_HOST")? else { return Ok(None) };
    let from = required(&["MAIL_FROM"])?;
    if from.parse::<lettre::message::Mailbox>().is_err() {
        return Err("MAIL_FROM must be a complete email address, such as tv@example.com".into());
    }
    let login = match var("SMTP_USER")? {
        Some(user) => Some((user, required(&["SMTP_PASSWORD"])?)),
        None => None,
    };
    Ok(Some(mail::Settings { host, port: number("SMTP_PORT", 587)?, login, from }))
}

/// Set only here, so that someone who takes over an administrator's session can't point the key at
/// a server of their own.
fn invites(https: bool) -> Result<Option<invite::Settings>, String> {
    let Some(name) = var("INVITE_PROVIDER")? else { return Ok(None) };
    let provider = invite::Provider::parse(&name).ok_or("INVITE_PROVIDER must be authentik or pocket-id")?;
    let url = address("INVITE_URL", &required(&["INVITE_URL"])?)?;
    if https && url.scheme() != "https" {
        return Err("INVITE_URL must use https".into());
    }
    let plain = |name: &str, v: String| match v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        true => Ok(v),
        false => Err(format!("{name} may only contain letters, digits, - and _")),
    };
    let (mut flow, mut flow_id, mut groups) = (String::new(), String::new(), vec![]);
    if provider == invite::Provider::Authentik {
        flow = plain("INVITE_FLOW", required(&["INVITE_FLOW"])?)?;
        flow_id = plain("INVITE_FLOW_ID", required(&["INVITE_FLOW_ID"])?)?;
    } else {
        // Pocket ID silently ignores groups it doesn't know, so an empty list is the one mistake caught here.
        for g in required(&["INVITE_GROUP_IDS"])?.split(',').map(str::trim).filter(|g| !g.is_empty()) {
            groups.push(plain("INVITE_GROUP_IDS", g.into())?);
        }
    }
    let days = number("INVITE_DAYS", 3)?;
    if !(1..=30).contains(&days) {
        return Err("INVITE_DAYS must be from 1 to 30".into());
    }
    Ok(Some(invite::Settings { provider, url, token: required(&["INVITE_TOKEN"])?, days, flow, flow_id, groups }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_encrypted_addresses_become_links() {
        assert_eq!(page("https://login.test/if/user/").as_deref(), Some("https://login.test/if/user/"));
        for bad in [
            "http://login.test/",
            "javascript:alert(1)",
            "https://",
            "https://me:pw@login.test/",
            "https://me@login.test/",
            "login.test",
            "/if/user/",
        ] {
            assert_eq!(page(bad), None, "{bad}");
        }
    }
}
