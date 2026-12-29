//! What airs when, for one person.

use crate::{
    App,
    auth::User,
    distrakt::maybe_date,
    error::{Fail, Res},
    hooks::Event,
    ids::{self, now},
    images::{self, Logo},
    libraries::Standing,
    titles::{elsewhere, marks, unbar},
};
use distrakkl_rules::{
    day,
    filter::{Facts as Seen, Filter, Why},
    ics,
    text::sort_key,
};
use distrakkl_store::{Row, Stmt, Val, vals};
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
    /// Show what the person hid as well, marked as such.
    pub hidden: bool,
    /// Show what the filter leaves out as well, saying why.
    pub left_out: bool,
    /// Only what the person is watching, whatever the filter says.
    pub mine: bool,
    /// Show this title even when a filter or the person leaves it out, marked as such.
    pub find: Option<i64>,
    /// Point out what was first listed after this moment.
    pub since: Option<i64>,
}

impl Ask {
    pub fn new(kind: Kind, from: i64, to: i64, filter: Filter) -> Self {
        Self { kind, from, to, filter, hidden: false, left_out: false, mine: false, find: None, since: None }
    }

    /// The first and last day of a month.
    pub fn month(month: i64) -> (i64, i64) {
        (day::month_start(month), day::month_start(month + 1) - 1)
    }

    fn mine(&self) -> bool {
        self.mine || self.kind == Kind::Watching
    }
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
#[derive(Clone, Debug, Default, Serialize, ToSchema)]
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
    /// Such as returning or ended.
    pub status: String,
    /// The American age rating, such as tv-ma.
    pub age: String,
    /// What kind of show it is, such as scripted.
    pub form: String,
    /// Out of 100, at TMDB and at IMDb.
    pub rating: Option<i64>,
    pub imdb: Option<i64>,
    #[serde(skip)]
    pub popularity: Option<i64>,
    #[serde(skip)]
    pub keywords: String,
    #[serde(skip)]
    pub services: i64,
    #[serde(skip)]
    pub described: bool,
    /// The network's logo, if it has one.
    pub logo: Option<Logo>,
    /// 1 mid-season finale, 2 season finale, 3 the end of the show.
    pub finale: i64,
    /// For a film: how it is released.
    pub release: &'static str,
    /// The country of that release, when it isn't the usual one.
    pub market: String,
    /// Whether you've seen all of it.
    pub seen: bool,
    /// First listed after the moment you asked about.
    pub new: bool,
    pub mark: Mark,
    pub overview: String,
    /// How far the season it belongs to has got.
    pub in_season: Option<InSeason>,
    /// Its page at each service that lists it.
    pub links: Vec<Link>,
    /// Whose servers could take it is the reader's business, so only their own pages ask for this.
    #[serde(skip)]
    pub servers: Vec<Standing>,
    /// Why the filter leaves it out, when it was asked to be shown anyway.
    #[schema(value_type = Option<String>)]
    pub left_out: Option<Why>,
}

