//! Putting what someone marks as watching on their own watchlist at a service they linked.
//!
//! This is the only thing the app ever changes at a service, and only for people who switch it on.
//! What the app added comes off again when it leaves Distrakt. What was there before is never
//! touched. Simkl has no plain watchlist but one status per title, and taking a title out or
//! moving it can change the history kept with it. So there, titles are only ever added, and only
//! ones that aren't in the person's library at all.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    links::Service,
    sources::{ask, json, list, n, s},
    titles::marks,
};
use distrakkl_store::{Stmt, vals};
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Everything someone follows, with the films they intend to watch and what they put off: a
/// watchlist is for what someone means to see one day.
const WANTED: &str = "SELECT title FROM tracked WHERE person = ? AND state <> 'dismissed' UNION SELECT title FROM to_watch WHERE person = ? UNION SELECT title FROM backlog WHERE person = ?";

/// A title as services know it: by their own number, or by one they share.
struct Known {
    title: i64,
    movie: bool,
    refs: HashMap<String, String>,
}

impl Known {
    /// How to name it to `service`: by its own number alone when that is known, since that can
    /// only mean one title.
    fn ids(&self, service: &str) -> Value {
        let number = |v: &String| v.parse::<i64>().map_or(json!(v), |n| json!(n));
        if let Some(own) = self.refs.get(service) {
            return json!({ service: number(own) });
        }
        ["tmdb", "tvdb", "imdb"]
            .iter()
            .filter_map(|k| Some((k.to_string(), number(self.refs.get(*k)?))))
            .collect::<serde_json::Map<_, _>>()
            .into()
    }

    /// The same with its kind, the way Trakt and Simkl group what they're sent.
    fn kind(&self) -> &'static str {
        if self.movie { "movies" } else { "shows" }
    }
}

/// The numbers of everything in a Simkl library, whatever its status there.
fn library(all: &Value) -> HashSet<(bool, String, String)> {
    let mut out = HashSet::new();
    for (group, movie) in [("shows", false), ("anime", false), ("movies", true)] {
        for i in list(&all[group]) {
            let ids = &i[if movie { "movie" } else { "show" }]["ids"];
            for (k, v) in ids.as_object().into_iter().flatten() {
                let k = if k == "simkl_id" { "simkl" } else { k };
                out.insert((movie, k.to_string(), s(v)));
            }
        }
    }
    out
}

impl App {
    /// Switches it on or off. Turning it on at Simkl takes a permission that only the person can
    /// give there, so that goes through linking.
    pub async fn set_watchlist(&self, u: &User, service: Service, on: bool) -> Res<()> {
        if on && self.cfg.rehearsal {
            return Err(Fail::bad("Nothing is changed at other services from a rehearsal copy."));
        }
        if on && service == Service::Simkl {
            return Err(Fail::bad("Simkl has to ask you for permission first. Switch it on in a browser, under Linked accounts."));
        }
        let sql = "UPDATE link SET lists = ? WHERE person = ? AND service = ?";
        if self.db.run(Stmt::new(sql, vals![on, u.id, service.name()])).await? == 0 {
            // MySQL can be set up not to count a row that already said so.
            let there = self.db.count("SELECT COUNT(*) FROM link WHERE person = ? AND service = ?", &vals![u.id, service.name()]).await?;
            if there == 0 {
                return Err(Fail::bad(format!("Link your {} account first.", service.label())));
            }
        }
        if on {
            self.run_soon("Watchlists").await?;
        }
        Ok(())
    }

