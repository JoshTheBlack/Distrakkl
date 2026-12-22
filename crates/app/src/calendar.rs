//! What airs when, for one person.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    ids::{self, now},
    titles::marks,
};
use distrakkl_rules::{
    day,
    filter::{Facts as Seen, Filter, Why},
    ics,
    text::sort_key,
};
use distrakkl_store::{Stmt, Val, vals};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The first episode of new shows.
    Series,
    /// The first episode of any season.
    Premieres,
    /// The last episode of a season or show, and mid-season finales.
    Finales,
    /// Every episode.
    All,
    /// Film releases.
    Movies,
    /// Everything of what you're watching or intend to.
    Watching,
}

impl Kind {
    pub const EVERY: [(Kind, &'static str, &'static str); 6] = [
        (Kind::Series, "series", "Series premieres"),
        (Kind::Premieres, "premieres", "All premieres"),
        (Kind::Finales, "finales", "Finales"),
        (Kind::All, "all", "All episodes"),
        (Kind::Movies, "movies", "Films"),
        (Kind::Watching, "watching", "Watching"),
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Self::EVERY.iter().find(|k| k.1 == s).map(|k| k.0)
    }

    pub fn slug(self) -> &'static str {
        Self::EVERY.iter().find(|k| k.0 == self).map_or("", |k| k.1)
    }

    pub fn label(self) -> &'static str {
        Self::EVERY.iter().find(|k| k.0 == self).map_or("", |k| k.2)
    }

    /// Whether a month of these fits on one page.
    pub fn by_month(self) -> bool {
        self != Kind::All
    }
}

/// What someone wants to see.
#[derive(Clone, Debug)]
pub struct Ask {
    pub kind: Kind,
    /// Both days are included.
    pub from: i64,
    pub to: i64,
    pub filter: Filter,
    /// Show what the filter or the person hid as well, marked as such.
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Mark {
    #[default]
    None,
    Watching,
    Hidden,
}

/// One title on one day: an episode, several of one season, or a film.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Card {
    pub title: i64,
    pub movie: bool,
    pub name: String,
    pub year: Option<i64>,
    pub network: String,
    pub country: String,
    pub language: String,
    pub genres: Vec<String>,
    #[serde(skip)]
    pub poster: String,
    /// The address of its picture, if it has one.
    #[serde(rename = "poster")]
    pub picture: Option<String>,
    /// The day it is on your calendar, such as 2026-10-05.
    #[serde(serialize_with = "as_date")]
    #[schema(value_type = String)]
    pub day: i64,
    /// The moment it airs, in seconds since 1970, when that is known.
    pub at: Option<i64>,
    pub season: i64,
    /// The first and last episode number. The same for a single episode, and 0 for a film.
    pub first: i64,
    pub last: i64,
    pub episodes: i64,
    pub episode_name: String,
    pub runtime: Option<i64>,
    #[serde(skip)]
    pub popularity: Option<i64>,
    /// 1 mid-season finale, 2 season finale, 3 the end of the show.
    pub finale: i64,
    /// For a film: how it is released.
    pub release: &'static str,
    pub mark: Mark,
    /// Why the filter leaves it out, when it was asked to be shown anyway.
    #[schema(value_type = Option<String>)]
    pub left_out: Option<Why>,
}

pub fn as_date<S: serde::Serializer>(d: &i64, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(&day::date(*d))
}

impl Card {
    /// Which episodes, or how a film is released.
    pub fn code(&self) -> String {
        if self.movie { self.release.into() } else { ics::numbers(self.season, self.first, self.last, self.episodes) }
    }

    /// What is special about it, if anything.
    pub fn occasion(&self) -> Option<&'static str> {
        match (self.first, self.season, self.finale) {
            _ if self.movie => None,
            (1, s, 2..) if self.episodes > 1 => Some(if s == 1 { "New series" } else { "Full season" }),
            (1, 1, _) => Some("New series"),
            (1, 2.., _) => Some("New season"),
            (_, _, 3) => Some("Series finale"),
            (_, _, 2) => Some("Season finale"),
            (_, _, 1) => Some("Mid-season finale"),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Serialize, ToSchema)]
pub struct Found {
    pub cards: Vec<Card>,
    /// How many titles the filter left out, by reason.
    pub left_out: BTreeMap<String, usize>,
    /// How many titles you hid yourself.
    pub hidden: usize,
}