/// The season an episode belongs to.
#[derive(Clone, Debug, Default, Serialize, ToSchema)]
pub struct InSeason {
    pub episodes: i64,
    /// The last day an episode of it aired, and the next day one will.
    #[serde(serialize_with = "maybe_date")]
    #[schema(value_type = Option<String>)]
    pub latest: Option<i64>,
    #[serde(serialize_with = "maybe_date")]
    #[schema(value_type = Option<String>)]
    pub next: Option<i64>,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Link {
    /// Such as trakt.
    pub service: String,
    pub address: String,
}

pub fn as_date<S: serde::Serializer>(d: &i64, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(&day::date(*d))
}

impl Card {
    /// Which episodes, or how a film is released.
    pub fn code(&self) -> String {
        if self.movie && !self.market.is_empty() {
            format!("{} {}", self.release, self.market.to_uppercase())
        } else if self.movie {
            self.release.into()
        } else {
            ics::numbers(self.season, self.first, self.last, self.episodes)
        }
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
    /// Every title and season that is on, whatever anyone's filter makes of it, and whether it has
    /// been described yet.
    #[serde(skip)]
    pub listed: Vec<((i64, i64), bool)>,
    /// Changes when what is listed does, but not with your marks.
    #[serde(skip)]
    pub version: u64,
}

impl Found {
    /// How many titles there are, a show with several episodes counting once.
    pub fn titles(&self) -> usize {
        self.cards.iter().map(|c| c.title).collect::<HashSet<_>>().len()
    }
}

/// How many titles a month of a calendar had when its owner last looked.
#[derive(Debug, Serialize, ToSchema)]
pub struct Tally {
    /// The day they looked, such as 2026-10-05.
    #[serde(serialize_with = "as_date")]
    #[schema(value_type = String)]
    pub day: i64,
    pub titles: i64,
}

/// Films TMDB gives less attention than this, times 100, count as hardly heard of.
const KNOWN: i64 = 200;

/// What a filter calls each kind of film release. The numbers are TMDB's.
pub const RELEASE_NAMES: [&str; 7] = ["", "", "limited", "cinema", "digital", "disc", "tv"];

/// The same in words.
const RELEASES: [&str; 7] = ["Release", "Premiere", "Limited release", "In cinemas", "Digital", "On disc", "On TV"];

pub fn release_label(kind: i64) -> &'static str {
    RELEASES.get(kind as usize).copied().unwrap_or(RELEASES[0])
}

/// What cards need to know about a title, in the order `card` reads it.
const ABOUT: &str = "t.name, t.year, t.network, t.country, t.language, t.genres, t.poster, t.runtime, t.popularity, t.status, t.age, t.form, t.rating, t.imdb, t.services, t.described";

/// A card with everything about the title filled in, from a row where `ABOUT` starts at `at`.
fn card(r: &mut Row, at: usize) -> Card {
    Card {
        name: r.take(at),
        year: r.opt_int(at + 1),
        network: r.take(at + 2),
        country: r.take(at + 3),
        language: r.take(at + 4),
        genres: unbar(r.text(at + 5)),
        poster: r.take(at + 6),
        runtime: r.opt_int(at + 7),
        popularity: r.opt_int(at + 8),
        status: r.take(at + 9),
        age: r.take(at + 10),
        form: r.take(at + 11),
        rating: r.opt_int(at + 12),
        imdb: r.opt_int(at + 13),
        services: r.int(at + 14),
        described: r.int(at + 15) > 1,
        keywords: r.take(at + 16),
        episodes: 1,
        ..Card::default()
    }
}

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

    pub fn region(&self) -> String {
        self.setting("region").map_or("us".into(), |r| r.to_lowercase())
    }

