//! Someone's Distrakt and rankings as files, which another copy of the app can read too.
//!
//! A title is written with what services call it, because its number here means nothing elsewhere.

use crate::{
    App,
    auth::User,
    distrakt::{EPISODES, LONG_AGO, SEASONS, SOON},
    error::{Fail, Res},
    ids::now,
    links::Service,
    people,
    ranker::{Backup, service},
};
use distrakkl_rules::{day, post::Layout};
use distrakkl_store::{Stmt, Val, vals};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use utoipa::ToSchema;

const FORMAT: &str = "distrakkl tracker 1";

/// Titles nobody here has heard of are looked up one by one, which is as many as anyone waits for.
const LOOK_UP: usize = 150;

/// The most viewings in one file.
const MOST_SEEN: usize = 200_000;

const KINDS: [&str; 6] = ["new", "returning", "completed", "abandoned", "off", "later"];

/// Everything Distrakt knows about one person.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Tracker {
    /// Always "distrakkl tracker 1".
    pub format: String,
    pub titles: Vec<Tracked>,
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub layout: Option<Layout>,
    #[serde(default)]
    pub emoji: BTreeMap<String, String>,
    #[serde(default)]
    pub default_emoji: String,
}

#[derive(Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Tracked {
    pub name: String,
    pub movie: bool,
    /// What services call it, such as `{"tmdb": "1438"}`.
    pub ids: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seasons: Vec<Season>,
    /// When a film was put on the list to watch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_watch: Option<i64>,
    /// What of it was put off.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backlog: Vec<PutOff>,
    /// When it was hidden from the calendar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub record: Vec<Entry>,
    /// Each viewing: season, episode, the moment, and who says so.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[schema(value_type = Vec<Vec<String>>)]
    pub seen: Vec<(i64, i64, i64, String)>,
}

/// A season on the list.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Season {
    pub season: i64,
    /// watching, rewatch or dismissed.
    pub state: String,
    pub added: i64,
}

/// A season in the Backlog, or the film when `season` is 0.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct PutOff {
    pub season: i64,
    pub added: i64,
    /// When it was started again, or 0.
    #[serde(default)]
    pub since: i64,
}

/// A line in a month's record.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Entry {
    /// Such as 2026-12.
    pub month: String,
    pub season: i64,
    pub kind: String,
    pub watched: Option<i64>,
    pub total: Option<i64>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub created: i64,
}

impl App {
    /// What services call each of these titles.
    pub async fn ids_of(&self, titles: &[i64]) -> Res<HashMap<i64, BTreeMap<String, String>>> {
        let mut ids: HashMap<i64, BTreeMap<String, String>> = HashMap::new();
        for mut r in self.about("SELECT title, source, ref FROM title_ref WHERE title IN ({})", titles).await? {
            ids.entry(r.int(0)).or_default().insert(r.take(1), r.take(2));
        }
        Ok(ids)
    }

    /// Finds titles by what services call them. Ones that aren't here yet are asked for at TMDB:
    /// what a file says about them is never believed, because titles are shared by everyone.
    pub async fn recognise(&self, wanted: &[(bool, &BTreeMap<String, String>)]) -> Res<Vec<Option<i64>>> {
        let refs = |(movie, ids): &(bool, &BTreeMap<String, String>)| {
            ids.iter().filter_map(|(s, r)| Some((service(s)?, *movie, r.clone()))).collect::<Vec<_>>()
        };
        let mut known = self.known(&wanted.iter().flat_map(refs).collect()).await?;
        let there = |known: &HashMap<(String, bool, String), i64>, w| {
            refs(w).into_iter().find_map(|(s, m, r)| known.get(&(s.to_string(), m, r)).copied())
        };
        let missing: BTreeSet<(bool, &String)> =
            wanted.iter().filter(|w| there(&known, w).is_none()).filter_map(|w| Some((w.0, w.1.get("tmdb")?))).collect();
        for (movie, id) in missing.into_iter().take(LOOK_UP) {
            match self.tmdb_title(movie, id, None).await {
                Ok(Some(f)) => {
                    if let Some(Some(n)) = self.store(&[f], true).await?.first() {
                        known.insert(("tmdb".into(), movie, id.clone()), *n);
                    }
                }
                Ok(None) => {}
                Err(f) => {
                    f.log();
                    break;
                }
            }
        }
        Ok(wanted.iter().map(|w| there(&known, w)).collect())
    }

