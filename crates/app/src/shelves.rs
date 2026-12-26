//! What someone's Sonarr, Radarr and Seerr have, so that a whole calendar can say it of each title.
//!
//! Each server is asked for everything at once and the answer is kept for a few minutes. A page is
//! never kept waiting for it: it is drawn with what is known, and asks for the rest afterwards.

use crate::{
    App,
    auth::User,
    calendar::Card,
    error::{Fail, Res},
    ids::now,
    libraries::{Kind, Reach, Standing},
    net::Trust,
};
use reqwest::Method;
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};

/// How long an answer is good for, and how long a server that didn't give one is left alone.
const GOOD: i64 = 300;
const ALONE: i64 = 60;

/// A long list of everything can take a small machine a while. Only the numbers in it are kept.
const PATIENCE: (Duration, usize) = (Duration::from_secs(40), 64 << 20);

/// Whether it's a film, and its number where the server looks titles up.
type Number = (bool, String);

#[derive(Clone)]
struct Shelf {
    url: String,
    at: i64,
    /// None when it didn't answer.
    has: Option<Arc<HashSet<Number>>>,
}

/// By person, or 0 for the servers administrators share.
#[derive(Default)]
pub struct Shelves(Mutex<HashMap<(i64, Kind), Shelf>>);

fn owner(u: &User, r: &Reach) -> i64 {
    if r.trust == Trust::Admin { 0 } else { u.id }
}

impl Shelves {
    fn with<T>(&self, f: impl FnOnce(&mut HashMap<(i64, Kind), Shelf>) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn forget(&self, person: i64, kind: Kind) {
        self.with(|m| m.remove(&(person, kind)));
    }

    /// Notes a title that has just been sent.
    pub fn add(&self, u: &User, r: &Reach, movie: bool, number: String) {
        self.with(|m| {
            if let Some(has) = m.get_mut(&(owner(u, r), r.kind)).and_then(|s| s.has.as_mut()) {
                Arc::make_mut(has).insert((movie, number));
            }
        });
    }

    fn get(&self, u: &User, r: &Reach) -> Option<Shelf> {
        self.with(|m| m.get(&(owner(u, r), r.kind)).filter(|s| s.url == r.server.url).cloned())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    tvdb_id: Option<i64>,
    tmdb_id: Option<i64>,
    media_type: Option<String>,
    status: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Media {
    results: Vec<Entry>,
}

impl App {
    async fn read_shelf(&self, r: &Reach) -> Res<HashSet<Number>> {
        let read = async |path: &str, query: &[(&str, &str)]| self.library_says(r, Method::GET, path, query, None, PATIENCE).await;
        let strange = |e: serde_json::Error| r.stranger().detail(e);
        if r.kind != Kind::Seerr {
            let movie = r.kind == Kind::Radarr;
            let all: Vec<Entry> =
                serde_json::from_slice(&read(if movie { "api/v3/movie" } else { "api/v3/series" }, &[]).await?).map_err(strange)?;
            let number = |e: Entry| if movie { e.tmdb_id } else { e.tvdb_id };
            return Ok(all.into_iter().filter_map(number).map(|n| (movie, n.to_string())).collect());
        }
        let (mut out, mut from) = (HashSet::new(), 0);
        // It gives them a page at a time. The limit is for one that never says it's done.
        while from < 50_000 {
            let page = read("api/v1/media", &[("take", "500"), ("skip", &from.to_string())]).await?;
            let page: Media = serde_json::from_slice(&page).map_err(strange)?;
            if page.results.is_empty() {
                break;
            }
            from += page.results.len();
            // 1 is "unknown", which is what a title nobody asked for has.
            let asked = page.results.into_iter().filter(|e| e.status.as_ref().and_then(|s| s.as_i64()).is_some_and(|s| s > 1));
            out.extend(asked.filter_map(|e| Some((e.media_type.as_deref() == Some("movie"), e.tmdb_id?.to_string()))));
        }
        Ok(out)
    }

    /// Says of each card which of someone's servers could take it and whether it's there. Unless it
    /// may `wait`, no server is asked: then it goes by the last answer, or by nothing being there.
    /// Returns whether everything it said is recent.
    pub async fn shelve(&self, u: &User, cards: &mut [Card], wait: bool) -> Res<bool> {
        if self.cfg.rehearsal || cards.is_empty() {
            return Ok(true);
        }
        let mut servers = vec![];
        for kind in Kind::ALL {
            servers.extend(self.server(u, kind).await?);
        }
        if servers.is_empty() {
            return Ok(true);
        }
        let mut ids: Vec<i64> = cards.iter().map(|c| c.title).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut numbers: HashMap<(i64, bool), Vec<Number>> = HashMap::new();
        for mut r in
            self.about("SELECT title, movie, ref, source FROM title_ref WHERE title IN ({}) AND source IN ('tvdb', 'tmdb')", &ids).await?
        {
            let movie = r.flag(1);
            numbers.entry((r.int(0), r.text(3) == "tvdb")).or_default().push((movie, r.take(2)));
        }
        let mut recent = true;
        for r in &servers {
            let known = self.shelves.get(u, r);
            let fresh = known.as_ref().is_some_and(|s| now() - s.at < if s.has.is_some() { GOOD } else { ALONE });
            let shelf = if fresh || !wait {
                recent &= fresh;
                known
            } else {
                let has = self.read_shelf(r).await.inspect_err(Fail::log).ok().map(Arc::new);
                let s = Shelf { url: r.server.url.clone(), at: now(), has };
                self.shelves.with(|m| m.insert((owner(u, r), r.kind), s.clone()));
                Some(s)
            };
            for c in cards.iter_mut().filter(|c| r.kind.takes(c.movie)) {
                let Some(numbers) = numbers.get(&(c.title, r.kind == Kind::Sonarr)) else { continue };
                let on = |has: &Arc<HashSet<Number>>| numbers.iter().any(|n| n.0 == c.movie && has.contains(n));
                let there = shelf.as_ref().map_or(Some(false), |s| s.has.as_ref().map(on));
                c.servers.push(Standing { kind: r.kind, there });
            }
        }
        Ok(recent)
    }
}