    pub async fn calendar(&self, u: &User, q: &Ask) -> Res<Found> {
        if q.to < q.from || q.to - q.from > 400 {
            return Err(Fail::bad("Ask for up to 400 days at a time."));
        }
        let mut m = self.marks(u.id).await?;
        let mine: Vec<i64> = m.watching.iter().copied().collect();
        let mut out = vec![];
        let never = self.never();
        // Keywords are long, and hardly anyone filters by them.
        let about = format!("{ABOUT}, {}", if q.filter.keyword.is_empty() && never.keyword.is_empty() { "''" } else { "t.keywords" });
        if q.kind != Kind::Movies {
            out = self.episodes(u, q, &mine, &about).await?;
        }
        if matches!(q.kind, Kind::Movies | Kind::Watching) {
            out.extend(self.films(q, &mine, &about).await?);
        }

        let mut found = Found { listed: out.iter().map(|c| ((c.title, c.season), c.described)).collect(), ..Found::default() };
        let (mut hid, mut left): (HashSet<i64>, HashMap<i64, Why>) = Default::default();
        m.watched.extend(&m.watching);
        out.retain_mut(|c| {
            c.mark = m.of(c.title);
            let genres = c.genres.join("|");
            let network = c.network.to_lowercase();
            let facts = Seen {
                movie: c.movie,
                genres: &genres,
                language: &c.language,
                country: &c.country,
                network: &network,
                status: &c.status,
                age: &c.age,
                form: &c.form,
                keywords: &c.keywords,
                services: c.services,
                described: c.described,
                poster: !c.poster.is_empty(),
                obscure: c.movie && c.popularity.is_some_and(|p| p < KNOWN),
            };
            // Something they already watch is never hidden by a filter, only by themselves.
            let kept = q.mine() || m.watched.contains(&c.title);
            // What an administrator doesn't want can only be told once a title is described.
            if !kept && never.hides(&facts).is_some() {
                return false;
            }
            c.left_out = if kept { None } else { q.filter.hides(&facts) };
            if c.left_out.is_none() {
                // Added up, so that the order doesn't matter.
                found.version = found.version.wrapping_add(fingerprint(c));
            }
            if let Some(why) = c.left_out {
                left.insert(c.title, why);
                return q.left_out || q.find == Some(c.title);
            }
            if c.mark == Mark::Hidden {
                hid.insert(c.title);
                return q.hidden || q.find == Some(c.title);
            }
            true
        });
        found.hidden = hid.len();
        for why in left.into_values() {
            *found.left_out.entry(format!("{why:?}").to_lowercase()).or_default() += 1;
        }
        out.sort_by_cached_key(|c| (c.day, c.at.is_none(), c.at, sort_key(&c.name), c.season));
        self.mark_seen(u.id, &m.watched, &mut out).await?;
        let logos = self.logos().await?;
        for c in &mut out {
            c.picture = self.poster(&c.poster, 400);
            c.logo = logos.get(&c.network).and_then(|l| self.logo(l));
        }
        found.cards = out;
        Ok(found)
    }

    /// The card of one title, whatever is on a calendar: a season's first day, or for season 0 and
    /// for a season that began before anyone wrote its days down, what is on next. With `finale` the
    /// day the season ends. A title without any date gets day 0.
    pub async fn card_of(&self, u: &User, title: i64, season: i64, finale: bool) -> Res<Card> {
        let sql = format!(
            "SELECT {ABOUT}, '', t.movie, (SELECT s.poster FROM season s WHERE s.title = t.id AND s.number = ?) FROM title t WHERE t.id = ?"
        );
        let mut r = self.db.row(&sql, &vals![season, title]).await?.ok_or_else(|| Fail::missing("title"))?;
        let mut c = Card { title, season, movie: r.flag(17), ..card(&mut r, 0) };
        if let Some(p) = r.opt_text(18).filter(|p| !p.is_empty()) {
            c.poster = p.into();
        }
        let today = u.today();
        if c.movie {
            let sql = "SELECT kind, day, region FROM movie_release WHERE title = ? AND region IN (?, '') ORDER BY day, kind";
            let rows = self.db.rows(sql, &vals![title, self.region()]).await?;
            let home = rows.iter().any(|r| !r.text(2).is_empty());
            let rows: Vec<_> = rows.iter().filter(|r| home != r.text(2).is_empty()).collect();
            if let Some(r) = rows.iter().find(|r| r.int(1) >= today).or(rows.last()) {
                (c.day, c.release) = (r.int(1), release_label(r.int(0)));
            }
        } else {
            let sql =
                "SELECT season, number, day, at, finale, name, runtime FROM airing WHERE title = ? AND season > 0 ORDER BY season, number";
            let rows = self.db.rows(sql, &vals![title]).await?;
            let on = |r: &Row| r.opt_int(3).map_or(r.int(2), |t| day::of_moment(t, &u.zone));
            let rows: Vec<_> = rows.iter().filter(|r| season == 0 || r.int(0) == season).collect();
            let first = rows.iter().find(|r| season > 0 && r.int(1) == 1);
            let last = rows.iter().rfind(|r| finale && r.int(4) > 0);
            let next = || rows.iter().filter(|r| on(r) >= today).min_by_key(|r| on(r)).or(rows.iter().max_by_key(|r| on(r)));
            if let Some(r) = last.or(first).or_else(next) {
                (c.season, c.day, c.at) = (r.int(0), on(r), r.opt_int(3));
                let same: Vec<_> = rows.iter().filter(|x| x.int(0) == c.season && on(x) == c.day).collect();
                c.first = same.iter().map(|r| r.int(1)).min().unwrap_or(0);
                c.last = same.iter().map(|r| r.int(1)).max().unwrap_or(0);
                c.episodes = same.len() as i64;
                c.finale = same.iter().map(|r| r.int(4)).max().unwrap_or(0);
                c.episode_name = r.text(5).into();
                c.runtime = r.opt_int(6).or(c.runtime);
            }
        }
        self.dress(u, std::slice::from_mut(&mut c)).await?;
        Ok(c)
    }

