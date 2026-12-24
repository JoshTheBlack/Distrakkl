//! Reading what people have watched from the services they linked.
//!
//! A pass is started by the person's own visit, at most once an hour. The first one reads
//! everything; later ones ask a service what changed and read only that.
//!
//! Silence is never taken for removal: a play goes only when a service lists a title without it,
//! or lists everything it has without the title. A read that failed or came back empty removes
//! nothing.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    ids::now,
    links::Service,
    sources::{json, list, moment, n, s},
    titles::{Facts, Found},
};
use distrakkl_store::{Stmt, Val, vals};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

const EVERY: i64 = 3_600;
const PAGE: usize = 250;
/// How many pages are asked for without a pause.
const AT_ONCE: usize = 150;
/// Some services write a date long ago for "watched, but nobody knows when".
const NO_DATE_BEFORE: i64 = 946_684_800;

/// One viewing, as a service told it.
struct Play {
    title: Found,
    season: i64,
    number: i64,
    at: i64,
    /// The service's own name for it.
    id: String,
}

type Counts = BTreeMap<String, i64>;

/// What a pass leaves for the next one.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Progress {
    /// Trakt's word on when anything last changed, and how often each title was played.
    gate: Value,
    counts: Counts,
    /// How much was asked for so far this time.
    #[serde(skip)]
    asked: usize,
    /// Where a first read that was cut short goes on: up to which moment, and which page of it.
    resume: Option<(String, usize)>,
}

pub type Turns = HashMap<(i64, Service), Arc<tokio::sync::Mutex<()>>>;

/// How far a read is, in words for the person whose it is.
#[derive(Clone)]
pub struct Reading {
    pub busy: bool,
    pub says: String,
}

/// Says that a read ended, whatever ended it. Without that, one that broke would be shown as going on
/// for good, and none could be started again.
struct Busy<'a>(&'a App, i64, Service);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        let mut all = self.0.reading.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = all.get_mut(&(self.1, self.2)).filter(|r| r.busy) {
            *r = Reading { busy: false, says: "Reading stopped unexpectedly. Try it again.".into() };
        }
    }
}

impl App {
    /// Starts reading someone's history if it's due, and waits a moment for it, because usually
    /// there is little to read and the page can then show it.
    pub async fn read_history_soon(self: &Arc<Self>, u: &User) -> Res<()> {
        // A copy has to leave the logins alone: using one here could end it for the real app.
        if self.cfg.rehearsal || u.seen_by.is_some() {
            return Ok(());
        }
        let sql = "SELECT service FROM link WHERE person = ? AND synced < ? AND secret <> '' AND service IN ('trakt', 'simkl')";
        let due = self.db.rows(sql, &vals![u.id, now() - EVERY]).await?;
        let mut work = tokio::task::JoinSet::new();
        for service in due.iter().filter_map(|r| Service::parse(r.text(0))) {
            let (app, person) = (self.clone(), u.id);
            work.spawn(async move { app.read_history(person, service, false).await });
        }
        // Dropping the set would stop the reading, so it moves to a task of its own.
        let wait = tokio::spawn(async move { while work.join_next().await.is_some() {} });
        let _ = tokio::time::timeout(Duration::from_millis(2_500), wait).await;
        Ok(())
    }

    /// Starts reading everything again, for when what's here doesn't match the service. That it's
    /// wanted is written down first, so that it still happens if the app is stopped halfway.
    pub async fn read_all_again(self: &Arc<Self>, person: i64, service: Service) -> Res<()> {
        let sql = "UPDATE link SET synced = 0, progress = '{}' WHERE person = ? AND service = ?";
        if self.db.run(Stmt::new(sql, vals![person, service.name()])).await? == 0 {
            return Err(Fail::missing("link"));
        }
        self.reading_says(person, service, "Starting", true);
        let app = self.clone();
        tokio::spawn(async move { app.read_history(person, service, true).await });
        Ok(())
    }

    fn reading_says(&self, person: i64, service: Service, says: impl Into<String>, busy: bool) {
        self.reading.lock().unwrap_or_else(|e| e.into_inner()).insert((person, service), Reading { busy, says: says.into() });
    }

