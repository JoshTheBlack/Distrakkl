//! Bringing everything over from the previous version.
//!
//! The old database is opened read-only and never changed, so going back is just starting the old
//! version again. Only the last released shape of it (version 55) is understood.
//!
//! The new database is filled in one go. A note is written when it is complete; without that note
//! a later start empties the tables and begins again, so a half-finished import is never used.

use crate::{
    calendar::Kind,
    crypto::Vault,
    facts::{home_zone, only_a_day, source, status},
    ids, names, passkey,
    shares::Page,
};
use aws_lc_rs::{
    cipher::{AES_128, DecryptionContext, PaddedBlockDecryptingKey, UnboundCipherKey},
    hmac,
};
use base64::{Engine, engine::general_purpose::URL_SAFE};
use distrakkl_rules::{day, season::Shape, text};
use distrakkl_store::{Db, Stmt, Val, schema::TABLES, vals};
use jiff::{Timestamp, tz::TimeZone};
use rusqlite::{Connection, OpenFlags, Row};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

pub const VERSION: i64 = 55;

/// What moved, for the administrator to check.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub moved: BTreeMap<&'static str, usize>,
    /// Things left behind, each with the reason.
    pub left: Vec<String>,
}

/// Opens values the previous version sealed. It could also store them as plain text.
pub struct OldKeys(Vec<[u8; 32]>);

impl OldKeys {
    /// Takes the old `ENCRYPTION_KEY`, and any in `ENCRYPTION_KEY_PREVIOUS`.
    pub fn new<'a>(keys: impl IntoIterator<Item = &'a str>) -> Result<Self, String> {
        let read = |k: &str| {
            let raw = URL_SAFE.decode(k.trim().replace('+', "-").replace('/', "_")).ok();
            raw.and_then(|r| r.try_into().ok()).ok_or("The old encryption key isn't in the form the previous version used.".to_string())
        };
        keys.into_iter().filter(|k| !k.trim().is_empty()).map(read).collect::<Result<_, _>>().map(Self)
    }

    /// `Err` when the value is sealed and no key opens it.
    fn open(&self, stored: &str) -> Result<String, ()> {
        let Some(token) = stored.strip_prefix("enc:v1:") else { return Ok(stored.into()) };
        let raw = URL_SAFE.decode(token).map_err(|_| ())?;
        self.0.iter().find_map(|k| unseal(k, &raw)).ok_or(())
    }
}

/// The Fernet format: a version byte, a time, an initial block, the sealed text and a signature.
fn unseal(key: &[u8; 32], raw: &[u8]) -> Option<String> {
    let (signed, tag) = raw.split_at_checked(raw.len().checked_sub(32)?)?;
    if signed.len() < 25 || signed[0] != 0x80 {
        return None;
    }
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &key[..16]), signed, tag).ok()?;
    let iv: [u8; 16] = signed[9..25].try_into().ok()?;
    let mut data = signed[25..].to_vec();
    let k = PaddedBlockDecryptingKey::cbc_pkcs7(UnboundCipherKey::new(&AES_128, &key[16..]).ok()?).ok()?;
    let plain = k.decrypt(&mut data, DecryptionContext::Iv128(iv.into())).ok()?;
    String::from_utf8(plain.to_vec()).ok()
}

/// The parts of the old database, already in the new shape.
#[derive(Default)]
struct Batch {
    rows: BTreeMap<&'static str, Vec<Vec<Val>>>,
}

impl Batch {
    fn add(&mut self, table: &'static str, row: impl Into<Vec<Val>>) {
        let row = row.into();
        debug_assert_eq!(Some(row.len()), TABLES.iter().find(|t| t.name == table).map(|t| t.columns.len()), "{table}");
        self.rows.entry(table).or_default().push(row);
    }
}

type Res<T> = Result<T, String>;

fn s(r: &Row, c: &str) -> String {
    match r.get_ref(c) {
        Ok(rusqlite::types::ValueRef::Text(t)) => String::from_utf8_lossy(t).into_owned(),
        Ok(rusqlite::types::ValueRef::Integer(i)) => i.to_string(),
        _ => String::new(),
    }
}

fn n(r: &Row, c: &str) -> Option<i64> {
    match r.get_ref(c).ok()? {
        rusqlite::types::ValueRef::Integer(i) => Some(i),
        rusqlite::types::ValueRef::Real(f) => Some(f as i64),
        rusqlite::types::ValueRef::Text(t) => std::str::from_utf8(t).ok()?.parse().ok(),
        _ => None,
    }
}

fn j(r: &Row, c: &str) -> Value {
    serde_json::from_str(&s(r, c)).unwrap_or_default()
}

/// The first of the three services with something to say.
fn best<T>(read: impl Fn(&str) -> Option<T>) -> Option<T> {
    ["tmdb", "trakt", "simkl"].iter().find_map(|p| read(p))
}

fn words(r: &Row, what: &str) -> String {
    best(|p| Some(s(r, &format!("{p}_{what}"))).filter(|v| !v.trim().is_empty())).unwrap_or_default()
}

fn each(c: &Connection, sql: &str, mut f: impl FnMut(&Row) -> Res<()>) -> Res<()> {
    let mut st = c.prepare(sql).map_err(|e| format!("{e} in {sql}"))?;
    let mut rows = st.query([]).map_err(|e| e.to_string())?;
    while let Some(r) = rows.next().map_err(|e| e.to_string())? {
        f(r)?;
    }
    Ok(())
}

