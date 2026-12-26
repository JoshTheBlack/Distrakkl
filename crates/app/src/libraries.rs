//! Sending titles to Sonarr, Radarr and Seerr.
//!
//! An administrator's servers are for administrators. Anyone can connect servers of their own,
//! and the app only goes where `net` allows for the person who entered the address.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    ids::now,
    net::{self, Trust},
    sources::{list, s},
};
use distrakkl_store::{Stmt, vals};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::task::JoinSet;
use url::Url;
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Sonarr,
    Radarr,
    Seerr,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::Sonarr, Kind::Radarr, Kind::Seerr];

    pub fn parse(name: &str) -> Res<Self> {
        Self::ALL.into_iter().find(|k| k.name() == name).ok_or_else(|| Fail::missing("server"))
    }

    /// As it is stored.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Sonarr => "sonarr",
            Kind::Radarr => "radarr",
            Kind::Seerr => "seerr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Sonarr => "Sonarr",
            Kind::Radarr => "Radarr",
            Kind::Seerr => "Seerr",
        }
    }

    pub fn takes(self, movie: bool) -> bool {
        match self {
            Kind::Sonarr => !movie,
            Kind::Radarr => movie,
            Kind::Seerr => true,
        }
    }
}

/// How to reach one server, and how it should keep what it's sent. An empty choice means the
/// first one the server has.
#[derive(Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct Server {
    pub url: String,
    pub key: String,
    #[serde(default)]
    pub profile: String,
    #[serde(default)]
    pub folder: String,
    /// Only for Radarr: when a film may be fetched. `announced`, `inCinemas` or `released`.
    #[serde(default)]
    pub available: String,
}

/// What Radarr calls the moments from which it may look for a film.
pub const AVAILABLE: &[(&str, &str)] = &[
    ("released", "Once it's out digitally or on disc"),
    ("inCinemas", "Once it's in cinemas"),
    ("announced", "As soon as it's announced"),
];

pub(crate) struct Reach {
    pub kind: Kind,
    pub server: Server,
    pub trust: Trust,
}

/// What a server can be told, for choosing from.
#[derive(Debug, Default, Serialize, ToSchema)]
pub struct Choices {
    pub version: String,
    pub profiles: Vec<String>,
    pub folders: Vec<String>,
    /// The ones chosen now, as the server calls them. Empty for the first it has.
    pub profile: String,
    pub folder: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Own {
    pub kind: Kind,
    pub url: String,
    pub profile: String,
    pub folder: String,
    pub available: String,
}

/// What became of a title that was sent along with others.
#[derive(Debug, Serialize, ToSchema)]
pub struct Sent {
    pub title: i64,
    pub done: bool,
    pub said: String,
}

/// Whether a server has a title.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Standing {
    pub kind: Kind,
    /// None when it couldn't be asked.
    pub there: Option<bool>,
}

impl Server {
    /// Takes the saved key when none was entered. Only for the same address: a key must never follow
    /// to another one.
    fn fill(&mut self, saved: Option<Reach>) -> Res<()> {
        self.url = self.url.trim().trim_end_matches('/').to_string();
        self.key = self.key.trim().to_string();
        if self.url.is_empty() {
            return Err(Fail::bad("Enter the address first."));
        }
        if self.key.is_empty() {
            let saved = saved.filter(|r| r.server.url == self.url);
            self.key = saved.map(|r| r.server.key).ok_or_else(|| Fail::bad("Enter the key too."))?;
        }
        Ok(())
    }
}

impl Reach {
    pub fn stranger(&self) -> Fail {
        Fail::new(502, format!("What answered at that address isn't {}.", self.kind.label()))
    }
}

/// The profile that was chosen, or the first when none was. The previous version kept its number
/// rather than its name.
fn profile_of<'a>(all: &'a Value, wanted: &str) -> Option<&'a Value> {
    list(all).find(|p| wanted.is_empty() || s(&p["name"]) == wanted || wanted.parse::<i64>().is_ok_and(|w| p["id"] == w))
}