    pub async fn back_up_tracker(&self, u: &User) -> Res<Tracker> {
        let mut all: BTreeMap<i64, Tracked> = BTreeMap::new();
        for mut r in self.db.rows("SELECT title, season, state, added FROM tracked WHERE person = ? ORDER BY season", &vals![u.id]).await? {
            all.entry(r.int(0)).or_default().seasons.push(Season { season: r.int(1), state: r.take(2), added: r.int(3) });
        }
        for r in self.db.rows("SELECT title, added FROM to_watch WHERE person = ?", &vals![u.id]).await? {
            all.entry(r.int(0)).or_default().to_watch = Some(r.int(1));
        }
        for r in self.db.rows("SELECT title, season, added, since FROM backlog WHERE person = ? ORDER BY season", &vals![u.id]).await? {
            all.entry(r.int(0)).or_default().backlog.push(PutOff { season: r.int(1), added: r.int(2), since: r.int(3) });
        }
        for r in self.db.rows("SELECT title, created FROM hidden WHERE person = ?", &vals![u.id]).await? {
            all.entry(r.int(0)).or_default().hidden = Some(r.int(1));
        }
        let sql =
            "SELECT title, month, season, kind, watched, total, note, created FROM month_line WHERE person = ? ORDER BY month, season";
        for mut r in self.db.rows(sql, &vals![u.id]).await? {
            all.entry(r.int(0)).or_default().record.push(Entry {
                month: day::month_name(r.int(1)),
                season: r.int(2),
                kind: r.take(3),
                watched: r.opt_int(4),
                total: r.opt_int(5),
                note: r.take(6),
                created: r.int(7),
            });
        }
        let sql = "SELECT title, season, number, at, service FROM play WHERE person = ? ORDER BY at, season, number";
        for mut r in self.db.rows(sql, &vals![u.id]).await? {
            all.entry(r.int(0)).or_default().seen.push((r.int(1), r.int(2), r.int(3), r.take(4)));
        }
        let numbers: Vec<i64> = all.keys().copied().collect();
        for mut r in self.about("SELECT id, name, movie FROM title WHERE id IN ({})", &numbers).await? {
            if let Some(t) = all.get_mut(&r.int(0)) {
                (t.name, t.movie) = (r.take(1), r.flag(2));
            }
        }
        for (id, ids) in self.ids_of(&numbers).await? {
            if let Some(t) = all.get_mut(&id) {
                t.ids = ids;
            }
        }
        let p = &u.prefs;
        Ok(Tracker {
            format: FORMAT.into(),
            titles: all.into_values().collect(),
            layout: p.layout.clone(),
            emoji: p.emoji.clone(),
            default_emoji: p.default_emoji.clone(),
        })
    }