    /// Brings everyone's watchlists up to date with Distrakt.
    pub async fn send_watchlists(&self) -> Res<String> {
        if self.cfg.rehearsal {
            return Ok("Nothing to do".into());
        }
        let links = self.db.rows("SELECT person, service FROM link WHERE lists = 1 AND secret <> ''", &[]).await?;
        let (mut added, mut removed, mut failed) = (0, 0, 0);
        for l in &links {
            let Some(service) = Service::parse(l.text(1)) else { continue };
            // One person's trouble is no reason to skip the others.
            match self.send_watchlist(l.int(0), service).await {
                Ok((a, r)) => (added, removed) = (added + a, removed + r),
                Err(f) => {
                    if service == Service::Tmdb && f.status == 424 {
                        // They took the permission back there. Kept without a login, so that they're told.
                        let sql = "UPDATE link SET secret = '' WHERE person = ? AND service = 'tmdb'";
                        self.db.run(Stmt::new(sql, vals![l.int(0)])).await?;
                    }
                    f.log();
                    failed += 1;
                }
            }
        }
        if failed > 0 {
            return Err(Fail::new(502, format!("{failed} of {} watchlists couldn't be brought up to date.", links.len())));
        }
        Ok(if added + removed == 0 { "Nothing to do".into() } else { format!("Added {added} titles to watchlists and removed {removed}") })
    }

    async fn send_watchlist(&self, person: i64, service: Service) -> Res<(usize, usize)> {
        let wanted: HashSet<i64> = self.db.rows(WANTED, &vals![person, person, person]).await?.iter().map(|r| r.int(0)).collect();
        let sql = "SELECT title, ours FROM listed WHERE person = ? AND service = ?";
        let listed: HashMap<i64, bool> =
            self.db.rows(sql, &vals![person, service.name()]).await?.iter().map(|r| (r.int(0), r.flag(1))).collect();
        let new: Vec<i64> = wanted.iter().filter(|t| !listed.contains_key(t)).copied().collect();
        let gone: Vec<i64> = listed.keys().filter(|t| !wanted.contains(t)).copied().collect();
        if new.is_empty() && gone.is_empty() {
            return Ok((0, 0));
        }
        let login = self.login_for(person, service).await?;
        let (new, gone) = (self.known_by(&new).await?, self.known_by(&gone).await?);
        let mut removed = 0;
        for k in &gone {
            if listed[&k.title] && service != Service::Simkl {
                self.list_one(person, service, &login, k, false).await?;
                removed += 1;
            }
            let sql = "DELETE FROM listed WHERE person = ? AND service = ? AND title = ?";
            self.db.run(Stmt::new(sql, vals![person, service.name(), k.title])).await?;
        }
        let mut added = 0;
        if service == Service::Simkl && !new.is_empty() {
            let there = self.simkl_library(person, &login).await?;
            let new: (Vec<Known>, Vec<Known>) =
                new.into_iter().partition(|k| k.refs.iter().any(|(s, r)| there.contains(&(k.movie, s.clone(), r.clone()))));
            for k in &new.0 {
                self.note_listed(person, service, k.title, false).await?;
            }
            for part in new.1.chunks(50) {
                let mut body = json!({"shows": [], "movies": []});
                for k in part {
                    let item = json!({"to": "plantowatch", "ids": k.ids("simkl")});
                    body[k.kind()].as_array_mut().expect("made just above").push(item);
                }
                self.simkl_send("sync/add-to-list", &body, &login).await?;
                for k in part {
                    self.note_listed(person, service, k.title, true).await?;
                }
                added += part.len();
            }
            return Ok((added, removed));
        }
        for k in &new {
            let ours = self.list_one(person, service, &login, k, true).await?;
            // Written down one by one: if it stops half-way, the rest is done next time.
            self.note_listed(person, service, k.title, ours).await?;
            added += usize::from(ours);
        }
        Ok((added, removed))
    }

    async fn note_listed(&self, person: i64, service: Service, title: i64, ours: bool) -> Res<()> {
        let sql = self.db.dialect().upsert("listed", &["person", "service", "title"], &["person", "service", "title", "ours"], 1);
        self.db.run(Stmt::new(sql, vals![person, service.name(), title, ours])).await?;
        Ok(())
    }