    /// Adds what is only there to be read: descriptions, how far seasons have got, and links.
    pub async fn dress(&self, u: &User, cards: &mut [Card]) -> Res<()> {
        let mut ids: Vec<i64> = cards.iter().map(|c| c.title).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut words: HashMap<i64, String> = HashMap::new();
        for mut r in self.about("SELECT id, overview FROM title WHERE id IN ({})", &ids).await? {
            words.insert(r.int(0), r.take(1));
        }
        let mut refs: HashMap<i64, Vec<(String, String)>> = HashMap::new();
        for mut r in self.about("SELECT title, source, ref FROM title_ref WHERE title IN ({}) ORDER BY source DESC, ref", &ids).await? {
            refs.entry(r.int(0)).or_default().push((r.take(1), r.take(2)));
        }
        let mut seasons: HashMap<(i64, i64), InSeason> = HashMap::new();
        for r in self.about("SELECT title, number, episodes FROM season WHERE title IN ({})", &ids).await? {
            seasons.entry((r.int(0), r.int(1))).or_default().episodes = r.int(2);
        }
        // A day is a number of ours, so it can be written in.
        let sql = format!(
            "SELECT title, season, MAX(number), MAX(CASE WHEN day <= {0} THEN day END), MIN(CASE WHEN day > {0} THEN day END) FROM airing WHERE title IN ({{}}) GROUP BY title, season",
            u.today()
        );
        for r in self.about(&sql, &ids).await? {
            let s = seasons.entry((r.int(0), r.int(1))).or_default();
            s.episodes = s.episodes.max(r.int(2));
            (s.latest, s.next) = (r.opt_int(3), r.opt_int(4));
        }
        for c in cards {
            c.overview = words.get(&c.title).cloned().unwrap_or_default();
            c.in_season = seasons.get(&(c.title, c.season)).filter(|_| !c.movie).cloned();
            let refs = refs.get(&c.title).map_or(&[][..], |r| r);
            for service in ["tmdb", "trakt", "simkl"] {
                // Some titles have two numbers at one service. One link to it is enough.
                let id = refs.iter().find(|r| r.0 == service);
                if let Some((_, address)) = id.and_then(|r| elsewhere(service, c.movie, &r.1)) {
                    c.links.push(Link { service: service.into(), address });
                }
            }
        }
        Ok(())
    }

    /// Notes which cards show only what someone has seen.
    async fn mark_seen(&self, person: i64, watched: &HashSet<i64>, cards: &mut [Card]) -> Res<()> {
        let mut ids: Vec<i64> = cards.iter().map(|c| c.title).filter(|t| watched.contains(t)).collect();
        ids.sort();
        ids.dedup();
        let mut seen = HashSet::new();
        for part in ids.chunks(self.db.max_values().min(900) - 1) {
            let mut args = vals![person].to_vec();
            args.extend(part.iter().map(|i| Val::from(*i)));
            let sql = format!("SELECT DISTINCT title, season, number FROM play WHERE person = ? AND title IN ({})", marks(part.len()));
            seen.extend(self.db.rows(&sql, &args).await?.iter().map(|r| (r.int(0), r.int(1), r.int(2))));
        }
        for c in cards {
            c.seen =
                !seen.is_empty() && (c.first..=c.last).filter(|n| seen.contains(&(c.title, c.season, *n))).count() as i64 >= c.episodes;
        }
        Ok(())
    }