/// A name for a title nobody described: what its web address says, else its number.
fn stand_in(ids: &Value, key: &str) -> (String, Option<i64>) {
    let slug = ["trakt_slug", "simkl_slug"].iter().find_map(|s| ids[s].as_str()).unwrap_or_default();
    let (words, year) = match slug.rsplit_once('-') {
        Some((w, y)) if y.len() == 4 && (y.starts_with("19") || y.starts_with("20")) => (w, y.parse().ok()),
        _ => (slug, None),
    };
    let name: Vec<String> = words
        .split('-')
        .filter(|w| !w.is_empty())
        .map(|w| w[..w.ceil_char_boundary(1)].to_uppercase() + &w[w.ceil_char_boundary(1)..])
        .collect();
    if name.is_empty() { (format!("Untitled ({})", key.rsplit(':').next().unwrap_or_default()), None) } else { (name.join(" "), year) }
}

/// Finds a title by any name the old database used for it.
#[derive(Default)]
struct Names {
    by_key: HashMap<String, i64>,
    /// Old marks could use the readable name from a title's web address.
    by_slug: HashMap<String, i64>,
}

impl Names {
    fn find(&self, key: &str) -> Option<i64> {
        self.by_key.get(key).or_else(|| self.by_slug.get(key)).copied()
    }

    fn matched(&self, media: &str, from: &str, id: &str) -> Option<i64> {
        self.by_key.get(&format!("{media}:{from}:{id}")).copied()
    }
}

pub fn open(path: &Path) -> Res<Connection> {
    let c =
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| e.to_string())?;
    let version: i64 =
        c.query_row("SELECT version FROM schema_version", [], |r| r.get(0)).map_err(|_| "This isn't a Distrakkl database.".to_string())?;
    if version != VERSION {
        return Err(format!(
            "The old database is version {version}, and only version {VERSION} can be brought over. Start the last 1.3 release once, so that it updates its database, and then start this version again. Nothing has been changed."
        ));
    }
    // One snapshot for the whole import, even if something else is still writing.
    c.execute_batch("BEGIN").map_err(|e| e.to_string())?;
    Ok(c)
}

/// Reads the old database at `old` and fills the new, empty one.
pub async fn run(old: PathBuf, db: &Db, vault: Vault, keys: OldKeys) -> Res<Report> {
    let (batch, report) = tokio::task::spawn_blocking(move || read(&open(&old)?, &vault, &keys)).await.map_err(|e| e.to_string())??;
    let fail = |e: distrakkl_store::Error| e.to_string();
    for t in TABLES {
        db.run(Stmt::new(format!("DELETE FROM {}", t.name), [])).await.map_err(fail)?;
    }
    for t in TABLES {
        let Some(rows) = batch.rows.get(t.name) else { continue };
        let columns: Vec<&str> = t.columns.iter().map(|c| c.0).collect();
        let key: Vec<&str> = t.key.split(", ").collect();
        db.upsert_many(t.name, &key, &columns, rows.clone()).await.map_err(|e| format!("{}: {e}", t.name))?;
    }
    let note = serde_json::to_string(&report).map_err(|e| e.to_string())?;
    db.upsert_many("setting", &["name"], &["name", "value"], vec![vals!["imported", note].to_vec()]).await.map_err(fail)?;
    Ok(report)
}

/// Profile pictures were files beside the database, one folder a person.
pub async fn pictures(old: &Path, files: &dyn crate::storage::Files, db: &Db) {
    let folder = old.with_file_name("user_data");
    let people = db.rows("SELECT id FROM person", &[]).await.unwrap_or_default();
    for id in people.iter().map(|r| r.int(0)) {
        let Ok(body) = std::fs::read(folder.join(id.to_string()).join("avatar.webp")) else { continue };
        let name = format!("person{id}.webp");
        let Ok(small) = crate::pictures::avatar(&body) else { continue };
        if files.put(&name, small).await.is_ok() {
            let _ = db.run(Stmt::new("UPDATE person SET picture = ? WHERE id = ?", vals![name, id])).await;
        }
    }
}

fn read(c: &Connection, vault: &Vault, keys: &OldKeys) -> Res<(Batch, Report)> {
    let (mut b, mut report) = (Batch::default(), Report::default());
    logos(c, &mut b)?;
    let zones = titles(c, &mut b)?;
    let (names, countries) = zones;
    airings(c, &mut b, &names, &countries)?;
    seasons(c, &mut b, &names)?;
    people(c, &mut b, &mut report, vault, keys)?;
    shares(c, &mut b, &names)?;
    marks(c, &mut b, &mut report, &names)?;
    tracker(c, &mut b, &mut report, &names)?;
    boards(c, &mut b, &mut report, &names)?;
    for (table, rows) in &b.rows {
        report.moved.insert(table, rows.len());
    }
    Ok((b, report))
}

fn logos(c: &Connection, b: &mut Batch) -> Res<()> {
    let mut seen = HashSet::new();
    each(c, "SELECT network, logo_path, light FROM network_logos WHERE logo_path <> ''", |r| {
        let name: String = s(r, "network").chars().take(191).collect();
        if !name.is_empty() && seen.insert(name.clone()) {
            b.add("logo", vals![name, s(r, "logo_path"), n(r, "light")]);
        }
        Ok(())
    })
}

