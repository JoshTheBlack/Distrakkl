//! The shared store of facts about shows and films.
//!
//! Every service hands over what it knows as `Found`, and this is the only place that decides what
//! is kept when they disagree. Nothing here is about any one person.

use crate::{
    App,
    error::Res,
    facts::{home_zone, only_a_day, source},
    ids::{self, now},
    settings::words,
};
use distrakkl_rules::{
    day,
    filter::{Facts as Seen, Filter, service_names},
    season::Shape,
    text,
};
use distrakkl_store::{Stmt, Val, vals};
use jiff::tz::TimeZone;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use utoipa::ToSchema;

/// Everything one service says about one title. Anything it leaves out stays as it was.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub movie: bool,
    /// What each service calls it, the surest first.
    pub refs: Vec<(&'static str, String)>,
    pub source: i64,
    /// The bit of the service that lists it, when that isn't `source`.
    pub lister: Option<i64>,
    pub facts: Option<Facts>,
    pub airings: Vec<Airing>,
    /// Seasons listed in full. Episodes of these that aren't in `airings` don't exist.
    pub seasons: Vec<Season>,
    /// Whether `seasons` names every season there is.
    pub all_seasons: bool,
    pub releases: Vec<Release>,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub name: String,
    pub year: Option<i64>,
    pub language: String,
    pub country: String,
    pub network: String,
    pub status: String,
    /// As `text::genre_list` writes them.
    pub genres: String,
    pub overview: String,
    pub poster: String,
    pub runtime: Option<i64>,
    /// Out of 100.
    pub rating: Option<i64>,
    /// How much attention it gets at TMDB, times 100. Most titles stay under 100.
    pub popularity: Option<i64>,
    /// The American age rating, in lower case.
    pub age: String,
    /// What kind of show it is.
    pub form: String,
    /// Written like genres.
    pub keywords: String,
    /// Its score at IMDb, out of 100.
    pub imdb: Option<i64>,
    /// The path of the network's logo at TMDB.
    pub logo: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Airing {
    pub season: i64,
    pub number: i64,
    /// The day it airs where it airs, when the service gives days.
    pub day: Option<i64>,
    /// The moment, when the service knows it.
    pub at: Option<i64>,
    pub finale: i64,
    pub name: String,
    pub runtime: Option<i64>,
    /// Out of 100.
    pub rating: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Season {
    pub number: i64,
    pub name: String,
    pub poster: String,
    pub overview: String,
    /// How many episodes it will have, when more are expected than are listed.
    pub episodes: i64,
}

#[derive(Clone, Debug)]
pub struct Release {
    pub region: String,
    pub kind: i64,
    pub day: i64,
}

/// An episode as it is stored.
#[derive(Clone, Debug, PartialEq)]
struct Kept {
    day: i64,
    at: Option<i64>,
    finale: i64,
    name: String,
    runtime: Option<i64>,
    rating: Option<i64>,
    source: i64,
    listed: i64,
}

/// Decides what is known about an episode after a service has said something about it. None when
/// nothing says when it airs.
fn settle(old: Option<&Kept>, new: &Airing, from: i64, zone: &TimeZone, listed: i64) -> Option<Kept> {
    let there = |at: i64| day::of_moment(at, zone);
    let near = |a: i64, b: i64| (a - b).abs() <= 1;
    let mut new = new.clone();
    if let Some(at) = new.at.filter(|at| only_a_day(*at, zone)) {
        (new.at, new.day) = (None, new.day.or(Some(there(at))));
    }
    let mut k = match old {
        Some(k) => k.clone(),
        None => Kept { day: 0, at: None, finale: 0, name: String::new(), runtime: None, rating: None, source: from, listed },
    };
    match (new.at, new.day) {
        // A time counts when its source knows at least as much about times as the one before it.
        (Some(at), _) if old.is_none() || k.at.is_none() || from >= k.source => {
            // A programme shown just after midnight belongs to the evening before, which only the
            // service's own date tells. So a known day stays unless the time has moved away from it.
            if old.is_none() || !near(k.day, there(at)) {
                k.day = new.day.filter(|d| near(*d, there(at))).unwrap_or(there(at));
            }
            (k.at, k.source) = (Some(at), from);
        }
        (_, Some(d)) => {
            // It was moved to another day, so the old time no longer means anything.
            if k.at.is_some_and(|at| !near(there(at), d)) {
                (k.at, k.source) = (None, from);
            }
            k.day = d;
        }
        (Some(_), None) => {}
        (None, None) if old.is_none() => return None,
        (None, None) => {}
    }
    k.finale = k.finale.max(new.finale);
    // TMDB's names are the ones people know from everywhere else.
    if !new.name.is_empty() && (k.name.is_empty() || from == source::TMDB) {
        k.name = new.name.clone();
    }
    k.runtime = new.runtime.filter(|m| *m > 0).or(k.runtime);
    k.rating = new.rating.filter(|m| *m > 0).or(k.rating);
    Some(k)
}

/// How well each service describes a title, which isn't the order of who knows air times.
fn describes(from: i64) -> i64 {
    match from {
        source::TMDB => 3,
        source::TRAKT => 2,
        source::SIMKL => 1,
        _ => 0,
    }
}

#[derive(Clone, Debug, Default, Serialize, ToSchema)]
pub struct Title {
    pub id: i64,
    pub movie: bool,
    pub name: String,
    pub year: Option<i64>,
    pub language: String,
    pub country: String,
    pub network: String,
    pub status: String,
    pub genres: Vec<String>,
    pub overview: String,
    #[serde(skip)]
    pub poster: String,
    pub runtime: Option<i64>,
    /// Out of 100.
    pub rating: Option<i64>,
    /// How much attention it gets at TMDB, times 100. Most titles stay under 100.
    pub popularity: Option<i64>,
    /// The American age rating, such as tv-ma.
    pub age: String,
    /// What kind of show it is, such as scripted or miniseries.
    pub form: String,
    pub keywords: Vec<String>,
    /// Its score at IMDb, out of 100.
    pub imdb: Option<i64>,
    /// Which services list it.
    #[serde(serialize_with = "as_services")]
    #[schema(value_type = Vec<String>)]
    pub services: i64,
    #[serde(skip)]
    pub described: i64,
}

fn as_services<S: serde::Serializer>(bits: &i64, s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(service_names(*bits))
}

/// `|a|b|` as a list, and back.
pub fn unbar(s: &str) -> Vec<String> {
    s.split('|').filter(|g| !g.is_empty()).map(String::from).collect()
}

fn bar(all: &[String]) -> String {
    if all.is_empty() { String::new() } else { format!("|{}|", all.join("|")) }
}

pub const TITLE: &str = "t.id, t.movie, t.name, t.year, t.language, t.country, t.network, t.status, t.genres, t.overview, t.poster, t.runtime, t.rating, t.described, t.popularity, t.age, t.form, t.keywords, t.imdb, t.services";

pub fn title(r: &distrakkl_store::Row) -> Title {
    Title {
        id: r.int(0),
        movie: r.flag(1),
        name: r.text(2).into(),
        year: r.opt_int(3),
        language: r.text(4).into(),
        country: r.text(5).into(),
        network: r.text(6).into(),
        status: r.text(7).into(),
        genres: unbar(r.text(8)),
        overview: r.text(9).into(),
        poster: r.text(10).into(),
        runtime: r.opt_int(11),
        rating: r.opt_int(12),
        described: r.int(13),
        popularity: r.opt_int(14),
        age: r.text(15).into(),
        form: r.text(16).into(),
        keywords: unbar(r.text(17)),
        imdb: r.opt_int(18),
        services: r.int(19),
    }
}

/// `?, ?, ?` for a list of values.
pub fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

/// How many of the columns above come from `TITLE`.
const TITLES: usize = 20;

/// The page about a title at a service we have its number for.
pub fn elsewhere(service: &str, movie: bool, id: &str) -> Option<(&'static str, String)> {
    let id = crate::auth::encode(id);
    Some(match (service, movie) {
        ("tmdb", false) => ("TMDB", format!("https://www.themoviedb.org/tv/{id}")),
        ("tmdb", true) => ("TMDB", format!("https://www.themoviedb.org/movie/{id}")),
        ("imdb", _) => ("IMDb", format!("https://www.imdb.com/title/{id}/")),
        ("tvdb", false) => ("TheTVDB", format!("https://www.thetvdb.com/dereferrer/series/{id}")),
        ("trakt", false) => ("Trakt", format!("https://trakt.tv/shows/{id}")),
        ("trakt", true) => ("Trakt", format!("https://trakt.tv/movies/{id}")),
        ("simkl", false) => ("Simkl", format!("https://simkl.com/tv/{id}")),
        ("simkl", true) => ("Simkl", format!("https://simkl.com/movies/{id}")),
        _ => return None,
    })
}

impl App {
    /// What the administrator has switched off for everybody.
    pub fn never(&self) -> Filter {
        let s = self.settings();
        let get = |n: &str| s.get(n).map(|v| words(v)).unwrap_or_default();
        let no = |n: &str| get(n).iter().map(|w| format!("-{w}")).collect::<Vec<_>>().join(",");
        let (genres, countries) = (no("never_genres"), no("never_countries"));
        let languages = format!("{},{}", no("never_languages"), get("only_languages").join(","));
        let (ages, forms, keywords) = (no("never_ages"), no("never_forms"), no("never_keywords"));
        let yes = |n: &str| if s.contains_key(n) { "yes" } else { "" };
        Filter::parse([
            ("genre", genres.as_str()),
            ("language", &languages),
            ("country", &countries),
            ("age", &ages),
            ("form", &forms),
            ("keyword", &keywords),
            ("poster", yes("never_without_poster")),
            ("whole", yes("never_incomplete")),
            ("shared", yes("never_single")),
            ("placed", yes("never_without_network")),
        ])
    }

    /// Looks up the numbers other services use. Returns the title each one leads to.
    pub async fn known(&self, wanted: &HashSet<(&'static str, bool, String)>) -> Res<HashMap<(String, bool, String), i64>> {
        let mut out = HashMap::new();
        let mut groups: HashMap<(&str, bool), Vec<&String>> = HashMap::new();
        for (s, m, r) in wanted {
            groups.entry((s, *m)).or_default().push(r);
        }
        for ((from, movie), refs) in groups {
            for part in refs.chunks(self.db.max_values().min(900) - 2) {
                let sql = format!("SELECT ref, title FROM title_ref WHERE source = ? AND movie = ? AND ref IN ({})", marks(part.len()));
                let mut args = vals![from, movie].to_vec();
                args.extend(part.iter().map(|r| Val::from(*r)));
                for r in self.db.rows(&sql, &args).await? {
                    out.insert((from.to_string(), movie, r.text(0).to_string()), r.int(1));
                }
            }
        }
        Ok(out)
    }

    /// Reads rows about many titles, a group at a time.
    pub async fn about(&self, sql: &str, ids: &[i64]) -> Res<Vec<distrakkl_store::Row>> {
        let mut out = vec![];
        for part in ids.chunks(self.db.max_values().min(900)) {
            let args: Vec<Val> = part.iter().map(|i| Val::from(*i)).collect();
            out.extend(self.db.rows(&sql.replace("{}", &marks(part.len())), &args).await?);
        }
        Ok(out)
    }

    /// The seasons each of these titles has, in order and without the specials.
    pub async fn season_numbers(&self, titles: &[i64]) -> Res<HashMap<i64, Vec<i64>>> {
        let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
        for r in self.about("SELECT title, number FROM season WHERE title IN ({}) AND number > 0 ORDER BY title, number", titles).await? {
            out.entry(r.int(0)).or_default().push(r.int(1));
        }
        Ok(out)
    }

    /// Takes in what a service said, and returns the title each one is, in the same order. None for
    /// one that the administrator doesn't want kept.
    pub async fn store(&self, all: &[Found], wanted: bool) -> Res<Vec<Option<i64>>> {
        // One writer at a time: two services describing the same new title at once would otherwise
        // both create it.
        let _turn = self.storing.lock().await;
        let mut out = vec![];
        for part in all.chunks(400) {
            out.extend(self.store_some(part, wanted).await?);
        }
        Ok(out)
    }

    async fn store_some(&self, all: &[Found], wanted: bool) -> Res<Vec<Option<i64>>> {
        let refs: HashSet<_> = all.iter().flat_map(|f| f.refs.iter().map(|(s, r)| (*s, f.movie, r.clone()))).collect();
        let mut known = self.known(&refs).await?;
        // Every title is new to a second service at first, so how many list it can only be judged later.
        let never = Filter { shared: false, placed: false, ..self.never() };

        // Which title each of them is.
        let mut which = vec![];
        let (mut new_refs, mut fresh) = (vec![], HashSet::new());
        for f in all {
            let found = f.refs.iter().find_map(|(s, r)| known.get(&(s.to_string(), f.movie, r.clone())).copied());
            let id = match found {
                Some(id) => id,
                None => {
                    let hidden = f.facts.as_ref().is_none_or(|x| x.name.is_empty() || never.hides(&seen(x)).is_some());
                    if f.refs.is_empty() || (hidden && !wanted) || f.facts.as_ref().is_none_or(|x| x.name.is_empty()) {
                        which.push(None);
                        continue;
                    }
                    let id = ids::next();
                    fresh.insert(id);
                    id
                }
            };
            for (s, r) in &f.refs {
                known.entry((s.to_string(), f.movie, r.clone())).or_insert_with(|| {
                    new_refs.push(vals![*s, f.movie, r, id].to_vec());
                    id
                });
            }
            which.push(Some(id));
        }

        let mut ids: Vec<i64> = which.iter().flatten().copied().filter(|i| !fresh.contains(i)).collect();
        ids.sort();
        ids.dedup();
        let sql = format!("SELECT {TITLE}, t.source FROM title t WHERE t.id IN ({{}})");
        let mut now_known: HashMap<i64, (Title, i64)> =
            self.about(&sql, &ids).await?.iter().map(|r| (r.int(0), (title(r), r.int(TITLES)))).collect();

        // What is known about them.
        let mut rows: HashMap<i64, Vec<Val>> = HashMap::new();
        let mut logos: HashMap<String, String> = HashMap::new();
        for (f, id) in all.iter().zip(&which) {
            let (Some(id), Some(x)) = (id, &f.facts) else { continue };
            let old = now_known.get(id);
            let better = old.is_none_or(|(_, by)| describes(f.source) >= describes(*by));
            let pick = |new: &str, old: &str| if (better && !new.is_empty()) || old.is_empty() { new.to_string() } else { old.to_string() };
            let pick_n = |new: Option<i64>, old: Option<i64>| if better { new.or(old) } else { old.or(new) };
            let (o, by) = old.map_or((Title::default(), 0), |(t, by)| (t.clone(), *by));
            let list = |new: &str, old: &[String]| unbar(&pick(new, &bar(old)));
            let t = Title {
                id: *id,
                movie: f.movie,
                name: pick(&x.name, &o.name),
                year: pick_n(x.year, o.year),
                language: pick(&x.language, &o.language),
                country: pick(&x.country, &o.country),
                network: pick(&x.network, &o.network),
                status: pick(&x.status, &o.status),
                genres: list(&x.genres, &o.genres),
                overview: pick(&x.overview, &o.overview),
                poster: pick(&x.poster, &o.poster),
                runtime: pick_n(x.runtime.filter(|r| *r > 0), o.runtime),
                rating: pick_n(x.rating.filter(|r| *r > 0), o.rating),
                popularity: x.popularity.or(o.popularity),
                age: pick(&x.age, &o.age),
                form: pick(&x.form, &o.form),
                keywords: list(&x.keywords, &o.keywords),
                imdb: x.imdb.or(o.imdb),
                services: o.services | f.lister.unwrap_or(f.source).checked_sub(1).map_or(0, |bit| 1 << bit),
                // Only TMDB describes a title fully; the others leave it waiting for that.
                described: if f.source == source::TMDB { now() } else { o.described },
            };
            let by = if better { f.source } else { by };
            if !x.logo.is_empty() && !x.network.is_empty() {
                logos.insert(x.network.chars().take(191).collect::<String>(), x.logo.clone());
            }
            let short = |s: &str, n: usize| s.chars().take(n).collect::<String>();
            let row = vals![
                t.id,
                t.movie,
                &t.name,
                text::sort_key(&t.name),
                t.year,
                short(&t.language, 20),
                short(&t.country, 20),
                &t.network,
                short(&t.status, 20),
                bar(&t.genres),
                &t.overview,
                &t.poster,
                t.runtime,
                t.rating,
                t.popularity,
                short(&t.age, 20),
                short(&t.form, 20),
                bar(&t.keywords),
                t.imdb,
                t.services,
                by,
                t.described
            ];
            rows.insert(t.id, row.to_vec());
            now_known.insert(t.id, (t, by));
        }

        let steps = self.plan_airings(all, &which, &now_known, &ids).await?;
        let columns = [
            "id",
            "movie",
            "name",
            "sort",
            "year",
            "language",
            "country",
            "network",
            "status",
            "genres",
            "overview",
            "poster",
            "runtime",
            "rating",
            "popularity",
            "age",
            "form",
            "keywords",
            "imdb",
            "services",
            "source",
            "described",
        ];
        // Titles before what refers to them, so that stopping half-way never leaves anything loose.
        self.db.upsert_many("title", &["id"], &columns, rows.into_values().collect()).await?;
        self.db.upsert_many("title_ref", &["source", "movie", "ref"], &["source", "movie", "ref", "title"], new_refs).await?;
        if which.iter().any(Option::is_some) {
            self.written.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // Only new ones, because whether a logo is light has to be looked at again when it changes.
        let known = self.logos().await?;
        let logos = logos.into_iter().filter(|(n, p)| known.get(n).is_none_or(|l| l.path != *p));
        let logos = logos.map(|(n, p)| vals![n, p, None::<i64>].to_vec()).collect();
        self.db.upsert_many("logo", &["network"], &["network", "path", "light"], logos).await?;
        for part in steps.deletes.chunks(200) {
            self.db.batch(part).await?;
        }
        let columns = ["title", "season", "number", "day", "at", "finale", "name", "runtime", "rating", "source", "listed"];
        self.db.upsert_many("airing", &["title", "season", "number"], &columns, steps.airings).await?;
        let columns = ["title", "number", "episodes", "first", "last", "weekday", "name", "poster", "overview", "checked"];
        self.db.upsert_many("season", &["title", "number"], &columns, steps.seasons).await?;
        let columns = ["title", "region", "kind", "day", "source", "listed"];
        self.db.upsert_many("movie_release", &["title", "region", "kind"], &columns, steps.releases).await?;
        Ok(which)
    }

    async fn plan_airings(&self, all: &[Found], which: &[Option<i64>], known: &HashMap<i64, (Title, i64)>, old_ids: &[i64]) -> Res<Steps> {
        let mut kept: HashMap<i64, HashMap<(i64, i64), Kept>> = HashMap::new();
        if all.iter().any(|f| !f.airings.is_empty() || !f.seasons.is_empty()) {
            let sql =
                "SELECT title, season, number, day, at, finale, name, runtime, rating, source, listed FROM airing WHERE title IN ({})";
            for r in self.about(sql, old_ids).await? {
                let k = Kept {
                    day: r.int(3),
                    at: r.opt_int(4),
                    finale: r.int(5),
                    name: r.text(6).into(),
                    runtime: r.opt_int(7),
                    rating: r.opt_int(8),
                    source: r.int(9),
                    listed: r.int(10),
                };
                kept.entry(r.int(0)).or_default().insert((r.int(1), r.int(2)), k);
            }
        }
        // When a release first turned up, which writing it again must not change.
        let mut first: HashMap<(i64, String, i64), i64> = HashMap::new();
        if all.iter().any(|f| !f.releases.is_empty()) {
            for mut r in self.about("SELECT title, region, kind, listed FROM movie_release WHERE title IN ({})", old_ids).await? {
                first.insert((r.int(0), r.take(1), r.int(2)), r.int(3));
            }
        }
        let mut s = Steps::default();
        for (f, id) in all.iter().zip(which) {
            let Some(id) = *id else { continue };
            let zone = TimeZone::get(home_zone(known.get(&id).map_or("", |t| &t.0.country))).unwrap_or(TimeZone::UTC);
            let here = kept.entry(id).or_default();
            let mut changed: HashSet<(i64, i64)> = HashSet::new();
            let theirs: HashSet<(i64, i64)> = f.airings.iter().map(|a| (a.season, a.number)).collect();
            for a in &f.airings {
                let mut key = (a.season, a.number);
                if !here.contains_key(&key) && f.source != source::TMDB {
                    // Services number some shows differently, such as by year, or each season of an
                    // anime as a show of its own. The same show on the same day is the same episode.
                    let on = a.at.map(|t| day::of_moment(t, &zone)).or(a.day);
                    let same = here.iter().filter(|(k, v)| !theirs.contains(k) && on.is_some_and(|d| (d - v.day).abs() <= 1));
                    if let Some((k, _)) = same.min_by_key(|(k, v)| ((on.unwrap_or(0) - v.day).abs(), **k)) {
                        key = *k;
                    } else if a.season < 0 {
                        // Its season isn't known, and nothing on that day says which it could be.
                        let seasons_known = here.keys().any(|k| k.0 > 0);
                        if seasons_known {
                            continue;
                        }
                        key = (1, a.number);
                    }
                }
                let old = here.get(&key);
                if let Some(k) = settle(old, a, f.source, &zone, now())
                    && old != Some(&k)
                {
                    here.insert(key, k);
                    changed.insert(key);
                }
            }
            // Episodes that a full list doesn't have any more.
            let listed: HashSet<i64> = f.seasons.iter().map(|s| s.number).collect();
            let gone: Vec<(i64, i64)> = here
                .keys()
                .filter(|k| {
                    !theirs.contains(k) && (listed.contains(&k.0) || (f.all_seasons && !f.seasons.is_empty() && !listed.contains(&k.0)))
                })
                .copied()
                .collect();
            for k in gone {
                here.remove(&k);
                changed.remove(&k);
                s.deletes.push(Stmt::new("DELETE FROM airing WHERE title = ? AND season = ? AND number = ?", vals![id, k.0, k.1]));
            }
            for (season, number) in &changed {
                let k = &here[&(*season, *number)];
                s.airings
                    .push(vals![id, *season, *number, k.day, k.at, k.finale, &k.name, k.runtime, k.rating, k.source, k.listed].to_vec());
            }
            for x in &f.seasons {
                let days: Vec<i64> = here.iter().filter(|(k, _)| k.0 == x.number).map(|(_, v)| v.day).collect();
                let shape = Shape::of(&days, x.episodes);
                let row = vals![
                    id,
                    x.number,
                    shape.episodes,
                    shape.first,
                    shape.last,
                    shape.weekday.map(|d| d as i64),
                    &x.name,
                    &x.poster,
                    &x.overview,
                    now()
                ];
                s.seasons.push(row.to_vec());
            }
            if !f.releases.is_empty() {
                if f.source == source::TMDB {
                    s.deletes.push(Stmt::new(
                        "DELETE FROM movie_release WHERE title = ? AND source = ? AND region <> ''",
                        vals![id, source::TMDB],
                    ));
                }
                s.releases.extend(f.releases.iter().map(|r| {
                    let listed = first.get(&(id, r.region.clone(), r.kind)).copied().unwrap_or_else(now);
                    vals![id, &r.region, r.kind, r.day, f.source, listed].to_vec()
                }));
            }
        }
        // The same title can be named twice in one go, and a row can only be written once.
        for (rows, keys) in [(&mut s.airings, 3), (&mut s.seasons, 2), (&mut s.releases, 3)] {
            let mut last: HashMap<String, Vec<Val>> = HashMap::new();
            for r in rows.drain(..) {
                last.insert(format!("{:?}", &r[..keys]), r);
            }
            rows.extend(last.into_values());
        }
        Ok(s)
    }
}

#[derive(Default)]
struct Steps {
    deletes: Vec<Stmt>,
    airings: Vec<Vec<Val>>,
    seasons: Vec<Vec<Val>>,
    releases: Vec<Vec<Val>>,
}

fn seen(x: &Facts) -> Seen<'_> {
    Seen {
        genres: &x.genres,
        language: &x.language,
        country: &x.country,
        network: &x.network,
        status: &x.status,
        age: &x.age,
        form: &x.form,
        keywords: &x.keywords,
        poster: !x.poster.is_empty(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> i64 {
        s.parse::<jiff::Timestamp>().unwrap().as_second()
    }
    fn on(s: &str) -> i64 {
        day::parse(s).unwrap()
    }
    fn ny() -> TimeZone {
        TimeZone::get("America/New_York").unwrap()
    }

    #[test]
    fn a_late_show_keeps_the_evening_it_belongs_to() {
        let day = Airing { day: Some(on("2026-10-05")), ..Default::default() };
        let k = settle(None, &day, source::TMDB, &ny(), 0).unwrap();
        // 00:35 on the 6th in New York.
        let time = Airing { at: Some(at("2026-10-06T04:35:00Z")), ..Default::default() };
        let k = settle(Some(&k), &time, source::SIMKL, &ny(), 0).unwrap();
        assert_eq!((k.day, k.at.is_some()), (on("2026-10-05"), true));
    }

    #[test]
    fn better_times_win_and_worse_ones_do_not() {
        let t = |h| Airing { at: Some(at(&format!("2026-10-05T{h}:00:00Z"))), ..Default::default() };
        let k = settle(None, &t("20"), source::TRAKT, &ny(), 0).unwrap();
        assert_eq!(settle(Some(&k), &t("21"), source::SIMKL, &ny(), 0).unwrap().at, Some(at("2026-10-05T20:00:00Z")));
        assert_eq!(settle(Some(&k), &t("22"), source::TRAKT, &ny(), 0).unwrap().at, Some(at("2026-10-05T22:00:00Z")));
    }

    #[test]
    fn a_postponed_episode_loses_its_old_time() {
        let k = settle(None, &Airing { at: Some(at("2026-10-05T20:00:00Z")), ..Default::default() }, source::TRAKT, &ny(), 0).unwrap();
        let moved = settle(Some(&k), &Airing { day: Some(on("2026-10-19")), ..Default::default() }, source::TMDB, &ny(), 0).unwrap();
        assert_eq!((moved.day, moved.at), (on("2026-10-19"), None));
    }

    #[test]
    fn an_episode_with_no_date_is_not_on_the_calendar() {
        assert_eq!(settle(None, &Airing::default(), source::TMDB, &ny(), 0), None);
    }
}