    async fn read_history(&self, person: i64, service: Service, claimed: bool) {
        {
            // Dropped before anything is waited for.
            let mut all = self.reading.lock().unwrap_or_else(|e| e.into_inner());
            if !claimed && all.get(&(person, service)).is_some_and(|r| r.busy) {
                return;
            }
            all.insert((person, service), Reading { busy: true, says: "Starting".into() });
        }
        let _busy = Busy(self, person, service);
        // Two at once would do everything twice.
        let turn = self.turns.lock().unwrap_or_else(|e| e.into_inner()).entry((person, service)).or_default().clone();
        let _turn = turn.lock().await;
        let started = now();
        let mut read = self.read_service(person, service).await;
        if read.as_ref().is_err_and(|f| f.status == 424) {
            // Services end a login before its time now and then, such as when another app renewed
            // it. Renewing says for certain whether it still counts.
            let sql = "UPDATE link SET expires = 0 WHERE person = ? AND service = ? AND secret <> '' AND expires > 0";
            if self.db.run(Stmt::new(sql, vals![person, service.name()])).await.is_ok_and(|n| n > 0) {
                read = self.read_service(person, service).await;
            }
        }
        let seconds = now() - started;
        let said = match read {
            Ok(changed) => {
                tracing::info!(person, service = service.name(), seconds, "history read; {changed} plays changed");
                let took = if seconds > 2 { format!(" It took {}.", crate::web::admin::span(seconds)) } else { String::new() };
                match changed {
                    0 => format!("Read. Nothing had changed.{took}"),
                    1 => format!("Read. 1 play changed.{took}"),
                    n => format!("Read. {} plays changed.{took}", crate::web::calendar::number(n)),
                }
            }
            Err(f) => {
                let said = f.message.clone();
                f.log();
                // Tried again in ten minutes, not on the very next page.
                let sql = "UPDATE link SET synced = ? WHERE person = ? AND service = ? AND synced > 0";
                let _ = self.db.run(Stmt::new(sql, vals![now() - EVERY + 600, person, service.name()])).await;
                format!("Reading stopped: {said}")
            }
        };
        self.reading_says(person, service, said, false);
    }

    async fn read_service(&self, person: i64, service: Service) -> Res<usize> {
        let sql = "SELECT progress, synced FROM link WHERE person = ? AND service = ?";
        let r = self.db.row(sql, &vals![person, service.name()]).await?.ok_or_else(|| Fail::missing("link"))?;
        let mut p: Progress = serde_json::from_str(r.text(0)).unwrap_or_default();
        let first = r.int(1) == 0;
        let login = self.login_for(person, service).await?;
        let changed = match (service, first) {
            (Service::Trakt, true) => self.trakt_whole(person, &login, &mut p).await?,
            (Service::Trakt, false) => self.trakt_news(person, &login, &mut p).await?,
            (Service::Simkl, true) => self.simkl_whole(person, &login, &mut p).await?,
            (Service::Simkl, false) => self.simkl_news(person, &login, &mut p).await?,
            (Service::Tmdb, _) => 0,
        };
        self.keep_progress(person, service, &p, now()).await?;
        Ok(changed)
    }

    async fn keep_progress(&self, person: i64, service: Service, p: &Progress, synced: i64) -> Res<()> {
        let text = serde_json::to_string(p).unwrap_or_default();
        self.db
            .run(Stmt::new(
                "UPDATE link SET progress = ?, synced = ? WHERE person = ? AND service = ?",
                vals![text, synced, person, service.name()],
            ))
            .await?;
        Ok(())
    }