fn titles(c: &Connection, b: &mut Batch) -> Res<(Names, HashMap<i64, String>)> {
    let (mut names, mut countries) = (Names::default(), HashMap::new());
    let mut refs: HashSet<(String, bool, String)> = HashSet::new();
    each(c, "SELECT * FROM titles", |r| {
        let (id, key) = (ids::next(), s(r, "title_key"));
        let movie = s(r, "media") == "movie";
        let country = words(r, "country").to_lowercase();
        let country = country.split([',', ' ']).next().unwrap_or_default().to_string();
        let language = words(r, "language").to_lowercase();
        let genres = best(|p| j(r, &format!("{p}_genres_json")).as_array().filter(|a| !a.is_empty()).cloned()).unwrap_or_default();
        let rating = best(|p| j(r, &format!("{p}_ratings_json")).get(p)?.as_f64()).map(|v| (v * 10.0).round() as i64);
        // Trakt asks for its pictures not to be used without a copy, so it comes last here.
        let poster = ["tmdb", "simkl", "trakt"].iter().map(|p| s(r, &format!("{p}_poster"))).find(|v| !v.is_empty()).unwrap_or_default();
        let described = best(|p| n(r, &format!("{p}_fetched_at"))).unwrap_or(0);
        let who = if !s(r, "tmdb_title").is_empty() {
            source::TMDB
        } else if !s(r, "trakt_title").is_empty() {
            source::TRAKT
        } else {
            source::SIMKL
        };
        let year = best(|p| n(r, &format!("{p}_year")));
        // Some were only ever seen in someone's history, and get their real name within minutes.
        let (name, year) = match words(r, "title") {
            name if name.is_empty() => stand_in(&j(r, "ids_json"), &key),
            name => (name, year),
        };
        let network = words(r, "network");
        let rated = |c: String| names::AGES.iter().any(|a| a.0 == c).then_some(c);
        let age = best(|p| rated(s(r, &format!("{p}_certification")).to_lowercase())).unwrap_or_default();
        let words_for: Vec<String> = j(r, "tmdb_keywords_json")
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|k| Some(k.as_str()?.to_lowercase().replace(['|', ','], " ")))
            .collect();
        let services = ["tmdb", "simkl", "trakt"]
            .iter()
            .enumerate()
            .filter(|(_, p)| !s(r, &format!("{p}_title")).is_empty())
            .map(|(i, _)| 1 << i)
            .sum::<i64>();
        // Some facts are newer than some of the old descriptions, so those titles are described again.
        let whole = !movie && n(r, "tmdb_facts_known") == Some(1);
        b.add(
            "title",
            vals![
                id,
                movie,
                name.as_str(),
                text::sort_key(&name),
                year,
                language.chars().take(20).collect::<String>(),
                country.as_str(),
                network,
                status(&words(r, "status")),
                text::genre_list(genres.iter().filter_map(Value::as_str)),
                words(r, "overview"),
                poster,
                best(|p| n(r, &format!("{p}_runtime"))),
                rating,
                None::<i64>,
                age,
                s(r, "tmdb_show_type"),
                if words_for.is_empty() { String::new() } else { format!("|{}|", words_for.join("|")) },
                j(r, "simkl_ratings_json")["imdb"].as_f64().map(|v| (v * 10.0).round() as i64),
                services,
                who,
                if whole { described } else { described.min(1) },
            ],
        );
        countries.insert(id, country);
        let mut reference = |from: &str, value: String| {
            if !value.is_empty() && value.len() <= 191 && refs.insert((from.into(), movie, value.clone())) {
                b.add("title_ref", vals![from, movie, value, id]);
            }
        };
        if let Some((from, value)) = key.split_once(':').and_then(|(_, k)| k.split_once(':')) {
            reference(from, value.into());
        }
        for (from, value) in j(r, "ids_json").as_object().into_iter().flatten() {
            let value = value.as_str().map(String::from).or_else(|| value.as_i64().map(|v| v.to_string())).unwrap_or_default();
            if ["tmdb", "trakt", "simkl", "tvdb", "imdb", "mal"].contains(&from.as_str()) {
                reference(from, value);
            } else if from == "trakt_slug" || from == "simkl_slug" {
                names.by_slug.entry(value).or_insert(id);
            }
        }
        names.by_key.insert(key, id);
        Ok(())
    })?;
    each(c, "SELECT source, media, service_id, title_key FROM service_ids", |r| {
        let Some(id) = names.find(&s(r, "title_key")) else { return Ok(()) };
        let (from, movie, value) = (s(r, "source"), s(r, "media") == "movie", s(r, "service_id"));
        names.by_key.entry(format!("{}:{from}:{value}", s(r, "media"))).or_insert(id);
        if refs.insert((from.clone(), movie, value.clone())) {
            b.add("title_ref", vals![from, movie, value, id]);
        }
        Ok(())
    })?;
    each(c, "SELECT old_key, title_key FROM title_aliases", |r| {
        if let Some(id) = names.find(&s(r, "title_key")) {
            names.by_key.entry(s(r, "old_key")).or_insert(id);
        }
        Ok(())
    })?;
    Ok((names, countries))
}

/// Simkl's older files wrote midnight, New York or Tokyo time, when they only knew the day.
fn a_guess(at: i64) -> bool {
    ["America/New_York", "Asia/Tokyo"].iter().any(|z| {
        let zone = TimeZone::get(z).unwrap_or(TimeZone::UTC);
        Timestamp::from_second(at).is_ok_and(|t| zone.to_datetime(t).time() == jiff::civil::Time::midnight())
    })
}