/// Films TMDB gives less attention than this, times 100, count as hardly heard of.
const KNOWN: i64 = 200;

const RELEASES: [&str; 7] = ["Release", "Premiere", "Limited release", "In cinemas", "Digital", "On disc", "On TV"];

/// What a person has said about titles.
#[derive(Default)]
pub struct Marks {
    pub watching: HashSet<i64>,
    pub hidden: HashSet<i64>,
    /// Anything they've ever watched, which their filter never hides.
    pub watched: HashSet<i64>,
}

impl Marks {
    pub fn of(&self, title: i64) -> Mark {
        // Something hidden can still be on Distrakt, which hiding never changes.
        if self.hidden.contains(&title) {
            Mark::Hidden
        } else if self.watching.contains(&title) {
            Mark::Watching
        } else {
            Mark::None
        }
    }
}

impl App {
    pub async fn marks(&self, person: i64) -> Res<Marks> {
        let sql = "SELECT 1, title FROM tracked WHERE person = ? AND state <> 'dismissed' UNION SELECT 1, title FROM to_watch WHERE person = ? UNION SELECT 2, title FROM hidden WHERE person = ? UNION SELECT 3, title FROM play WHERE person = ?";
        let mut m = Marks::default();
        for r in self.db.rows(sql, &vals![person, person, person, person]).await? {
            match r.int(0) {
                1 => m.watching.insert(r.int(1)),
                2 => m.hidden.insert(r.int(1)),
                _ => m.watched.insert(r.int(1)),
            };
        }
        Ok(m)
    }

    pub async fn mark_of(&self, person: i64, title: i64) -> Res<Mark> {
        Ok(self.marks(person).await?.of(title))
    }

    fn region(&self) -> String {
        self.setting("region").map_or("us".into(), |r| r.to_lowercase())
    }

    pub async fn calendar(&self, u: &User, q: &Ask) -> Res<Found> {
        if q.to < q.from || q.to - q.from > 400 {
            return Err(Fail::bad("Ask for up to 400 days at a time."));
        }
        let mut m = self.marks(u.id).await?;
        let mine: Vec<i64> = m.watching.iter().copied().collect();
        let mut out = vec![];
        if q.kind != Kind::Movies {
            out = self.episodes(u, q, &mine).await?;
        }
        if matches!(q.kind, Kind::Movies | Kind::Watching) {
            out.extend(self.films(q, &mine).await?);
        }

        let mut found = Found::default();
        let (mut hid, mut left): (HashSet<i64>, HashMap<i64, Why>) = Default::default();
        m.watched.extend(&m.watching);
        out.retain_mut(|c| {
            c.mark = m.of(c.title);
            if c.mark == Mark::Hidden {
                hid.insert(c.title);
                return q.hidden;
            }
            // Something they already watch is never hidden by a filter, only by themselves.
            if q.kind == Kind::Watching || m.watched.contains(&c.title) {
                return true;
            }
            let genres = c.genres.join("|");
            let facts = Seen {
                genres: &genres,
                language: &c.language,
                country: &c.country,
                network: &c.network,
                poster: !c.poster.is_empty(),
                obscure: c.movie && c.popularity.is_some_and(|p| p < KNOWN),
            };
            c.left_out = q.filter.hides(&facts);
            if let Some(why) = c.left_out {
                left.insert(c.title, why);
            }
            c.left_out.is_none() || q.hidden
        });
        found.hidden = hid.len();
        for why in left.into_values() {
            *found.left_out.entry(format!("{why:?}").to_lowercase()).or_default() += 1;
        }
        out.sort_by_cached_key(|c| (c.day, c.at.is_none(), c.at, sort_key(&c.name), c.season));
        for c in &mut out {
            c.picture = self.poster(&c.poster, 168);
        }
        found.cards = out;
        Ok(found)
    }