    async fn known_by(&self, titles: &[i64]) -> Res<Vec<Known>> {
        let mut all: HashMap<i64, Known> = titles.iter().map(|t| (*t, Known { title: *t, movie: false, refs: HashMap::new() })).collect();
        for part in titles.chunks(self.db.max_values().min(500)) {
            let args: Vec<_> = part.iter().map(|t| (*t).into()).collect();
            let sql = format!("SELECT id, movie FROM title WHERE id IN ({})", marks(part.len()));
            for r in self.db.rows(&sql, &args).await? {
                all.entry(r.int(0)).and_modify(|k| k.movie = r.flag(1));
            }
            // One title can have several numbers at a service. The oldest is the one to go by.
            let sql =
                format!("SELECT title, source, MIN(ref) FROM title_ref WHERE title IN ({}) GROUP BY title, source", marks(part.len()));
            for r in self.db.rows(&sql, &args).await? {
                all.entry(r.int(0)).and_modify(|k| drop(k.refs.insert(r.text(1).into(), r.text(2).into())));
            }
        }
        Ok(all.into_values().collect())
    }

    /// Puts one title on a plain watchlist or takes it off. True when that changed the list, so
    /// false for one that was on it already or that the service doesn't know.
    async fn list_one(&self, person: i64, service: Service, login: &str, k: &Known, on: bool) -> Res<bool> {
        if service == Service::Tmdb {
            let Some(id) = k.refs.get("tmdb").and_then(|r| r.parse::<i64>().ok()) else { return Ok(false) };
            let r = self.db.row("SELECT remote FROM link WHERE person = ? AND service = 'tmdb'", &vals![person]).await?;
            let account = r.map(|mut r| r.take(0)).unwrap_or_default();
            let body = json!({"media_type": if k.movie { "movie" } else { "tv" }, "media_id": id, "watchlist": on});
            let v = self.tmdb_v(Method::POST, &format!("3/account/{account}/watchlist"), Some(login), &body).await?;
            // 1 is "added". One that was listed already answers 12, and one it doesn't know 34.
            return Ok(v["status_code"] == 1);
        }
        let ids = k.ids("trakt");
        if ids.as_object().is_none_or(|o| o.is_empty()) {
            return Ok(false);
        }
        let body = json!({ k.kind(): [{ "ids": ids }] });
        let v = self.trakt_send(if on { "sync/watchlist" } else { "sync/watchlist/remove" }, &body, login).await?;
        Ok(n(&v["added"][k.kind()]).unwrap_or(0) > 0)
    }

    async fn trakt_send(&self, path: &str, body: &Value, login: &str) -> Res<Value> {
        let id = self.trakt_id()?;
        let r = ask(&self.paces.trakt, "Trakt", || {
            self.net
                .trusted()
                .post(format!("{}/{path}", crate::sources::trakt::API))
                .header("trakt-api-version", "2")
                .header("trakt-api-key", &id)
                .bearer_auth(login)
                .json(body)
        })
        .await?;
        json(r, "Trakt").await
    }

    async fn simkl_library(&self, person: i64, login: &str) -> Res<HashSet<(bool, String, String)>> {
        let there = library(&self.simkl("sync/all-items", &[], login).await?);
        // An empty answer for someone with a history there is a fault. Acting on it could move
        // titles they have finished.
        if there.is_empty() && self.db.count("SELECT COUNT(*) FROM play WHERE person = ? AND service = 'simkl'", &vals![person]).await? > 0
        {
            return Err(Fail::new(502, "Simkl isn't answering properly. Try again later.").detail("an empty library"));
        }
        Ok(there)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_is_named_by_the_surest_number() {
        let k = |refs: &[(&str, &str)]| Known {
            title: 1,
            movie: false,
            refs: refs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        };
        let all = k(&[("trakt", "7"), ("tmdb", "8"), ("imdb", "tt9")]);
        assert_eq!(all.ids("trakt"), json!({"trakt": 7}));
        assert_eq!(all.ids("simkl"), json!({"tmdb": 8, "imdb": "tt9"}));
        assert_eq!(k(&[]).ids("trakt"), json!({}));
    }

    #[test]
    fn a_library_is_known_by_every_number_in_it() {
        let l = library(&json!({
            "shows": [{"status": "completed", "show": {"ids": {"simkl": 5, "tmdb": "60"}}}],
            "movies": [{"status": "dropped", "movie": {"ids": {"simkl_id": 6}}}]
        }));
        assert!(l.contains(&(false, "tmdb".into(), "60".into())) && l.contains(&(true, "simkl".into(), "6".into())));
        assert!(library(&Value::Null).is_empty());
    }
}