fn airings(c: &Connection, b: &mut Batch, names: &Names, countries: &HashMap<i64, String>) -> Res<()> {
    let zones: HashMap<&str, TimeZone> =
        countries.values().map(|c| home_zone(c)).map(|z| (z, TimeZone::get(z).unwrap_or(TimeZone::UTC))).collect();
    let mut seen = HashSet::new();
    each(c, "SELECT * FROM episodes", |r| {
        let Some(id) = names.find(&s(r, "title_key")) else { return Ok(()) };
        let zone = &zones[home_zone(countries.get(&id).map_or("", String::as_str))];
        let timed = |p: &str| n(r, &format!("{p}_air_ts")).filter(|_| n(r, &format!("{p}_date_only")) != Some(1));
        let dated = |p: &str| {
            day::parse(&s(r, &format!("{p}_first_aired"))).filter(|_| s(r, &format!("{p}_first_aired")).len() == 10).or_else(|| {
                n(r, &format!("{p}_air_ts")).filter(|_| n(r, &format!("{p}_date_only")) == Some(1)).map(|t| t.div_euclid(86_400))
            })
        };
        let full = |p: &str| {
            let t = s(r, &format!("{p}_first_aired"));
            (t.len() > 10).then(|| t.parse::<Timestamp>().ok().map(|t| t.as_second())).flatten()
        };
        let listed = best(|p| n(r, &format!("{p}_listed_at"))).or_else(|| best(|p| n(r, &format!("{p}_fetched_at")))).unwrap_or(0);
        if s(r, "media") == "movie" {
            // The old calendar kept one day for a film, without saying where or in what form it opens.
            let on = best(|p| dated(p)).or_else(|| best(timed).map(|t| day::of_moment(t, zone)));
            if let Some(on) = on
                && seen.insert((id, 0, 0))
            {
                b.add("movie_release", vals![id, "", 0, on, source::TMDB, listed]);
            }
            return Ok(());
        }
        let (Some(season), Some(number)) = (n(r, "season").or((!s(r, "number").is_empty()).then_some(1)), n(r, "number")) else {
            return Ok(());
        };
        let at = timed("trakt").or_else(|| full("trakt")).map(|t| (t, source::TRAKT));
        let at = at.or_else(|| timed("simkl").filter(|t| !a_guess(*t)).map(|t| (t, source::SIMKL)));
        let whole_day = at.map(|a| a.0).filter(|t| only_a_day(*t, zone)).map(|t| day::of_moment(t, zone));
        let at = at.filter(|_| whole_day.is_none());
        let there = at.map(|(t, _)| day::of_moment(t, zone));
        let said = best(dated).or(whole_day).or_else(|| timed("simkl").map(|t| day::of_moment(t, zone)));
        // A day more than one away from a known time belongs to an older schedule.
        let Some(on) = said.filter(|d| there.is_none_or(|t| (t - d).abs() <= 1)).or(there) else { return Ok(()) };
        if !seen.insert((id, season, number)) {
            return Ok(());
        }
        let finale = match (s(r, "trakt_episode_type").as_str(), s(r, "tmdb_episode_type").as_str()) {
            ("series_finale", _) => 3,
            ("season_finale", _) | (_, "finale") => 2,
            ("mid_season_finale", _) | (_, "mid_season") => 1,
            _ => 0,
        };
        let from = at.map_or(source::TMDB, |a| a.1);
        let name = words(r, "title");
        b.add(
            "airing",
            vals![
                id,
                season,
                number,
                on,
                at.map(|a| a.0),
                finale,
                name,
                best(|p| n(r, &format!("{p}_runtime"))),
                None::<i64>,
                from,
                listed
            ],
        );
        Ok(())
    })
}

fn seasons(c: &Connection, b: &mut Batch, names: &Names) -> Res<()> {
    let mut seen = HashSet::new();
    each(c, "SELECT * FROM seasons", |r| {
        let Some(id) = names.find(&s(r, "title_key")) else { return Ok(()) };
        let number = n(r, "season").unwrap_or(0);
        let Some(p) = ["tmdb", "trakt", "simkl"].into_iter().find(|p| n(r, &format!("{p}_episode_count")).is_some()) else { return Ok(()) };
        if !seen.insert((id, number)) {
            return Ok(());
        }
        let days: Vec<i64> =
            j(r, &format!("{p}_air_dates_json")).as_array().into_iter().flatten().filter_map(|d| day::parse(d.as_str()?)).collect();
        let shape = Shape::of(&days, n(r, &format!("{p}_episode_count")).unwrap_or(0));
        let name = best(|p| Some(s(r, &format!("{p}_name"))).filter(|v| !v.is_empty())).unwrap_or_default();
        let checked = n(r, &format!("{p}_fetched_at")).unwrap_or(0);
        let weekday = shape.weekday.map(|d| d as i64);
        b.add("season", vals![id, number, shape.episodes, shape.first, shape.last, weekday, name, s(r, "tmdb_poster"), "", checked]);
        Ok(())
    })
}

fn list(v: String) -> String {
    v.split(',').map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(",")
}