    async fn episodes(&self, u: &User, q: &Ask, mine: &[i64]) -> Res<Vec<Card>> {
        let which = match q.kind {
            Kind::Series => " AND a.season = 1 AND a.number = 1",
            Kind::Premieres => " AND a.season > 0 AND a.number = 1",
            Kind::Finales => " AND a.finale > 0",
            _ => "",
        };
        // A day either side, because someone's own day can differ from the day it airs where it airs.
        let sql = format!(
            "SELECT a.title, a.season, a.number, a.day, a.at, a.finale, a.name, a.runtime, t.name, t.year, t.network, t.country, t.language, t.genres, t.poster, t.runtime, t.popularity FROM airing a JOIN title t ON t.id = a.title WHERE a.day BETWEEN ? AND ?{which}"
        );
        let span = vals![q.from - 1, q.to + 1].to_vec();
        let rows = if q.kind == Kind::Watching {
            let mut all = vec![];
            for part in mine.chunks(self.db.max_values().min(900) - 2) {
                let mut args = span.clone();
                args.extend(part.iter().map(|i| Val::from(*i)));
                all.extend(self.db.rows(&format!("{sql} AND a.title IN ({})", marks(part.len())), &args).await?);
            }
            all
        } else {
            self.db.rows(&sql, &span).await?
        };
        let mut place: HashMap<(i64, i64, i64), usize> = HashMap::new();
        let mut out: Vec<Card> = vec![];
        for mut r in rows {
            let (title, season, number, at) = (r.int(0), r.int(1), r.int(2), r.opt_int(4));
            let on = at.map_or(r.int(3), |t| day::of_moment(t, &u.zone));
            if on < q.from || on > q.to {
                continue;
            }
            if let Some(&i) = place.get(&(on, title, season)) {
                let c = &mut out[i];
                if number < c.first {
                    c.episode_name = r.take(6);
                }
                (c.first, c.last) = (c.first.min(number), c.last.max(number));
                c.at = c.at.min(at).or(c.at).or(at);
                c.finale = c.finale.max(r.int(5));
                c.episodes += 1;
                continue;
            }
            place.insert((on, title, season), out.len());
            out.push(Card {
                title,
                movie: false,
                name: r.take(8),
                year: r.opt_int(9),
                network: r.take(10),
                country: r.take(11),
                language: r.take(12),
                genres: r.text(13).split('|').filter(|g| !g.is_empty()).map(String::from).collect(),
                poster: r.take(14),
                picture: None,
                day: on,
                at,
                season,
                first: number,
                last: number,
                episodes: 1,
                episode_name: r.take(6),
                runtime: r.opt_int(7).or(r.opt_int(15)),
                finale: r.int(5),
                popularity: r.opt_int(16),
                release: "",
                mark: Mark::None,
                left_out: None,
            });
        }
        Ok(out)
    }

    async fn films(&self, q: &Ask, mine: &[i64]) -> Res<Vec<Card>> {
        let region = self.region();
        // A date from the person's own country replaces the one that doesn't say where it applies.
        let sql = "SELECT r.title, r.kind, r.day, t.name, t.year, t.country, t.language, t.genres, t.poster, t.runtime, t.popularity FROM movie_release r JOIN title t ON t.id = r.title
            WHERE r.day BETWEEN ? AND ? AND (r.region = ? OR (r.region = '' AND NOT EXISTS (SELECT 1 FROM movie_release x WHERE x.title = r.title AND x.region = ?)))";
        let rows = self.db.rows(sql, &vals![q.from, q.to, &region, &region]).await?;
        let mine: HashSet<&i64> = mine.iter().collect();
        Ok(rows
            .into_iter()
            .filter(|r| q.kind != Kind::Watching || mine.contains(&r.int(0)))
            .map(|mut r| Card {
                title: r.int(0),
                movie: true,
                name: r.take(3),
                year: r.opt_int(4),
                network: String::new(),
                country: r.take(5),
                language: r.take(6),
                genres: r.text(7).split('|').filter(|g| !g.is_empty()).map(String::from).collect(),
                poster: r.take(8),
                picture: None,
                day: r.int(2),
                at: None,
                season: 0,
                first: 0,
                last: 0,
                episodes: 1,
                episode_name: String::new(),
                runtime: r.opt_int(9),
                finale: 0,
                popularity: r.opt_int(10),
                release: RELEASES.get(r.int(1) as usize).copied().unwrap_or("Release"),
                mark: Mark::None,
                left_out: None,
            })
            .collect())
    }

    /// Hides a title from the calendar, or stops hiding it. Changes nothing anywhere else.
    pub async fn hide(&self, u: &User, title: i64, on: bool) -> Res<()> {
        self.title_name(title).await?;
        let s = if on {
            let sql = self.db.dialect().upsert("hidden", &["person", "title"], &["person", "title", "created"], 1);
            Stmt::new(sql, vals![u.id, title, ids::now()])
        } else {
            Stmt::new("DELETE FROM hidden WHERE person = ? AND title = ?", vals![u.id, title])
        };
        self.db.run(s).await?;
        Ok(())
    }