    /// Writes what was read, and removes stored plays that `gone` says the service was asked about
    /// and didn't mention. `gone` sees a play's title here and the service's name for the play.
    async fn keep_plays(&self, person: i64, service: Service, plays: Vec<Play>, gone: impl Fn(i64, &str) -> bool) -> Res<usize> {
        // Each title once, however many plays it has.
        let mut index: HashMap<(&'static str, bool, String), usize> = HashMap::new();
        let (mut titles, mut which) = (vec![], vec![]);
        for p in &plays {
            let Some((from, number)) = p.title.refs.first().cloned() else {
                which.push(usize::MAX);
                continue;
            };
            which.push(*index.entry((from, p.title.movie, number)).or_insert_with(|| {
                titles.push(p.title.clone());
                titles.len() - 1
            }));
        }
        let ids = self.store(&titles, true).await?;
        let mut rows: BTreeMap<(i64, i64, i64, i64), String> = BTreeMap::new();
        for (p, i) in plays.into_iter().zip(which) {
            if let Some(Some(id)) = ids.get(i) {
                let at = if p.at < NO_DATE_BEFORE { 0 } else { p.at };
                rows.entry((*id, p.season, p.number, at)).or_insert(p.id);
            }
        }
        let sql = "SELECT title, season, number, at, service, ref FROM play WHERE person = ?";
        let stored = self.db.rows(sql, &vals![person]).await?;
        let mut there = HashSet::new();
        let mut drop = vec![];
        for r in &stored {
            let key = (r.int(0), r.int(1), r.int(2), r.int(3));
            let mine = r.text(4) == service.name();
            if mine && !rows.contains_key(&key) && gone(r.int(0), r.text(5)) {
                let sql = "DELETE FROM play WHERE person = ? AND title = ? AND season = ? AND number = ? AND at = ? AND service = ?";
                drop.push(Stmt::new(sql, vals![person, key.0, key.1, key.2, key.3, service.name()]));
            }
            // The same moment told by two services is one viewing, and whoever told it first keeps it.
            there.insert(key);
        }
        let new: Vec<Vec<Val>> = rows
            .into_iter()
            .filter(|(k, _)| !there.contains(k))
            .map(|(k, id)| vals![person, k.0, k.1, k.2, k.3, service.name(), id].to_vec())
            .collect();
        let changed = drop.len() + new.len();
        // New ones first: stopping in between leaves too much, which the next pass puts right.
        let columns = ["person", "title", "season", "number", "at", "service", "ref"];
        self.db.upsert_many("play", &columns[..5], &columns, new).await?;
        for part in drop.chunks(200) {
            self.db.batch(part).await?;
        }
        Ok(changed)
    }

    // ---- Trakt keeps a log: every viewing, with a number of its own ----

    async fn trakt_page(
        &self,
        login: &str,
        asked: &mut usize,
        path: &str,
        page: usize,
        query: &[(&str, &str)],
    ) -> Res<(Vec<Value>, usize)> {
        let (page, limit) = (page.to_string(), PAGE.to_string());
        let mut q = vec![("limit", limit.as_str()), ("page", page.as_str())];
        q.extend(query);
        // Trakt allows each person 500 of these in five minutes, and their other apps share it. Most
        // reads need far fewer, so only a long one slows down.
        *asked += 1;
        if *asked > AT_ONCE {
            tokio::time::sleep(Duration::from_millis(600)).await;
        }
        let r = self.trakt(path, &q, Some(login)).await?;
        let pages = r.headers().get("x-pagination-page-count").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(1);
        Ok((json(r, "Trakt").await?.as_array().cloned().unwrap_or_default(), pages))
    }

    async fn trakt_gate(&self, login: &str) -> Res<Value> {
        let v = json(self.trakt("sync/last_activities", &[], Some(login)).await?, "Trakt").await?;
        Ok(json!([v["episodes"]["watched_at"], v["movies"]["watched_at"]]))
    }

    /// How often each title was played. It moves both ways, so comparing it with the last time
    /// finds removals and plays added with an old date, which the log alone doesn't show.
    async fn trakt_counts(&self, login: &str, asked: &mut usize) -> Res<Counts> {
        let mut out = Counts::new();
        for (path, kind) in [("sync/watched/shows", "show"), ("sync/watched/movies", "movie")] {
            for page in 1.. {
                let (rows, pages) = self.trakt_page(login, asked, path, page, &[]).await?;
                out.extend(rows.iter().map(|r| (format!("{kind}s/{}", s(&r[kind]["ids"]["trakt"])), n(&r["plays"]).unwrap_or(0))));
                if page >= pages {
                    break;
                }
            }
        }
        Ok(out)
    }

    async fn trakt_whole(&self, person: i64, login: &str, p: &mut Progress) -> Res<usize> {
        if p.resume.is_none() {
            self.reading_says(person, Service::Trakt, "Asking Trakt what you've watched", true);
            // Taken before reading, so that whatever changes meanwhile is news to the next pass.
            p.gate = self.trakt_gate(login).await?;
            p.counts = self.trakt_counts(login, &mut p.asked).await?;
        }
        let from_the_start = p.resume.is_none();
        let (mut end, mut page) = p.resume.clone().unwrap_or((String::new(), 1));
        let (mut seen, mut changed, mut all) = (HashSet::new(), 0, 0);
        loop {
            // Pages are asked for up to a moment. By number alone, a play removed during the read
            // would move everything up and one would be skipped.
            let up_to = [("end_at", end.as_str())];
            let (rows, pages) =
                self.trakt_page(login, &mut p.asked, "users/me/history", page, if end.is_empty() { &[] } else { &up_to }).await?;
            let oldest = rows.iter().map(|r| s(&r["watched_at"])).min();
            let plays: Vec<Play> = rows.iter().filter_map(trakt_play).collect();
            seen.extend(plays.iter().map(|p| p.id.clone()));
            // The first answer says how many pages there are, and later ones only what is left.
            all = all.max(pages * PAGE);
            let far = crate::web::calendar::number;
            self.reading_says(person, Service::Trakt, format!("{} of about {} plays read", far(seen.len()), far(all)), true);
            changed += self.keep_plays(person, Service::Trakt, plays, |_, _| false).await?;
            let Some(oldest) = oldest.filter(|_| page < pages) else { break };
            // A whole page can share one moment, when many were marked at once.
            (end, page) = if end.is_empty() || oldest < end { (oldest, 1) } else { (end, page + 1) };
            p.resume = Some((end.clone(), page));
            self.keep_progress(person, Service::Trakt, p, 0).await?;
        }
        p.resume = None;
        if from_the_start {
            // Everything has been listed, so what wasn't is gone, unless this looks like someone
            // else's list altogether.
            let sql = "SELECT ref FROM play WHERE person = ? AND service = 'trakt'";
            let stored = self.db.rows(sql, &vals![person]).await?;
            let kept = stored.iter().filter(|r| seen.contains(r.text(0))).count();
            if kept * 2 > stored.len() {
                changed += self.keep_plays(person, Service::Trakt, vec![], |_, id| !seen.contains(id)).await?;
            }
        }
        Ok(changed)
    }

    async fn trakt_news(&self, person: i64, login: &str, p: &mut Progress) -> Res<usize> {
        let gate = self.trakt_gate(login).await?;
        if gate == p.gate {
            return Ok(0);
        }
        let newest = self.db.row("SELECT MAX(at) FROM play WHERE person = ? AND service = 'trakt'", &vals![person]).await?;
        let since = newest.and_then(|r| r.opt_int(0)).unwrap_or(0) - 86_400;
        let since = jiff::Timestamp::from_second(since.max(0)).unwrap_or_default().to_string();
        let mut plays = vec![];
        for page in 1.. {
            let (rows, pages) = self.trakt_page(login, &mut p.asked, "users/me/history", page, &[("start_at", &since)]).await?;
            plays.extend(rows.iter().filter_map(trakt_play));
            if page >= pages {
                break;
            }
        }
        let mut changed = self.keep_plays(person, Service::Trakt, plays, |_, _| false).await?;
        let counts = self.trakt_counts(login, &mut p.asked).await?;
        // Every title gone at once is a fault at their end, not somebody's evening.
        if !counts.is_empty() || p.counts.is_empty() {
            let moved = counts
                .iter()
                .filter(|(k, n)| p.counts.get(*k) != Some(n))
                .map(|x| x.0)
                .chain(p.counts.keys().filter(|k| !counts.contains_key(*k)));
            for key in moved.cloned().collect::<Vec<_>>() {
                let mut plays = vec![];
                for page in 1.. {
                    let (rows, pages) = self.trakt_page(login, &mut p.asked, &format!("users/me/history/{key}"), page, &[]).await?;
                    plays.extend(rows.iter().filter_map(trakt_play));
                    if page >= pages {
                        break;
                    }
                }
                let (kind, number) = key.split_once('/').unwrap_or_default();
                let refs = HashSet::from([("trakt", kind == "movies", number.to_string())]);
                let id = self.known(&refs).await?.into_values().next();
                changed += self.keep_plays(person, Service::Trakt, plays, |title, _| Some(title) == id).await?;
            }
            p.counts = counts;
        }
        p.gate = gate;
        Ok(changed)
    }

    // ---- Simkl keeps one date for each episode ----

    /// Simkl asks for one request at a time, which `Paces` and waiting for each see to.
    pub async fn simkl(&self, path: &str, query: &[(&str, &str)], login: &str) -> Res<Value> {
        self.simkl_ask(reqwest::Method::GET, path, query, None, login).await
    }

    pub async fn simkl_send(&self, path: &str, body: &Value, login: &str) -> Res<Value> {
        self.simkl_ask(reqwest::Method::POST, path, &[], Some(body), login).await
    }

    async fn simkl_ask(
        &self,
        method: reqwest::Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        login: &str,
    ) -> Res<Value> {
        let id = self.setting("simkl_client_id").ok_or_else(|| Fail::new(424, "Simkl isn't set up here."))?;
        let _turn = self.simkl_turn.lock().await;
        let r = crate::sources::ask(&self.paces.simkl, "Simkl", || {
            let known = [("client_id", id.as_str()), ("app-name", "distrakkl"), ("app-version", env!("CARGO_PKG_VERSION"))];
            let r = self
                .net
                .trusted()
                .request(method.clone(), format!("https://api.simkl.com/{path}"))
                .query(&known)
                .query(query)
                .bearer_auth(login)
                .timeout(Duration::from_secs(120));
            if let Some(b) = body { r.json(b) } else { r }
        })
        .await?;
        json(r, "Simkl").await
    }

    async fn simkl_whole(&self, person: i64, login: &str, p: &mut Progress) -> Res<usize> {
        self.reading_says(person, Service::Simkl, "Waiting for Simkl's list", true);
        // Before reading, for the same reason as at Trakt.
        let gate = self.simkl("sync/activities", &[], login).await?;
        let all = self
            .simkl(
                "sync/all-items",
                &[("extended", "full_anime_seasons"), ("episode_watched_at", "yes"), ("include_all_episodes", "yes")],
                login,
            )
            .await?;
        self.reading_says(person, Service::Simkl, "Comparing it with what's here", true);
        let items = simkl_items(&all, "");
        let own: HashSet<String> = items.iter().filter(|i| !i.plays.is_empty() || !i.itemised).map(|i| i.own.clone()).collect();
        let itemised: HashSet<String> = items.iter().filter(|i| i.itemised).map(|i| i.own.clone()).collect();
        let plays: Vec<Play> = items.into_iter().flat_map(|i| i.plays).collect();
        // An account that has been used and a read without a single play don't go together.
        let empty = plays.is_empty();
        let listed: HashSet<String> = plays.iter().map(|p| p.id.clone()).collect();
        let stored = self.db.rows("SELECT ref FROM play WHERE person = ? AND service = 'simkl'", &vals![person]).await?;
        let kept = stored.iter().filter(|r| listed.contains(r.text(0))).count();
        let sure = !empty && kept * 2 > stored.len();
        let changed = self
            .keep_plays(person, Service::Simkl, plays, |_, id| {
                let of = id.split(':').next().unwrap_or_default();
                sure && !listed.contains(id) && (itemised.contains(of) || !own.contains(of))
            })
            .await?;
        p.gate = gate;
        Ok(changed)
    }

    async fn simkl_news(&self, person: i64, login: &str, p: &mut Progress) -> Res<usize> {
        let gate = self.simkl("sync/activities", &[], login).await?;
        if gate == p.gate {
            return Ok(0);
        }
        let mut items = vec![];
        for (list, stamps) in [("shows", "tv_shows"), ("anime", "anime"), ("movies", "movies")] {
            for status in ["watching", "completed", "hold", "dropped", "plantowatch"] {
                let (now, before) = (&gate[stamps][status], &p.gate[stamps][status]);
                if now.is_null() || now == before {
                    continue;
                }
                let since = s(before);
                let extended = if list == "anime" { "full_anime_seasons" } else { "full" };
                let mut q = vec![("extended", extended), ("episode_watched_at", "yes"), ("include_all_episodes", "yes")];
                if !since.is_empty() {
                    q.push(("date_from", since.as_str()));
                }
                items.extend(simkl_items(&self.simkl(&format!("sync/all-items/{list}/{status}"), &q, login).await?, status));
            }
        }
        // An item that comes back has all its episodes, whatever date was asked from.
        let whole: HashSet<String> = items.iter().filter(|i| i.itemised).map(|i| i.own.clone()).collect();
        let listed: HashSet<String> = items.iter().flat_map(|i| i.plays.iter().map(|p| p.id.clone())).collect();
        let plays = items.into_iter().flat_map(|i| i.plays).collect();
        let mut changed = self
            .keep_plays(person, Service::Simkl, plays, |_, id| {
                !listed.contains(id) && whole.contains(id.split(':').next().unwrap_or_default())
            })
            .await?;
        if ["tv_shows", "anime", "movies"].iter().any(|k| gate[k]["removed_from_list"] != p.gate[k]["removed_from_list"]) {
            let ids = self.simkl("sync/all-items", &[("extended", "simkl_ids_only")], login).await?;
            let held: HashSet<String> = [("shows", "show"), ("anime", "show"), ("movies", "movie")]
                .iter()
                .flat_map(|(l, k)| {
                    list(&ids[l]).map(|i| simkl_number(if i[k].is_object() { &i[k]["ids"] } else { &i["ids"] })).collect::<Vec<_>>()
                })
                .collect();
            if !held.is_empty() {
                changed += self
                    .keep_plays(person, Service::Simkl, vec![], |_, id| !held.contains(id.split(':').next().unwrap_or_default()))
                    .await?;
            }
        }
        p.gate = gate;
        Ok(changed)
    }
}

/// A title as it comes with a play: its name, year and numbers, for one nobody has heard of yet.
fn named(v: &Value, movie: bool, from: i64, refs: Vec<(&'static str, String)>) -> Found {
    let facts = Facts { name: s(&v["title"]), year: n(&v["year"]), ..Facts::default() };
    Found { movie, refs, source: from, facts: Some(facts), ..Default::default() }
}

fn trakt_play(e: &Value) -> Option<Play> {
    let movie = match e["type"].as_str()? {
        "episode" => false,
        "movie" => true,
        _ => return None,
    };
    let v = &e[if movie { "movie" } else { "show" }];
    let refs = crate::sources::trakt::refs(&v["ids"]);
    if refs.is_empty() {
        return None;
    }
    let (season, number) = if movie { (0, 0) } else { (n(&e["episode"]["season"])?, n(&e["episode"]["number"])?) };
    Some(Play {
        title: named(v, movie, crate::facts::source::TRAKT, refs),
        season,
        number,
        at: moment(&e["watched_at"]).unwrap_or(0),
        id: s(&e["id"]),
    })
}

/// One title in a Simkl library.
struct Item {
    own: String,
    plays: Vec<Play>,
    /// Whether it lists its episodes. One that doesn't says nothing about which were seen.
    itemised: bool,
}

fn simkl_number(ids: &Value) -> String {
    Some(s(&ids["simkl"])).filter(|v| !v.is_empty()).unwrap_or_else(|| s(&ids["simkl_id"]))
}

fn simkl_items(all: &Value, status: &str) -> Vec<Item> {
    let mut out = vec![];
    for (kind, movie) in [("shows", false), ("anime", false), ("movies", true)] {
        for i in list(&all[kind]) {
            let v = &i[if movie { "movie" } else { "show" }];
            let own = simkl_number(&v["ids"]);
            if own.is_empty() {
                continue;
            }
            let mut refs = crate::sources::simkl::refs(&v["ids"]);
            if refs.iter().all(|r| r.0 != "simkl") {
                refs.push(("simkl", own.clone()));
            }
            // Its own number first, because titles here are told apart by the first.
            refs.sort_by_key(|r| r.0 != "simkl");
            let status = if status.is_empty() { s(&i["status"]) } else { status.to_string() };
            // An anime film sits among the shows, but is a film everywhere else.
            let movie = movie || s(&i["anime_type"]) == "movie";
            let title = named(v, movie, crate::facts::source::SIMKL, refs);
            let when = moment(&i["last_watched_at"]);
            if movie {
                let seen = when.is_some() || status == "completed";
                let play = Play { title, season: 0, number: 0, at: when.unwrap_or(0), id: format!("{own}:film") };
                out.push(Item { own, plays: seen.then_some(play).into_iter().collect(), itemised: true });
                continue;
            }
            let mut plays = vec![];
            for season in list(&i["seasons"]) {
                for e in list(&season["episodes"]) {
                    let (Some(sn), Some(en)) = (n(&season["number"]), n(&e["number"])) else { continue };
                    if e["watched"] == false {
                        continue;
                    }
                    // Simkl files each season of an anime as a show of its own, numbered from one.
                    // This says which season of the whole show it is.
                    let (season, number) = match (n(&e["tvdb"]["season"]), n(&e["tvdb"]["episode"])) {
                        (Some(a), Some(b)) => (a, b),
                        _ => (sn, en),
                    };
                    let at = moment(&e["watched_at"]).or(moment(&e["last_watched_at"])).unwrap_or(0);
                    plays.push(Play { title: title.clone(), season, number, at, id: format!("{own}:S{sn}E{en}") });
                }
            }
            let none = n(&i["watched_episodes_count"]) == Some(0) && when.is_none();
            out.push(Item { own, itemised: !plays.is_empty() || i["seasons"].is_array() || none, plays });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simkl_says_nothing_about_what_it_does_not_list() {
        let all = json!({
            "shows": [
                {"status": "watching", "show": {"title": "A", "year": 2020, "ids": {"simkl": 1, "tmdb": "5"}}, "seasons": [{"number": 2, "episodes": [{"number": 3, "watched_at": "2026-10-01T00:00:00Z"}]}]},
                {"status": "completed", "watched_episodes_count": 8, "last_watched_at": "2026-10-01T00:00:00Z", "show": {"title": "B", "ids": {"simkl": 2}}},
                {"status": "watching", "watched_episodes_count": 0, "show": {"title": "C", "ids": {"simkl": 3}}}
            ],
            "anime": [{"status": "watching", "show": {"title": "D", "ids": {"simkl": 4}}, "seasons": [{"number": 1, "episodes": [{"number": 1, "tvdb": {"season": 3, "episode": 1}}]}]}],
            "movies": [{"status": "plantowatch", "movie": {"title": "E", "ids": {"simkl": 5}}}, {"status": "completed", "movie": {"title": "F", "ids": {"simkl": 6}}}]
        });
        let got: Vec<_> = simkl_items(&all, "")
            .iter()
            .map(|i| (i.own.clone(), i.itemised, i.plays.iter().map(|p| (p.season, p.number, p.id.clone())).collect::<Vec<_>>()))
            .collect();
        assert_eq!(got[0], ("1".into(), true, vec![(2, 3, "1:S2E3".into())]));
        assert_eq!(got[1], ("2".into(), false, vec![]), "finished, but not saying what was seen");
        assert_eq!(got[2], ("3".into(), true, vec![]), "nothing was seen");
        assert_eq!(got[3].2, [(3, 1, "4:S1E1".into())], "the season of the whole show, under Simkl's own name");
        assert_eq!((got[4].2.len(), got[5].2.len()), (0, 1));
    }

    #[test]
    fn a_trakt_play_needs_a_title_and_an_episode() {
        let e = json!({"id": 9, "type": "episode", "watched_at": "2026-10-01T00:00:00.000Z", "show": {"title": "A", "ids": {"trakt": 1}}, "episode": {"season": 1, "number": 2}});
        let p = trakt_play(&e).unwrap();
        assert_eq!((p.season, p.number, p.at, p.id.as_str()), (1, 2, 1_790_812_800, "9"));
        assert!(
            trakt_play(&json!({"id": 9, "type": "episode", "show": {"title": "A", "ids": {}}, "episode": {"season": 1, "number": 2}}))
                .is_none()
        );
    }
}