fn people(c: &Connection, b: &mut Batch, report: &mut Report, vault: &Vault, keys: &OldKeys) -> Res<()> {
    let mut linked = HashSet::new();
    each(c, "SELECT DISTINCT user_id FROM linked_identities WHERE provider = 'oidc'", |r| {
        linked.insert(n(r, "user_id"));
        Ok(())
    })?;
    let sql = "SELECT u.*, p.*, u.id AS id, EXISTS (SELECT 1 FROM distrakt_months m WHERE m.user_id = u.id) AS tracks, u.created_at AS created_at, d.network_emojis_json, d.default_network_emoji,
        CASE COALESCE(l.post_link_kind, l.preferred_kind) WHEN 'token' THEN 's/' || l.token WHEN 'username' THEN 'u/' || lower(u.username) WHEN 'slug' THEN 'c/' || lower(l.custom_slug) END AS post_link
        , (SELECT i.display_name FROM linked_identities i WHERE i.user_id = u.id AND i.display_name <> '' ORDER BY i.id LIMIT 1) AS known_as
        FROM users u LEFT JOIN share_links l ON l.user_id = u.id LEFT JOIN user_prefs p ON p.user_id = u.id LEFT JOIN distrakt_prefs d ON d.user_id = u.id";
    each(c, sql, |r| {
        let id = n(r, "id");
        let handle = s(r, "username");
        let handle = if handle.is_empty() { format!("person-{}", id.unwrap_or(0)) } else { handle };
        // Someone who only ever came in through another service has no user name, just what they were called there.
        let called = [s(r, "display_name"), s(r, "username"), s(r, "known_as"), handle.clone()];
        let name = called.iter().map(|v| crate::people::tidy(v, 100)).find(|v| !v.is_empty()).unwrap_or_default();
        // The old filters used the same minus sign for "never", so they carry over as written.
        let filter = |media: &str| {
            let each = |c: &str| {
                j(r, c).as_array().into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_lowercase())).collect::<Vec<_>>().join(",")
            };
            let get = |c: &str| list(s(r, &format!("{media}_{c}")));
            let (tv, missing) = (media == "tv", get("missing"));
            // One fact it had to be without, or several with a plus between them.
            let without = |what: &str| missing.split(',').any(|m| m == what);
            let ages = list(s(r, if tv { "show_certifications" } else { "movie_certifications" })).replace("nr", "unknown");
            let how = get("release_types")
                .split(',')
                .map(|t| t.replace('2', "limited").replace('3', "cinema").replace('4', "digital").replace('5', "disc").replace('6', "tv"))
                .collect::<Vec<_>>()
                .join(",");
            let yes = |on: bool| if on { "yes".to_string() } else { String::new() };
            let nowhere = |what: &str, had: String| if without(what) { format!("{had},-unknown") } else { had };
            let mut f: BTreeMap<&str, String> = [
                ("genre", get("genres")),
                ("language", nowhere("language", get("languages"))),
                ("country", nowhere("country", get("countries"))),
                ("network", if tv { each("network_filter_json") } else { String::new() }),
                ("age", ages),
                ("form", if tv { get("show_types") } else { String::new() }),
                ("keyword", each(&format!("{media}_keywords_json"))),
                ("market", if tv { String::new() } else { get("release_countries") }),
                ("release", if tv { String::new() } else { how }),
                ("poster", yes(without("poster"))),
                ("whole", yes(missing.contains('+'))),
                ("shared", yes(n(r, &format!("{media}_single_service")) == Some(1))),
                ("placed", yes(tv && n(r, "tv_sparse_no_network") == Some(1))),
                // The previous version couldn't leave these out, and they were most of what it showed.
                ("known", yes(true)),
            ]
            .into();
            f.retain(|_, v| !v.is_empty());
            f
        };
        let start = kind_of(&s(r, "endpoint")).filter(|k| *k != Kind::Premieres).map_or("", Kind::slug);
        let (shows, films) = (filter("tv"), filter("movie"));
        // An introduction to something they were using already would only be in the way.
        let mut told = vec![];
        if shows.len() > 1 || films.len() > 1 {
            told.push("calendar");
        }
        if n(r, "tracks") == Some(1) {
            told.push("distrakt");
        }
        let prefs = json!({
            "filter": shows,
            "films": films,
            "seen": told,
            "paused": n(r, "filters_paused") == Some(1),
            "posters": s(r, "card_style") == "poster",
            "start": start,
            "emoji": j(r, "network_emojis_json"),
            "default_emoji": Some(s(r, "default_network_emoji")).filter(|v| !v.is_empty()).unwrap_or(":tv:".into()),
            "link": s(r, "post_link"),
        });
        // Someone who already signs in through the provider never needs the old password again.
        let password = Some(s(r, "password_hash")).filter(|v| !v.is_empty() && !linked.contains(&id));
        b.add(
            "person",
            vals![
                id,
                name.chars().take(191).collect::<String>(),
                handle.to_lowercase(),
                None::<String>,
                n(r, "is_admin").unwrap_or(0),
                n(r, "is_disabled").unwrap_or(0),
                s(r, "timezone"),
                None::<String>,
                password,
                prefs.to_string(),
                n(r, "created_at").unwrap_or(0),
                n(r, "last_login_at").unwrap_or(0),
            ],
        );
        Ok(())
    })?;
    each(c, "SELECT * FROM linked_identities", |r| {
        let (person, service, remote) = (n(r, "user_id"), s(r, "provider"), s(r, "provider_user_id"));
        if service == "oidc" {
            // Stored as the provider's address and the person's number there, joined by a "#".
            if let Some((issuer, subject)) = remote.split_once('#') {
                b.add("identity", vals![issuer, subject, person, n(r, "created_at").unwrap_or(0)]);
            }
            return Ok(());
        }
        if service == "plex" {
            return Ok(());
        }
        let (Ok(access), Ok(refresh)) = (keys.open(&s(r, "access_token")), keys.open(&s(r, "refresh_token"))) else {
            report.left.push(format!("A {service} link: its encryption key wasn't supplied. That person needs to link {service} again."));
            return Ok(());
        };
        if access.is_empty() {
            return Ok(());
        }
        let purpose = format!("link/{}/{service}", person.unwrap_or(0));
        let secret = vault.seal(&purpose, &json!({"access": access, "refresh": refresh}).to_string());
        b.add("link", vals![person, service, remote, s(r, "display_name"), secret, n(r, "token_expires_at").unwrap_or(0), "{}", 0, 0]);
        Ok(())
    })?;
    each(c, "SELECT * FROM passkeys", |r| {
        let raw: Vec<u8> = r.get("public_key").unwrap_or_default();
        let Some(key) = passkey::from_cose(&raw, n(r, "sign_count").unwrap_or(0) as u32) else {
            report.left.push("A passkey of an unusual kind. Its owner needs to add it again.".into());
            return Ok(());
        };
        let data = serde_json::to_string(&key).unwrap_or_default();
        let used = n(r, "last_used_at").unwrap_or(0);
        b.add("passkey", vals![s(r, "credential_id"), n(r, "user_id"), s(r, "name"), data, n(r, "created_at"), used]);
        Ok(())
    })?;
    // What each setting was called, and what it is called now.
    let plain = [
        ("trakt_client_id", "trakt_client_id"),
        ("simkl_client_id", "simkl_client_id"),
        ("sonarr_url", "sonarr_url"),
        ("sonarr_quality_profile_id", "sonarr_profile"),
        ("sonarr_root_folder", "sonarr_folder"),
        ("radarr_url", "radarr_url"),
        ("radarr_quality_profile_id", "radarr_profile"),
        ("radarr_root_folder", "radarr_folder"),
        ("seer_url", "seer_url"),
        ("radarr_minimum_availability", "radarr_available"),
        ("tmdb_language", "tmdb_language"),
        ("tmdb_region", "region"),
        ("timezone", "zone"),
    ];
    let mut keep = |name: &str, value: String| {
        if let Some((_, now)) = plain.iter().find(|p| p.0 == name)
            && !["", "0", "null"].contains(&value.as_str())
        {
            b.add("setting", vals![*now, value]);
        }
    };
    each(c, "SELECT name, value FROM app_settings", |r| {
        let (name, value) = (s(r, "name"), s(r, "value"));
        // Older releases kept every setting in one row of JSON.
        if let Ok(Value::Object(all)) = serde_json::from_str::<Value>(&value) {
            all.iter().for_each(|(n, v)| keep(n, v.as_str().map_or_else(|| v.to_string(), String::from)));
        }
        keep(&name, value);
        Ok(())
    })?;
    each(c, "SELECT name, value FROM app_secrets", |r| {
        let name = s(r, "name");
        // The old instance-wide Trakt login has no use now: each person links their own.
        if ["trakt_access_token", "trakt_refresh_token"].contains(&name.as_str()) {
            return Ok(());
        }
        match keys.open(&s(r, "value")) {
            Ok(v) if !v.is_empty() => b.add("setting", vals![name.as_str(), vault.seal(&format!("setting/{name}"), &v)]),
            Ok(_) => {}
            Err(()) => report.left.push(format!("The setting {name}: its encryption key wasn't supplied. Enter it again in the settings.")),
        }
        Ok(())
    })
}