    /// Replaces someone's Distrakt by what a file has. Viewings read from linked services stay.
    /// Returns the names of titles that couldn't be found.
    pub async fn restore_tracker(&self, u: &User, file: &Tracker) -> Res<Vec<String>> {
        if file.format != FORMAT {
            return Err(Fail::bad("That isn't a Distrakt backup."));
        }
        if let Some(l) = &file.layout {
            l.check().map_err(Fail::bad)?;
        }
        if file.titles.iter().map(|t| t.seen.len()).sum::<usize>() > MOST_SEEN {
            return Err(Fail::bad(format!("That file has more than {MOST_SEEN} viewings in it.")));
        }
        // Numbers in a file can be anything, and others here are worked out from them.
        let past = |at: i64| at.clamp(0, now());
        let count = |n: Option<i64>| n.map(|n| n.clamp(*EPISODES.start(), *EPISODES.end()));
        let wanted: Vec<_> = file.titles.iter().map(|t| (t.movie, &t.ids)).collect();
        let found = self.recognise(&wanted).await?;
        // Keyed as the tables are: two entries of a file can turn out to be one title.
        let mut tracked: BTreeMap<(i64, i64), Vec<Val>> = BTreeMap::new();
        let mut to_watch: BTreeMap<i64, Vec<Val>> = BTreeMap::new();
        let mut backlog: BTreeMap<(i64, i64), Vec<Val>> = BTreeMap::new();
        let mut hidden: BTreeMap<i64, Vec<Val>> = BTreeMap::new();
        let mut lines: BTreeMap<(i64, i64, i64, &str), Vec<Val>> = BTreeMap::new();
        let mut plays: BTreeMap<(i64, i64, i64, i64), &str> = BTreeMap::new();
        let mut lost = vec![];
        let this = day::month_of(u.today());
        for (t, id) in file.titles.iter().zip(found) {
            let Some(id) = id else {
                lost.push(people::tidy(&t.name, 100));
                continue;
            };
            let known = |s: &&Season| {
                s.season > 0 && SEASONS.contains(&s.season) && ["watching", "rewatch", "dismissed"].contains(&s.state.as_str())
            };
            for s in t.seasons.iter().filter(known) {
                tracked.insert((id, s.season), vals![u.id, id, s.season, past(s.added), s.state.as_str()].to_vec());
            }
            if let Some(at) = t.to_watch {
                to_watch.insert(id, vals![u.id, id, past(at)].to_vec());
            }
            for s in t.backlog.iter().filter(|s| SEASONS.contains(&s.season) && t.movie == (s.season == 0)) {
                backlog.insert((id, s.season), vals![u.id, id, s.season, past(s.added), past(s.since)].to_vec());
            }
            if let Some(at) = t.hidden {
                hidden.insert(id, vals![u.id, id, past(at)].to_vec());
            }
            for e in t.record.iter().filter(|e| SEASONS.contains(&e.season)) {
                let month = day::parse_month(&e.month).filter(|m| (this - LONG_AGO..=this + SOON).contains(m));
                let (Some(month), Some(kind)) = (month, KINDS.into_iter().find(|k| *k == e.kind)) else { continue };
                let note = people::tidy(&e.note, 100);
                let row = vals![u.id, month, id, e.season, kind, count(e.watched), count(e.total), note, past(e.created)].to_vec();
                lines.insert((id, month, e.season, kind), row);
            }
            for (season, number, at, from) in &t.seen {
                if SEASONS.contains(season) && EPISODES.contains(number) && (0..=now() + 86_400).contains(at) {
                    plays.insert((id, *season, *number, *at), Service::parse(from).map_or("here", Service::name));
                }
            }
        }
        // Something is either on the list or put off.
        backlog.retain(|k, _| !tracked.contains_key(k) && !(k.1 == 0 && to_watch.contains_key(&k.0)));
        let play = ["person", "title", "season", "number", "at", "service", "ref"];
        let rows = |own: bool| {
            let some = plays.iter().filter(|p| (*p.1 == "here") == own);
            some.map(|(k, from)| vals![u.id, k.0, k.1, k.2, k.3, *from, ""].to_vec()).collect::<Vec<_>>()
        };
        let mut steps: Vec<Stmt> = ["tracked", "to_watch", "backlog", "hidden", "month_line"]
            .map(|t| Stmt::new(format!("DELETE FROM {t} WHERE person = ?"), vals![u.id]))
            .into();
        steps.push(Stmt::new("DELETE FROM play WHERE person = ? AND service = 'here'", vals![u.id]));
        let line = ["person", "month", "title", "season", "kind", "watched", "total", "note", "created"];
        steps.extend(self.db.upserts(
            "tracked",
            &["person", "title", "season"],
            &["person", "title", "season", "added", "state"],
            tracked.into_values().collect(),
        ));
        steps.extend(self.db.upserts("to_watch", &["person", "title"], &["person", "title", "added"], to_watch.into_values().collect()));
        let put_off = ["person", "title", "season", "added", "since"];
        steps.extend(self.db.upserts("backlog", &put_off[..3], &put_off, backlog.into_values().collect()));
        steps.extend(self.db.upserts("hidden", &["person", "title"], &["person", "title", "created"], hidden.into_values().collect()));
        steps.extend(self.db.upserts("month_line", &["person", "month", "title", "season", "kind"], &line, lines.into_values().collect()));
        steps.extend(self.db.upserts("play", &play[..5], &play, rows(true)));
        self.db.batch(&steps).await?;
        // Those of services only ever add to what's there, so they needn't land together. Ones that
        // are there keep the name their service gave them.
        let sql = "SELECT title, season, number, at FROM play WHERE person = ?";
        let there: BTreeSet<_> = self.db.rows(sql, &vals![u.id]).await?.iter().map(|r| (r.int(0), r.int(1), r.int(2), r.int(3))).collect();
        let more =
            plays.iter().filter(|(k, _)| !there.contains(k)).map(|(k, from)| vals![u.id, k.0, k.1, k.2, k.3, *from, ""].to_vec()).collect();
        self.db.upsert_many("play", &play[..5], &play, more).await?;
        let mut p = u.prefs.clone();
        p.layout = file.layout.clone().filter(|l| *l != Layout::default());
        p.emoji.clear();
        p.set_emoji(Some(&file.default_emoji), file.emoji.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        self.save_prefs(u, &p).await?;
        self.record(&u.name, "restored their Distrakt from a file").await;
        Ok(lost)
    }

    /// All of someone's boards, one after another.
    pub async fn back_up_boards(&self, u: &User) -> Res<Vec<Backup>> {
        let mut out = vec![];
        for b in self.boards(u).await? {
            out.push(self.back_up(&self.board(u, b.id).await?).await?);
        }
        Ok(out)
    }
}