    async fn episodes(&self, u: &User, q: &Ask, mine: &[i64], about: &str) -> Res<Vec<Card>> {
        let which = match q.kind {
            Kind::Series => " AND a.season = 1 AND a.number = 1",
            Kind::Premieres => " AND a.season > 0 AND a.number = 1",
            Kind::Finales => " AND a.finale > 0",
            _ => "",
        };
        // A day either side, because someone's own day can differ from the day it airs where it airs.
        let sql = format!(
            "SELECT a.title, a.season, a.number, a.day, a.at, a.finale, a.name, a.runtime, a.listed, {about} FROM airing a JOIN title t ON t.id = a.title WHERE a.day BETWEEN ? AND ?{which}"
        );
        let span = vals![q.from - 1, q.to + 1].to_vec();
        let rows = if q.mine() {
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
        let doubles = self.doubles_for(u.id).await?;
        let mut place: HashMap<(i64, i64, i64), usize> = HashMap::new();
        let mut out: Vec<Card> = vec![];
        for mut r in rows {
            let (title, season, number, at) = (r.int(0), r.int(1), r.int(2), r.opt_int(4));
            let on = at.map_or(r.int(3), |t| day::of_moment(t, &u.zone));
            if on < q.from || on > q.to || (q.find != Some(title) && doubles.contains(&(title, season))) {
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
            let whole = card(&mut r, 9);
            out.push(Card {
                title,
                day: on,
                at,
                season,
                first: number,
                last: number,
                episode_name: r.take(6),
                runtime: r.opt_int(7).or(whole.runtime),
                finale: r.int(5),
                new: q.since.is_some_and(|s| r.int(8) > s),
                ..whole
            });
        }
        Ok(out)
    }

    async fn films(&self, q: &Ask, mine: &[i64], about: &str) -> Res<Vec<Card>> {
        let home = self.region();
        let chosen = !q.filter.market.is_empty() || !q.filter.release.is_empty();
        // A date from the person's own country replaces the one that doesn't say where it applies.
        let which = if chosen {
            "(r.region <> '' OR NOT EXISTS (SELECT 1 FROM movie_release x WHERE x.title = r.title AND x.region <> ''))"
        } else {
            "(r.region = ? OR (r.region = '' AND NOT EXISTS (SELECT 1 FROM movie_release x WHERE x.title = r.title AND x.region = ?)))"
        };
        let sql = format!(
            "SELECT r.title, r.kind, r.day, r.region, r.listed, {about} FROM movie_release r JOIN title t ON t.id = r.title WHERE r.day BETWEEN ? AND ? AND {which}"
        );
        let mut args = vals![q.from, q.to].to_vec();
        if !chosen {
            args.extend(vals![&home, &home].to_vec());
        }
        let mine: HashSet<&i64> = mine.iter().collect();
        let mut once = HashSet::new();
        let mut out = vec![];
        let mut rows = self.db.rows(&sql, &args).await?;
        // The usual country first, so that it is the one named when several share a day.
        rows.sort_by_cached_key(|r| (r.text(3) != home, r.text(3).to_string()));
        for mut r in rows {
            let (title, kind, on, region) = (r.int(0), r.int(1), r.int(2), r.take(3));
            let name = RELEASE_NAMES.get(kind as usize).copied().unwrap_or("");
            let counts = if !chosen {
                true
            } else if region.is_empty() {
                // Nobody has said yet where and how it opens.
                r.int(5 + 15) <= 1
            } else {
                (!q.filter.market.is_empty() || region == home) && q.filter.counts(&region, name)
            };
            let counts = counts || (q.find == Some(title) && (region == home || region.is_empty()));
            if !counts || (q.mine() && !mine.contains(&title)) || !once.insert((title, kind, on)) {
                continue;
            }
            out.push(Card {
                title,
                movie: true,
                day: on,
                release: release_label(kind),
                market: if region == home { String::new() } else { region },
                new: q.since.is_some_and(|s| r.int(4) > s),
                ..card(&mut r, 5)
            });
        }
        Ok(out)
    }

    // ---- What changed since last time ----

    /// How many titles a month had on the days someone looked, the latest first.
    pub async fn tallies(&self, u: &User, kind: Kind, month: i64) -> Res<Vec<Tally>> {
        let sql = "SELECT day, titles FROM tally WHERE person = ? AND kind = ? AND month = ? ORDER BY day DESC LIMIT 60";
        let rows = self.db.rows(sql, &vals![u.id, kind.slug(), month]).await?;
        Ok(rows.iter().map(|r| Tally { day: r.int(0), titles: r.int(1) }).collect())
    }

    /// When someone last looked at their calendar before today.
    pub async fn last_look(&self, u: &User) -> Res<Option<i64>> {
        let r = self.db.row("SELECT MAX(at) FROM tally WHERE person = ? AND day < ?", &vals![u.id, u.today()]).await?;
        Ok(r.and_then(|r| r.opt_int(0)))
    }

    /// Notes how many titles a month has today. `known` is what `tallies` said.
    pub async fn note_tally(&self, u: &User, kind: Kind, month: i64, titles: i64, known: &[Tally]) -> Res<()> {
        let same = known.first().is_some_and(|t| t.day == u.today() && t.titles == titles);
        // An administrator looking through someone's eyes isn't them.
        if same || u.seen_by.is_some() {
            return Ok(());
        }
        let row = vals![u.id, kind.slug(), month, u.today(), titles, now()].to_vec();
        let key = ["person", "kind", "month", "day"];
        Ok(self.db.upsert_many("tally", &key, &["person", "kind", "month", "day", "titles", "at"], vec![row]).await?)
    }

    /// The logo of each network.
    pub async fn logos(&self) -> Res<Arc<HashMap<String, images::Mark>>> {
        let known = || self.logos.lock().unwrap_or_else(|e| e.into_inner());
        let (read, all) = known().clone();
        if now() - read < 600 && !all.is_empty() {
            return Ok(all);
        }
        let rows = self.db.rows("SELECT network, path, light FROM logo", &[]).await?;
        let all: Arc<HashMap<_, _>> =
            Arc::new(rows.into_iter().map(|mut r| (r.take(0), images::Mark { path: r.take(1), light: r.opt_int(2) == Some(1) })).collect());
        *known() = (now(), all.clone());
        Ok(all)
    }

    /// Hides a title from the calendar, or stops hiding it. Changes nothing anywhere else.
    pub async fn hide(&self, u: &User, title: i64, on: bool) -> Res<()> {
        self.title_name(title).await?;
        let was = self.db.count("SELECT COUNT(*) FROM hidden WHERE person = ? AND title = ?", &vals![u.id, title]).await? > 0;
        let s = if on {
            let sql = self.db.dialect().upsert("hidden", &["person", "title"], &["person", "title", "created"], 1);
            Stmt::new(sql, vals![u.id, title, ids::now()])
        } else {
            Stmt::new("DELETE FROM hidden WHERE person = ? AND title = ?", vals![u.id, title])
        };
        self.db.run(s).await?;
        self.dealt_with(u.id, title).await?;
        match (was, on) {
            (false, true) => self.tell(u.id, Event::Hidden, title, 0).await,
            (true, false) => drop(self.untell(u.id, Event::Hidden, title).await?),
            _ => {}
        }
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
        let name = crate::people::tidy(name, 60);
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
    pub async fn save_filter(&self, u: &User, kind: Kind, f: &Filter) -> Res<()> {
        let mut p = u.prefs.clone().refilter(kind == Kind::Movies, Some(f));
        // Nobody saves a filter in order not to use it.
        p.paused = false;
        self.save_prefs(u, &p).await
    }

    /// Takes back the last change to the filter for films, or to the other one.
    pub async fn undo_filter(&self, u: &User, films: bool) -> Res<()> {
        let mut p = u.prefs.clone();
        if !p.go_back(films) {
            return Err(Fail::bad("There is nothing left to undo."));
        }
        self.save_prefs(u, &p).await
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

/// The same number for the same thing at the same time.
fn fingerprint(c: &Card) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (c.title, c.day, c.at, c.season, c.first, c.last, c.release, &c.name).hash(&mut h);
    h.finish()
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