/// What the previous version called each calendar.
fn kind_of(endpoint: &str) -> Option<Kind> {
    Some(match endpoint {
        "shows/premieres" => Kind::Premieres,
        "shows/new" => Kind::Series,
        "shows/finales" => Kind::Finales,
        "shows" => Kind::All,
        "movies" => Kind::Movies,
        _ => return None,
    })
}

/// Addresses people have already given out keep working, and ones they gave up stay out of reach.
fn shares(c: &Connection, b: &mut Batch, names: &Names) -> Res<()> {
    let sql = "SELECT l.*, lower(u.username) AS handle, p.share_watch_history FROM share_links l JOIN users u ON u.id = l.user_id LEFT JOIN user_prefs p ON p.user_id = l.user_id";
    let (mut seen, mut pages) = (HashSet::new(), vec![]);
    each(c, sql, |r| {
        let person = n(r, "user_id");
        for (on, path, name) in [("enabled_token", "s", "token"), ("enabled_username", "u", "handle"), ("enabled_slug", "c", "custom_slug")]
        {
            let name = s(r, name);
            let path = format!("{path}/{name}");
            if n(r, on) == Some(1) && !name.is_empty() && seen.insert(path.clone()) {
                let id = ids::next();
                pages.push((person, id));
                let page = Page {
                    kind: kind_of(&s(r, "endpoint")).unwrap_or(Kind::Premieres),
                    posters: s(r, "card_style") == "poster",
                    zone: s(r, "timezone"),
                    opens: String::new(),
                    seen: n(r, "share_watch_history") == Some(1),
                };
                b.add("share", vals![id, path, person, page.write(), n(r, "created_at").unwrap_or(0)]);
            }
        }
        Ok(())
    })?;
    each(c, "SELECT * FROM retired_identifiers", |r| {
        let (kind, name) = (s(r, "kind"), s(r, "value"));
        let path = match kind.as_str() {
            "token" => format!("s/{name}"),
            "username" => format!("u/{}", name.to_lowercase()),
            _ => format!("c/{}", name.to_lowercase()),
        };
        if path.len() <= 191 && seen.insert(path.clone()) {
            b.add("retired", vals![path, n(r, "user_id").unwrap_or(0), n(r, "retired_at").unwrap_or(0)]);
        }
        Ok(())
    })?;
    // Titles were chosen once for all of someone's pages; now each page has its own.
    let mut chosen = HashSet::new();
    each(c, "SELECT * FROM share_highlights", |r| {
        let (person, Some(title)) = (n(r, "user_id"), names.find(&s(r, "title_key"))) else { return Ok(()) };
        let month = n(r, "year").unwrap_or(0) * 12 + n(r, "month").unwrap_or(1) - 1;
        for (_, page) in pages.iter().filter(|p| p.0 == person) {
            if chosen.insert((*page, month, title)) {
                b.add("featured", vals![*page, month, title, person]);
            }
        }
        Ok(())
    })
}