fn folder_of<'a>(all: &'a Value, wanted: &str) -> Option<&'a Value> {
    list(all).find(|f| wanted.is_empty() || s(&f["path"]).trim_end_matches('/') == wanted.trim_end_matches('/'))
}

fn purpose(person: i64, kind: Kind) -> String {
    format!("library/{person}/{}", kind.name())
}

impl App {
    async fn library(&self, r: &Reach, method: Method, path: &str, query: &[(&str, &str)], body: Option<&Value>) -> Res<Value> {
        let text = self.library_says(r, method, path, query, body, (Duration::from_secs(12), 8 << 20)).await?;
        let v = serde_json::from_slice(&text).unwrap_or(Value::Null);
        if v.is_null() { Err(r.stranger()) } else { Ok(v) }
    }

    /// What a server answers, within so much time and so many bytes, once it isn't a refusal.
    pub(crate) async fn library_says(
        &self,
        r: &Reach,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        (time, most): (Duration, usize),
    ) -> Res<Vec<u8>> {
        let label = r.kind.label();
        let url = Url::parse(&format!("{}/{path}", r.server.url.trim_end_matches('/')))
            .map_err(|_| Fail::bad("Enter an address starting with http:// or https://."))?;
        let mut ask = self
            .net
            .to(r.trust, &url)
            .map_err(Fail::bad)?
            .request(method, url)
            .query(query)
            .header("X-Api-Key", &r.server.key)
            .timeout(time);
        if let Some(b) = body {
            ask = ask.json(b);
        }
        let private =
            if r.trust == Trust::Person { " If it's on a private network, an administrator has to approve its name first." } else { "" };
        let answer = ask.send().await.map_err(|e| Fail::new(502, format!("{label} can't be reached.{private}")).detail(e.without_url()))?;
        let status = answer.status().as_u16();
        let text = net::read(answer, most)
            .await
            .map_err(|e| Fail::new(502, format!("{label} stopped answering, or its answer was far too long.")).detail(e))?;
        match status {
            200..300 => Ok(text),
            401 | 403 => Err(Fail::new(502, format!("{label} doesn't accept the key."))),
            404 => Err(Fail::new(404, format!("{label} doesn't know that."))),
            _ => {
                let v: Value = serde_json::from_slice(&text).unwrap_or_default();
                // Both write why in the answer; Sonarr and Radarr as a list with one entry per fault.
                let first = v.get(0).unwrap_or(&v);
                let why = [&first["errorMessage"], &first["message"]]
                    .into_iter()
                    .find_map(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(200)
                    .collect::<String>();
                Err(Fail::new(
                    502,
                    if why.is_empty() { format!("{label} couldn't do that ({status}).") } else { format!("{label} says: {why}") },
                ))
            }
        }
    }

    fn shared_server(&self, kind: Kind) -> Option<Reach> {
        // The previous version called it "seer", and an import brings those names along.
        let name = if kind == Kind::Seerr { "seer" } else { kind.name() };
        let get = |what: &str| self.setting(&format!("{name}_{what}"));
        let server = Server {
            url: get("url")?,
            key: get("api_key")?,
            profile: get("profile").unwrap_or_default(),
            folder: get("folder").unwrap_or_default(),
            available: get("available").unwrap_or_default(),
        };
        Some(Reach { kind, server, trust: Trust::Admin })
    }

    async fn own_server(&self, person: i64, kind: Kind) -> Res<Option<Reach>> {
        let row = self.db.row("SELECT secret FROM link WHERE person = ? AND service = ?", &vals![person, kind.name()]).await?;
        let server = row.and_then(|r| self.vault.open(&purpose(person, kind), r.text(0))).and_then(|t| serde_json::from_str(&t).ok());
        Ok(server.map(|server| Reach { kind, server, trust: Trust::Person }))
    }

    /// Someone's own server, or for an administrator the shared one.
    pub(crate) async fn server(&self, u: &User, kind: Kind) -> Res<Option<Reach>> {
        Ok(match self.own_server(u.id, kind).await? {
            None if u.admin => self.shared_server(kind),
            own => own,
        })
    }

    pub async fn own_servers(&self, u: &User) -> Res<Vec<Own>> {
        let mut out = vec![];
        for kind in Kind::ALL {
            if let Some(Reach { server, .. }) = self.own_server(u.id, kind).await? {
                out.push(Own { kind, url: server.url, profile: server.profile, folder: server.folder, available: server.available });
            }
        }
        Ok(out)
    }

    /// The kinds of server someone can send titles to.
    pub async fn servers_of(&self, u: &User) -> Res<Vec<Kind>> {
        let mut out = vec![];
        for kind in Kind::ALL {
            if self.server(u, kind).await?.is_some() {
                out.push(kind);
            }
        }
        Ok(out)
    }

    /// Sends several titles, and says of each what became of it. One that fails doesn't stop the rest.
    pub async fn send_all(self: &Arc<Self>, u: &User, kind: Kind, titles: &[i64]) -> Res<Vec<Sent>> {
        if titles.len() > 300 {
            return Err(Fail::bad("That's more than 300 titles at once."));
        }
        let mut out = vec![];
        // A few at a time: the server looks each one up elsewhere, and is often a small machine.
        for part in titles.chunks(4) {
            let mut work = JoinSet::new();
            for (i, title) in part.iter().copied().enumerate() {
                let (app, u) = (self.clone(), u.clone());
                work.spawn(async move { (i, title, app.send_to(&u, kind, title).await) });
            }
            let mut some = vec![];
            while let Some(Ok((i, title, r))) = work.join_next().await {
                let (done, said) = r.map_or_else(|f| (false, f.message), |s| (true, s));
                some.push((i, Sent { title, done, said }));
            }
            some.sort_by_key(|s| s.0);
            out.extend(some.into_iter().map(|s| s.1));
        }
        Ok(out)
    }

    async fn choices(&self, r: &Reach) -> Res<Choices> {
        if r.kind == Kind::Seerr {
            // Its status page answers without a key, so something that needs one is asked too.
            let v = self.library(r, Method::GET, "api/v1/status", &[], None).await?;
            self.library(r, Method::GET, "api/v1/auth/me", &[], None).await?;
            return Ok(Choices { version: s(&v["version"]), ..Default::default() });
        }
        let v = self.library(r, Method::GET, "api/v3/system/status", &[], None).await?;
        if v["appName"].as_str().is_some_and(|n| n != r.kind.label()) {
            return Err(Fail::bad(format!("That address leads to {}, not {}.", s(&v["appName"]), r.kind.label())));
        }
        let names = |v: &Value, field: &str| list(v).map(|x| s(&x[field])).collect::<Vec<_>>();
        let profiles = self.library(r, Method::GET, "api/v3/qualityprofile", &[], None).await?;
        let folders = self.library(r, Method::GET, "api/v3/rootfolder", &[], None).await?;
        let (Server { profile, folder, .. }, chosen) =
            (&r.server, |v: Option<&Value>, field: &str, or: &String| v.map_or(or.clone(), |v| s(&v[field])));
        Ok(Choices {
            version: s(&v["version"]),
            // One that is no longer there is given as it was saved, so that someone can see what went.
            profile: chosen(profile_of(&profiles, profile).filter(|_| !profile.is_empty()), "name", profile),
            folder: chosen(folder_of(&folders, folder).filter(|_| !folder.is_empty()), "path", folder),
            profiles: names(&profiles, "name"),
            folders: names(&folders, "path"),
        })
    }

    /// Asks a server what there is to choose from before anything is saved. An empty key stands for
    /// the saved one, which only goes to the address it was saved for.
    pub async fn choices_at(&self, u: &User, kind: Kind, shared: bool, mut server: Server) -> Res<Choices> {
        let (old, trust) = if shared {
            u.needs_admin()?;
            (self.shared_server(kind), Trust::Admin)
        } else {
            (self.own_server(u.id, kind).await?, Trust::Person)
        };
        server.fill(old)?;
        self.choices(&Reach { kind, server, trust }).await
    }

    /// Asks a shared server what it is. None when it isn't set up.
    pub async fn test_shared(&self, kind: Kind) -> Option<Res<Choices>> {
        Some(self.choices(&self.shared_server(kind)?).await)
    }

    /// Saves someone's own server once it has answered. An empty key keeps the one there is.
    pub async fn save_server(&self, u: &User, kind: Kind, mut server: Server) -> Res<Choices> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("Servers can't be connected on a rehearsal copy."));
        }
        server.fill(self.own_server(u.id, kind).await?)?;
        for v in [&server.url, &server.key, &server.profile, &server.folder] {
            if v.len() > 500 || v.contains(char::is_control) {
                return Err(Fail::bad("One of those is too long, or has a line break in it."));
            }
        }
        if !server.available.is_empty() && !AVAILABLE.iter().any(|a| a.0 == server.available) {
            return Err(Fail::bad("Films can be fetched once they are announced, inCinemas or released."));
        }
        let r = Reach { kind, server, trust: Trust::Person };
        let choices = self.choices(&r).await?;
        for (value, all, what) in
            [(&r.server.profile, &choices.profiles, "quality profile"), (&r.server.folder, &choices.folders, "folder")]
        {
            if !value.is_empty() && !all.contains(value) {
                return Err(Fail::bad(format!("{} has no {what} called \"{value}\". It has: {}.", kind.label(), all.join(", "))));
            }
        }
        let secret = self.vault.seal(&purpose(u.id, kind), &serde_json::to_string(&r.server).unwrap_or_default());
        let columns = ["person", "service", "remote", "name", "secret", "expires", "progress", "synced", "lists"];
        let sql = self.db.dialect().upsert("link", &columns[..2], &columns, 1);
        self.db.run(Stmt::new(sql, vals![u.id, kind.name(), "", &r.server.url, secret, 0, "", now(), 0])).await?;
        self.shelves.forget(u.id, kind);
        Ok(choices)
    }

    pub async fn remove_server(&self, u: &User, kind: Kind) -> Res<()> {
        self.db.run(Stmt::new("DELETE FROM link WHERE person = ? AND service = ?", vals![u.id, kind.name()])).await?;
        self.shelves.forget(u.id, kind);
        Ok(())
    }

    /// A title's kind, name and number at the service a server goes by.
    async fn known_as(&self, kind: Kind, title: i64) -> Res<(bool, String, Option<String>)> {
        let source = if kind == Kind::Sonarr { "tvdb" } else { "tmdb" };
        let sql = "SELECT t.movie, t.name, (SELECT MIN(r.ref) FROM title_ref r WHERE r.title = t.id AND r.source = ? AND r.movie = t.movie) FROM title t WHERE t.id = ?";
        let mut r = self.db.row(sql, &vals![source, title]).await?.ok_or_else(|| Fail::missing("title"))?;
        let number = Some(r.text(2).to_string()).filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        Ok((r.flag(0), r.take(1), number))
    }

    async fn has(&self, r: &Reach, movie: bool, number: &str) -> Res<bool> {
        let v = match r.kind {
            Kind::Sonarr => self.library(r, Method::GET, "api/v3/series", &[("tvdbId", number)], None).await?,
            Kind::Radarr => self.library(r, Method::GET, "api/v3/movie", &[("tmdbId", number)], None).await?,
            Kind::Seerr => {
                let path = format!("api/v1/{}/{number}", if movie { "movie" } else { "tv" });
                // 1 is "unknown", which is what a title nobody asked for has.
                return Ok(self.library(r, Method::GET, &path, &[], None).await?["mediaInfo"]["status"].as_i64().is_some_and(|n| n > 1));
            }
        };
        Ok(list(&v).next().is_some())
    }

    /// Which of someone's servers could take a title, and whether each has it already.
    pub async fn standings(&self, u: &User, title: i64) -> Res<Vec<Standing>> {
        let mut out = vec![];
        for kind in Kind::ALL {
            let Some(r) = self.server(u, kind).await? else { continue };
            let (movie, _, number) = self.known_as(kind, title).await?;
            let (true, Some(number)) = (kind.takes(movie), number) else { continue };
            let there = self.has(&r, movie, &number).await.inspect_err(Fail::log).ok();
            out.push(Standing { kind, there });
        }
        Ok(out)
    }

    /// Sends a title to one of someone's servers.
    pub async fn send_to(&self, u: &User, kind: Kind, title: i64) -> Res<String> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("This is a rehearsal copy, so nothing is sent to other servers."));
        }
        let label = kind.label();
        let r = self.server(u, kind).await?.ok_or_else(|| Fail::bad(format!("{label} isn't connected.")))?;
        let (movie, name, number) = self.known_as(kind, title).await?;
        let number = number
            .filter(|_| kind.takes(movie))
            .ok_or_else(|| Fail::bad(format!("{label} can't take {name}: it isn't known by a number it understands.")))?;
        if self.has(&r, movie, &number).await? {
            self.shelves.add(u, &r, movie, number);
            return Ok(format!("{name} is on {label} already."));
        }
        if kind == Kind::Seerr {
            let mut ask = json!({"mediaType": if movie { "movie" } else { "tv" }, "mediaId": number.parse::<i64>().unwrap_or(0)});
            if !movie {
                ask["seasons"] = json!("all");
            }
            self.library(&r, Method::POST, "api/v1/request", &[], Some(&ask)).await?;
            self.shelves.add(u, &r, movie, number);
            return Ok(format!("Asked Seerr for {name}."));
        }
        let (what, term) = if movie { ("movie", format!("tmdb:{number}")) } else { ("series", format!("tvdb:{number}")) };
        let found = self.library(&r, Method::GET, &format!("api/v3/{what}/lookup"), &[("term", &term)], None).await?;
        let mut add =
            list(&found).next().cloned().filter(Value::is_object).ok_or_else(|| Fail::bad(format!("{label} doesn't know {name}.")))?;
        let profiles = self.library(&r, Method::GET, "api/v3/qualityprofile", &[], None).await?;
        let folders = self.library(&r, Method::GET, "api/v3/rootfolder", &[], None).await?;
        let (Some(profile), Some(folder)) = (profile_of(&profiles, &r.server.profile), folder_of(&folders, &r.server.folder)) else {
            return Err(Fail::bad(format!("{label} no longer has the quality profile or folder that was chosen for it.")));
        };
        add["qualityProfileId"] = profile["id"].clone();
        add["rootFolderPath"] = folder["path"].clone();
        add["monitored"] = json!(true);
        if movie {
            let when = r.server.available.as_str();
            add["minimumAvailability"] = json!(if when.is_empty() { "released" } else { when });
            add["addOptions"] = json!({"searchForMovie": true});
        } else {
            add["seasonFolder"] = json!(true);
            add["addOptions"] = json!({"searchForMissingEpisodes": true});
        }
        self.library(&r, Method::POST, &format!("api/v3/{what}"), &[], Some(&add)).await?;
        self.shelves.add(u, &r, movie, number);
        Ok(format!("Added {name} to {label}."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_key_only_goes_to_its_own_address() {
        let reach = |url: &str| Reach {
            kind: Kind::Sonarr,
            server: Server { url: url.into(), key: "k".into(), ..Default::default() },
            trust: Trust::Admin,
        };
        let typed = |url: &str| Server { url: url.into(), ..Default::default() };
        let mut same = typed(" http://a.test/ ");
        assert!(same.fill(Some(reach("http://a.test"))).is_ok() && same.key == "k");
        assert!(typed("http://b.test").fill(Some(reach("http://a.test"))).is_err());
        assert!(typed("").fill(Some(reach(""))).is_err() && typed("http://a.test").fill(None).is_err());
    }

    #[test]
    fn what_was_chosen_is_found_by_name_and_by_the_old_number() {
        let all = json!([{"id": 1, "name": "Any"}, {"id": 4, "name": "HD"}]);
        for (wanted, name) in [("", "Any"), ("HD", "HD"), ("4", "HD")] {
            assert_eq!(profile_of(&all, wanted).unwrap()["name"], name);
        }
        assert!(profile_of(&all, "SD").is_none());
        assert!(folder_of(&json!([{"path": "/tv/"}]), "/tv").is_some());
    }
}