    pub async fn title_name(&self, title: i64) -> Res<String> {
        let r = self.db.row("SELECT name FROM title WHERE id = ?", &vals![title]).await?;
        r.map(|mut r| r.take(0)).ok_or_else(|| Fail::missing("title"))
    }

    // ---- Saved views ----

    pub async fn views(&self, u: &User) -> Res<Vec<View>> {
        let rows = self.db.rows("SELECT id, name, query FROM view WHERE person = ? ORDER BY position, id", &vals![u.id]).await?;
        Ok(rows.into_iter().map(|mut r| View { id: r.int(0), name: r.take(1), query: r.take(2) }).collect())
    }

    pub async fn save_view(&self, u: &User, name: &str, query: &str) -> Res<i64> {
        let name: String = name.trim().chars().take(60).collect();
        if name.is_empty() {
            return Err(Fail::bad("Give the view a name."));
        }
        let (kind, filter) = parse_query(query)?;
        if self.views(u).await?.len() >= 50 {
            return Err(Fail::bad("You have 50 saved views. Remove one first."));
        }
        let id = ids::next();
        let sql = "INSERT INTO view (id, person, name, query, position) VALUES (?, ?, ?, ?, ?)";
        self.db.run(Stmt::new(sql, vals![id, u.id, name, write_query(kind, &filter), id])).await?;
        Ok(id)
    }

    pub async fn remove_view(&self, u: &User, id: i64) -> Res<()> {
        self.db.run(Stmt::new("DELETE FROM view WHERE id = ? AND person = ?", vals![id, u.id])).await?;
        Ok(())
    }

    /// Makes the filter in use the one someone's calendar always starts with.
    pub async fn save_filter(&self, u: &User, f: &Filter) -> Res<()> {
        self.save_prefs(u, &u.prefs.clone().with_filter(f)).await
    }

    /// Networks to offer in the filter: those with the most to show lately.
    pub async fn networks(&self, today: i64) -> Res<Arc<Vec<String>>> {
        let known = || self.networks.lock().unwrap_or_else(|e| e.into_inner());
        let (counted, list) = known().clone();
        if now() - counted < 600 && !list.is_empty() {
            return Ok(list);
        }
        let sql = "SELECT t.network, COUNT(*) AS n FROM (SELECT DISTINCT title FROM airing WHERE day BETWEEN ? AND ?) a JOIN title t ON t.id = a.title WHERE t.network <> '' GROUP BY t.network ORDER BY n DESC LIMIT 250";
        let list: Arc<Vec<_>> =
            Arc::new(self.db.rows(sql, &vals![today - 15, today + 30]).await?.into_iter().map(|mut r| r.take(0)).collect());
        *known() = (now(), list.clone());
        Ok(list)
    }
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct View {
    pub id: i64,
    pub name: String,
    /// The page it is, as `kind=premieres&genre=-news`.
    pub query: String,
}

pub fn write_query(kind: Kind, f: &Filter) -> String {
    let mut q = url::form_urlencoded::Serializer::new(String::new());
    q.append_pair("kind", kind.slug());
    q.extend_pairs(f.pairs());
    q.finish()
}

pub fn parse_query(q: &str) -> Res<(Kind, Filter)> {
    if q.len() > 8_000 {
        return Err(Fail::bad("That filter is too long."));
    }
    let pairs: Vec<(String, String)> = url::form_urlencoded::parse(q.as_bytes()).into_owned().collect();
    let kind = pairs
        .iter()
        .find(|p| p.0 == "kind")
        .and_then(|p| Kind::parse(&p.1))
        .ok_or_else(|| Fail::bad("Say which calendar: series, premieres, finales, all, movies or watching."))?;
    Ok((kind, Filter::parse(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_view_reads_back_as_it_was() {
        let (k, f) = parse_query("kind=premieres&genre=-news,drama&network=BBC One&poster=yes&evil=1").unwrap();
        assert_eq!(k, Kind::Premieres);
        let again = write_query(k, &f);
        assert_eq!(parse_query(&again).unwrap(), (k, f));
        assert!(!again.contains("evil"));
        assert!(parse_query("genre=drama").is_err());
    }
}