fn marks(c: &Connection, b: &mut Batch, report: &mut Report, names: &Names) -> Res<()> {
    let (mut seen, mut lost) = (HashSet::new(), 0);
    each(c, "SELECT * FROM not_watching_shows", |r| {
        let (person, key) = (n(r, "user_id"), s(r, "item_id"));
        match names.find(&key).or_else(|| names.find(&unescape(&key))) {
            Some(t) if seen.insert((person, t)) => b.add("hidden", vals![person, t, n(r, "created_at").unwrap_or(0)]),
            Some(_) => {}
            None => lost += 1,
        }
        Ok(())
    })?;
    if lost > 0 {
        report.left.push(format!("{lost} \"not watching\" marks for titles the old database no longer describes. If one of them airs again, it will show up unmarked."));
    }
    Ok(())
}

/// Undoes `%C3%A0` in names that came from a web address.
fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        let code = (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn tracker(c: &Connection, b: &mut Batch, report: &mut Report, names: &Names) -> Res<()> {
    let mut seen = HashSet::new();
    each(c, "SELECT * FROM watch_plays", |r| {
        let Some(t) = names.find(&s(r, "title_key")) else { return Ok(()) };
        let row = (n(r, "user_id"), t, n(r, "season").unwrap_or(0), n(r, "number").unwrap_or(0), n(r, "watched_at").unwrap_or(0));
        // The same viewing reported by two services at the same second is one viewing.
        if seen.insert(row) {
            b.add(
                "play",
                vals![
                    row.0,
                    row.1,
                    row.2,
                    row.3,
                    row.4,
                    if s(r, "source") == "local" { "here".into() } else { s(r, "source") },
                    s(r, "play_id")
                ],
            );
        }
        Ok(())
    })?;
    let mut lost = 0;
    // Seasons that are followed, or were finished or given up.
    let mut settled = HashSet::new();
    each(c, "SELECT * FROM distrakt_user_seasons", |r| {
        let Some(t) = names.matched(&s(r, "media"), &s(r, "match_source"), &s(r, "match_id")) else {
            lost += 1;
            return Ok(());
        };
        let season = n(r, "season").unwrap_or(1);
        // Specials have no end, so they could never be finished.
        if season > 0 && settled.insert((n(r, "user_id"), t, season)) {
            b.add("tracked", vals![n(r, "user_id"), t, season, n(r, "created_at").unwrap_or(0), "watching"]);
        }
        Ok(())
    })?;
    let mut closed = HashSet::new();
    each(c, "SELECT user_id, month FROM distrakt_months WHERE closed = 1", |r| {
        closed.insert((n(r, "user_id"), s(r, "month")));
        Ok(())
    })?;
    let mut seen = HashSet::new();
    let mut coming = vec![];
    each(c, "SELECT * FROM distrakt_month_records", |r| {
        let (Some(t), Some(month)) =
            (names.matched(&s(r, "media"), &s(r, "match_source"), &s(r, "match_id")), day::parse_month(&s(r, "month")))
        else {
            lost += 1;
            return Ok(());
        };
        let (person, season) = (n(r, "user_id"), n(r, "season").unwrap_or(1));
        let kind = match s(r, "kind").as_str() {
            "series_premiere" => "new",
            "season_premiere" => "returning",
            "abandoned" => "abandoned",
            _ => "completed",
        };
        if seen.insert((person, month, t, season, kind)) {
            // The old form came wrapped in the backticks that the layout now supplies.
            let note = s(r, "abandoned_form").trim_matches('`').to_string();
            // Counts of premieres were only filled in when a month ended. Before that they were 0,
            // which would otherwise be taken for the final count.
            let counted = !["new", "returning"].contains(&kind) || closed.contains(&(person, s(r, "month"))) && n(r, "total") > Some(0);
            let (watched, total) = if counted { (n(r, "watched"), n(r, "total")) } else { (None, None) };
            let created = n(r, "created_at").unwrap_or(0);
            if !["new", "returning"].contains(&kind) {
                settled.insert((person, t, season));
            } else if !closed.contains(&(person, s(r, "month"))) {
                coming.push((person, t, season, created));
            }
            b.add("month_line", vals![person, month, t, season, kind, watched, total, note, created]);
        }
        Ok(())
    })?;
    // The old version followed a premiere only once it had aired. Here everything among the
    // premieres of a month that isn't over is followed.
    for (person, t, season, created) in coming {
        if season > 0 && settled.insert((person, t, season)) {
            b.add("tracked", vals![person, t, season, created, "watching"]);
        }
    }
    if lost > 0 {
        report.left.push(format!("{lost} tracker entries for titles that could not be identified."));
    }
    Ok(())
}

fn boards(c: &Connection, b: &mut Batch, report: &mut Report, names: &Names) -> Res<()> {
    let mut main = HashMap::new();
    each(c, "SELECT * FROM tier_boards ORDER BY sort_order, id", |r| {
        let (id, list) = (ids::next(), ids::next());
        let name = Some(s(r, "name")).filter(|v| !v.trim().is_empty()).unwrap_or("Rankings".into());
        b.add("board", vals![id, n(r, "user_id"), name, 1, main.len() as i64, n(r, "created_at").unwrap_or(0)]);
        let (label, rules) = match s(r, "media_scope").as_str() {
            "show" => ("Shows", json!({"movie": false})),
            "movie" => ("Movies", json!({"movie": true})),
            _ => ("Everything", json!({})),
        };
        b.add("board_list", vals![list, id, label, rules.to_string(), 0]);
        main.insert(n(r, "id"), (id, list));
        Ok(())
    })?;
    // Tiers were ordered by a number people typed. Ones ranked separately become lists of their own.
    let (mut tiers, mut place) = (HashMap::new(), HashMap::new());
    each(c, "SELECT * FROM tier_categories ORDER BY rank_priority DESC, sort_order, id", |r| {
        let Some(&(board, first)) = main.get(&n(r, "board_id")) else { return Ok(()) };
        let label = Some(s(r, "label")).filter(|v| !v.trim().is_empty()).unwrap_or("Tier".into());
        let list = if n(r, "is_isolated") == Some(1) {
            let list = ids::next();
            let at = place.entry((board, -1)).and_modify(|p| *p += 1).or_insert(1);
            b.add("board_list", vals![list, board, label.as_str(), "{}", *at]);
            list
        } else {
            first
        };
        let at = place.entry((list, 0)).and_modify(|p| *p += 1).or_insert(0);
        let id = ids::next();
        b.add("tier", vals![id, list, label, s(r, "colour"), *at, None::<i64>, ""]);
        tiers.insert(n(r, "id"), (list, id));
        Ok(())
    })?;
    let (mut seen, mut lost) = (HashSet::new(), 0);
    each(c, "SELECT * FROM tier_items ORDER BY board_id, category_id, rank_in_category, id", |r| {
        let (Some(&(board, _)), Some(t)) =
            (main.get(&n(r, "board_id")), names.matched(&s(r, "media"), &s(r, "match_source"), &s(r, "match_id")))
        else {
            lost += 1;
            return Ok(());
        };
        let season = n(r, "season").unwrap_or(0);
        if seen.insert((board, t, season)) {
            let (list, tier) = tiers.get(&n(r, "category_id")).copied().unzip();
            b.add(
                "board_item",
                vals![board, t, season, list, tier, n(r, "rank_in_category").unwrap_or(0), n(r, "created_at").unwrap_or(0), None::<i64>],
            );
        }
        Ok(())
    })?;
    if lost > 0 {
        report.left.push(format!("{lost} ranked titles that could not be identified."));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_sealed_by_the_old_version_open() {
        // Sealed by the previous version's own library, with a throwaway key.
        let key = "dGhyb3dhd2F5IHRlc3Qga2V5LCAzMiBieXRlcyBvayE=";
        let sealed = "enc:v1:gAAAAABrKgw6s4nzhEsWAV6UDGS7VnKbCl51y1HB8a0wRptn1KV200R-rJbxIKgC23Aig0M-7xk07X0wWFETXugV7FwAcGu_ow==";
        let keys = OldKeys::new([key]).unwrap();
        assert_eq!(keys.open(sealed).as_deref(), Ok("hello"));
        assert_eq!(keys.open("never sealed").as_deref(), Ok("never sealed"));
        assert_eq!(OldKeys::new([]).unwrap().open(sealed), Err(()));
        assert_eq!(keys.open(&sealed.replace("7xk07", "7xk08")), Err(()), "a changed value must not open");
        assert!(OldKeys::new(["short"]).is_err());
    }

    #[test]
    fn names_from_web_addresses_are_unescaped() {
        assert_eq!(unescape("esc%C3%A0ndalo"), "escàndalo");
        assert_eq!(unescape("100%"), "100%");
    }

    #[test]
    fn titles_without_a_name_get_one_from_their_address() {
        assert_eq!(stand_in(&json!({"trakt_slug": "drop-dead-fred-1991"}), ""), ("Drop Dead Fred".into(), Some(1991)));
        assert_eq!(stand_in(&json!({"simkl_slug": "élite"}), ""), ("Élite".into(), None));
        assert_eq!(stand_in(&json!({}), "movie:tmdb:12"), ("Untitled (12)".into(), None));
    }
}
