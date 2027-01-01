//! The monthly tracker: which seasons someone follows, how far along they are, and what goes on
//! each month's posts.
//!
//! `tracked` is the list as it is now. `month_line` is the record: what premiered, was finished or
//! was given up in a month. Everything else is worked out from the plays each time it is asked
//! for. A month that is over keeps the counts it ended with.

use crate::{
    App,
    auth::User,
    calendar::as_date,
    error::{Fail, Res},
    history::NO_DATE_BEFORE,
    hooks::Event,
    ids::now,
    images::Logo,
    links::Service,
    titles::Title,
};
use distrakkl_rules::{
    day,
    post::{self, Item, Layout},
    season::{self, Part, Shape},
    text::sort_key,
};
use distrakkl_store::{Error, Row, Stmt, Val, vals};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::RangeInclusive,
};
use utoipa::ToSchema;

/// Only what was watched this recently raises a question, so that linking a service with ten years
/// of history doesn't raise hundreds.
const RECENT: i64 = 30 * 86_400;

/// How many months back a record can go, and how many ahead.
pub const LONG_AGO: i64 = 1_200;
pub const SOON: i64 = 24;

/// The numbers seasons and episodes can have. Some shows count seasons by the year.
pub const SEASONS: RangeInclusive<i64> = 0..=9_999;
pub const EPISODES: RangeInclusive<i64> = 0..=99_999;

/// One season, or one film when `season` is 0.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Line {
    pub title: i64,
    pub season: i64,
    pub name: String,
    pub year: Option<i64>,
    pub network: String,
    pub poster: Option<String>,
    /// A picture of its network.
    pub logo: Option<Logo>,
    pub watched: i64,
    pub total: i64,
    /// The days its first and last episodes air, such as 2026-10-05.
    #[serde(serialize_with = "maybe_date")]
    #[schema(value_type = Option<String>)]
    pub first: Option<i64>,
    #[serde(serialize_with = "maybe_date")]
    #[schema(value_type = Option<String>)]
    pub last: Option<i64>,
    /// The next episode you haven't seen: its number, and the day it airs.
    pub next: Option<Next>,
    /// What each linked service has to do with the count.
    pub reads: Vec<Read>,
    /// Being watched again. Only what was seen since then counts.
    pub again: bool,
    /// Why a finished season is still on the list.
    pub unfiled: Option<String>,
    /// Written down as finished by you, whatever was counted.
    pub by_hand: bool,
    #[serde(skip)]
    pub shape: Shape,
    #[serde(skip)]
    pub form: Option<String>,
    /// The day it became whole, and whether it is.
    #[serde(skip)]
    pub finished: Option<i64>,
}

/// Whether a linked service can say that someone watched this.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    Reads,
    /// The service hasn't been asked yet whether it has the show.
    Unknown,
    /// It doesn't have the show, so nothing watched there will ever count.
    Unlisted,
    /// It refused the login, so what it said last is all there is.
    Broken,
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Read {
    pub service: Service,
    pub standing: Standing,
    /// How many episodes of the season it says were seen.
    pub watched: i64,
    /// When it was last read, in seconds since 1970.
    pub at: i64,
}

/// When something was seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum When {
    #[default]
    Now,
    /// When it aired.
    Aired,
    /// Nobody remembers.
    Unknown,
}

/// How long a message can be. Discord allows people who pay for it twice as much.
pub fn message_limit(nitro: bool) -> usize {
    if nitro { 4_000 } else { 2_000 }
}

/// The number of an episode, when it was seen, and who says so.
type Play = (i64, i64, String);

pub enum Moment {
    When(When),
    At(i64),
}

#[derive(Clone, Copy, Debug, Serialize, ToSchema)]
pub struct Next {
    pub number: i64,
    #[serde(serialize_with = "as_date")]
    #[schema(value_type = String)]
    pub day: i64,
}

pub fn maybe_date<S: serde::Serializer>(d: &Option<i64>, s: S) -> Result<S::Ok, S::Error> {
    match d {
        Some(d) => as_date(d, s),
        None => s.serialize_none(),
    }
}

impl Line {
    fn item(&self) -> Item {
        Item {
            title: self.name.clone(),
            season: self.season,
            network: self.network.clone(),
            year: self.year,
            watched: self.watched,
            shape: self.shape,
            form: self.form.clone().filter(|f| !f.is_empty()),
        }
    }

    pub fn code(&self) -> String {
        if self.season == 0 { String::new() } else { format!("S{:02}", self.season) }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Group {
    #[schema(value_type = String)]
    pub part: Part,
    pub lines: Vec<Line>,
}

/// Something the app can't decide by itself.
#[derive(Debug, Serialize, ToSchema)]
pub struct Question {
    pub line: Line,
    /// Whether it was finished before, and so may be being watched again.
    pub again: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Month {
    /// Such as 2026-12.
    pub month: String,
    pub name: String,
    #[serde(skip)]
    pub number: i64,
    /// The month we are in. Only it has Cleanup and Keepup.
    pub current: bool,
    pub groups: Vec<Group>,
    pub questions: Vec<Question>,
    /// New seasons of shows you've watched before.
    pub returning: Vec<Line>,
    /// On your list, and starting after this month or on a day nobody has said yet.
    pub later: Vec<Line>,
    /// What you put off. It isn't in any post.
    pub backlog: Vec<Line>,
    /// Your history is being read for the first time, so nothing is decided yet.
    pub reading: bool,
}

impl Month {
    pub fn lines(&self, part: Part) -> &[Line] {
        self.groups.iter().find(|g| g.part == part).map_or(&[], |g| &g.lines)
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Written {
    pub name: String,
    /// Each fits in one Discord message.
    pub messages: Vec<String>,
}

/// What someone has seen of a title: for each season, the first time each episode was seen.
type Seen = HashMap<(i64, i64), BTreeMap<i64, i64>>;

struct Tracked {
    title: i64,
    season: i64,
    added: i64,
    state: String,
}

struct Record {
    title: i64,
    season: i64,
    kind: String,
    watched: Option<i64>,
    total: Option<i64>,
    note: String,
    created: i64,
}

/// What the note of a finished season says when its owner marked it as such.
const BY_HAND: &str = "by hand";

const LISTS: [Part; 6] = [Part::New, Part::Returning, Part::Cleanup, Part::Keepup, Part::Completed, Part::Abandoned];

impl App {
    async fn tracked(&self, person: i64) -> Res<Vec<Tracked>> {
        let rows = self.db.rows("SELECT title, season, added, state FROM tracked WHERE person = ?", &vals![person]).await?;
        Ok(rows.into_iter().map(|mut r| Tracked { title: r.int(0), season: r.int(1), added: r.int(2), state: r.take(3) }).collect())
    }

    async fn records(&self, person: i64, month: i64) -> Res<Vec<Record>> {
        let sql = "SELECT title, season, kind, watched, total, note, created FROM month_line WHERE person = ? AND month = ?";
        let rows = self.db.rows(sql, &vals![person, month]).await?;
        Ok(rows
            .into_iter()
            .map(|mut r| Record {
                title: r.int(0),
                season: r.int(1),
                kind: r.take(2),
                watched: r.opt_int(3),
                total: r.opt_int(4),
                note: r.take(5),
                created: r.int(6),
            })
            .collect())
    }

    /// Describes seasons for someone. The third number is when counting starts: 0, or the moment
    /// they began watching it again.
    async fn describe(&self, u: &User, wanted: &[(i64, i64, i64)]) -> Res<Vec<Line>> {
        let mut ids: Vec<i64> = wanted.iter().map(|w| w.0).collect();
        ids.sort_unstable();
        ids.dedup();
        let mut names = HashMap::new();
        for mut r in self.about("SELECT id, name, year, network, poster FROM title WHERE id IN ({})", &ids).await? {
            let poster = r.take(4);
            names.insert(r.int(0), (r.take(1), r.opt_int(2), r.take(3), self.poster(&poster, 60)));
        }
        let logos = self.logos().await?;
        let mut shapes: HashMap<(i64, i64), Shape> = HashMap::new();
        for r in self.about("SELECT title, number, episodes, first, last, weekday FROM season WHERE title IN ({})", &ids).await? {
            let shape = Shape { episodes: r.int(2), first: r.opt_int(3), last: r.opt_int(4), weekday: r.opt_int(5).map(|d| d as usize) };
            shapes.insert((r.int(0), r.int(1)), shape);
        }
        let mut dates: HashMap<(i64, i64), BTreeMap<i64, i64>> = HashMap::new();
        for r in self.about("SELECT title, season, number, day, at FROM airing WHERE title IN ({})", &ids).await? {
            let on = r.opt_int(4).map_or(r.int(3), |t| day::of_moment(t, &u.zone));
            dates.entry((r.int(0), r.int(1))).or_default().insert(r.int(2), on);
        }
        let sql = "SELECT service, secret, synced FROM link WHERE person = ? AND service IN ('trakt', 'simkl') ORDER BY service DESC";
        let linked: Vec<(Service, bool, i64)> = self
            .db
            .rows(sql, &vals![u.id])
            .await?
            .iter()
            .filter_map(|r| Some((Service::parse(r.text(0))?, r.text(1).is_empty(), r.int(2))))
            .collect();
        let (mut there, mut absent) = (HashSet::new(), HashSet::new());
        if !linked.is_empty() {
            let pairs = |rows: Vec<Row>| rows.into_iter().map(|mut r| (r.int(0), r.take(1))).collect::<HashSet<_>>();
            there = pairs(
                self.about("SELECT DISTINCT title, source FROM title_ref WHERE title IN ({}) AND source IN ('trakt', 'simkl')", &ids)
                    .await?,
            );
            absent = pairs(self.about("SELECT title, service FROM absent WHERE title IN ({})", &ids).await?);
        }
        let mut plays: HashMap<(i64, i64), Vec<Play>> = HashMap::new();
        // The person is a number of ours, not text from outside, so it can be written in.
        let sql = format!("SELECT title, season, number, at, service FROM play WHERE person = {} AND title IN ({{}})", u.id);
        for mut r in self.about(&sql, &ids).await? {
            plays.entry((r.int(0), r.int(1))).or_default().push((r.int(2), r.int(3), r.take(4)));
        }
        Ok(wanted
            .iter()
            .filter_map(|&(title, season, since)| {
                let (name, year, network, poster) = names.get(&title)?.clone();
                let on = dates.get(&(title, season));
                let mut shape = shapes.get(&(title, season)).copied().filter(|s| s.episodes > 0).unwrap_or_else(|| {
                    let days: Vec<i64> = on.into_iter().flatten().map(|d| *d.1).collect();
                    let highest = on.into_iter().flatten().map(|d| *d.0).max().unwrap_or(0);
                    Shape::of(&days, highest)
                });
                // Midnight at home can be the day before for the person, and the calendar shows
                // theirs, so the first and last day follow the dates where those are known.
                if let Some(on) = on {
                    shape.first = on.get(&1).copied().or(shape.first);
                    shape.last = shape.last.map(|l| on.get(&shape.episodes).copied().unwrap_or(l));
                }
                let counted = || plays.get(&(title, season)).into_iter().flatten().filter(|p| p.1 >= since);
                let counts: Vec<(i64, i64, &str)> = counted().map(|p| (p.0, p.1, p.2.as_str())).collect();
                let reads = linked.iter().filter(|_| season > 0).map(|&(service, broken, at)| {
                    let key = (title, service.name().to_string());
                    let standing = match () {
                        _ if broken => Standing::Broken,
                        _ if there.contains(&key) => Standing::Reads,
                        _ if absent.contains(&key) => Standing::Unlisted,
                        _ => Standing::Unknown,
                    };
                    let own: HashSet<i64> = counted().filter(|p| p.0 > 0 && p.2 == service.name()).map(|p| p.0).collect();
                    Read { service, standing, watched: own.len() as i64, at }
                });
                let reads = reads.collect();
                let mut so_far = season::progress(shape.episodes, &counts);
                if season == 0 {
                    so_far.watched = i64::from(!counts.is_empty());
                }
                shape.episodes = so_far.total;
                let seen: HashSet<i64> = counts.iter().map(|c| c.0).collect();
                let next = on.into_iter().flatten().find(|d| *d.0 > 0 && !seen.contains(d.0)).map(|(n, d)| Next { number: *n, day: *d });
                Some(Line {
                    title,
                    season,
                    logo: logos.get(&network).and_then(|l| self.logo(l)),
                    name,
                    year,
                    network,
                    poster,
                    watched: so_far.watched,
                    total: shape.episodes,
                    first: shape.first,
                    last: shape.last,
                    next: next.filter(|_| so_far.finished.is_none()),
                    reads,
                    again: since > 0,
                    unfiled: None,
                    by_hand: false,
                    shape,
                    form: None,
                    finished: so_far.finished,
                })
            })
            .collect())
    }

    /// Whether someone's linked services have yet to be read for the first time.
    pub async fn reading(&self, person: i64) -> Res<bool> {
        let sql = "SELECT COUNT(*) FROM link WHERE person = ? AND service IN ('trakt', 'simkl') AND synced = 0";
        let plays = "SELECT COUNT(*) FROM (SELECT 1 AS one FROM play WHERE person = ? LIMIT 1) AS x";
        Ok(self.db.count(sql, &vals![person]).await? > 0 && self.db.count(plays, &vals![person]).await? == 0)
    }

    /// Runs steps that move something, and doesn't mind if another tab moved it first.
    async fn unless_done(&self, steps: &[Stmt]) -> Res<bool> {
        match self.db.batch(steps).await {
            Ok(_) => Ok(true),
            Err(Error::Conflict) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    fn line(&self, person: i64, month: i64, l: (i64, i64), kind: &str, counts: Option<(i64, i64)>, note: &str) -> Stmt {
        let columns = ["person", "month", "title", "season", "kind", "watched", "total", "note", "created"];
        let sql = self.db.dialect().upsert("month_line", &["person", "month", "title", "season", "kind"], &columns, 1);
        Stmt::new(sql, vals![person, month, l.0, l.1, kind, counts.map(|c| c.0), counts.map(|c| c.1), note, now()])
    }

    /// Brings the record up to date with the calendar and the plays. Returns the list as it is
    /// after that.
    async fn bring_up_to_date(&self, u: &User) -> Res<Vec<Line>> {
        self.taken_up(u.id).await?;
        let (list, this) = (self.tracked(u.id).await?, day::month_of(u.today()));
        self.reopen(u, this).await?;
        let wanted: Vec<_> = list
            .iter()
            .filter(|t| t.state != "dismissed")
            .map(|t| (t.title, t.season, if t.state == "rewatch" { t.added } else { 0 }))
            .collect();
        let lines = self.describe(u, &wanted).await?;

        // Premieres of this month and later follow the calendar, which can still change its mind.
        let sql = "SELECT month, title, season, kind FROM month_line WHERE person = ? AND month >= ? AND kind IN ('new', 'returning')";
        let mut there: HashMap<(i64, i64), Vec<i64>> = HashMap::new();
        for r in self.db.rows(sql, &vals![u.id, this]).await? {
            there.entry((r.int(1), r.int(2))).or_default().push(r.int(0));
        }
        let mut steps = vec![];
        for l in &lines {
            let kind = season::premiere(l.season).name();
            let due = l.first.map(day::month_of).filter(|m| *m >= this && !l.again);
            let now = there.get(&(l.title, l.season)).map_or(&[][..], |v| v);
            for m in now.iter().filter(|m| Some(**m) != due) {
                let sql = "DELETE FROM month_line WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = ?";
                steps.push(Stmt::new(sql, vals![u.id, *m, l.title, l.season, kind]));
            }
            if let Some(m) = due.filter(|m| !now.contains(m)) {
                steps.push(self.line(u.id, m, (l.title, l.season), kind, None, ""));
            }
        }
        for part in steps.chunks(200) {
            self.db.batch(part).await?;
        }
        self.freeze(u, this).await?;

        let mut open = vec![];
        for mut l in lines {
            let Some(at) = l.finished else {
                open.push(l);
                continue;
            };
            let month = day::month_of(day::of_moment(at, &u.zone));
            // A month nobody kept a record of isn't started by finishing something in it.
            let kept = month == this || (at > 0 && self.has_month(u.id, month).await?);
            if kept {
                self.finish(u, &l, month).await?;
            } else {
                l.unfiled = Some(if at < NO_DATE_BEFORE {
                    "Finished, but no service says when".into()
                } else {
                    format!("Finished in {}, a month without a record", day::month_name(month))
                });
                open.push(l);
            }
        }
        // Films stop being something to watch once they have been.
        let sql = "SELECT w.title FROM to_watch w WHERE w.person = ? AND EXISTS (SELECT 1 FROM play p WHERE p.person = w.person AND p.title = w.title AND p.at >= w.added)";
        for r in self.db.rows(sql, &vals![u.id]).await? {
            let done = Stmt::new("DELETE FROM to_watch WHERE person = ? AND title = ?", vals![u.id, r.int(0)]);
            if self.unless_done(&[done.expect(1)]).await? {
                self.tell(u.id, Event::Finished, r.int(0), 0).await;
            }
        }
        Ok(open)
    }

    async fn has_month(&self, person: i64, month: i64) -> Res<bool> {
        Ok(self
            .db
            .count("SELECT COUNT(*) FROM month_line WHERE person = ? AND month = ? AND kind <> 'later'", &vals![person, month])
            .await?
            > 0)
    }

    async fn finish(&self, u: &User, l: &Line, month: i64) -> Res<()> {
        let gone = Stmt::new(
            "DELETE FROM tracked WHERE person = ? AND title = ? AND season = ? AND state <> 'dismissed'",
            vals![u.id, l.title, l.season],
        );
        let line = self.line(u.id, month, (l.title, l.season), "completed", Some((l.watched, l.total)), "");
        if self.unless_done(&[gone.expect(1), line]).await? && month == day::month_of(u.today()) {
            self.tell(u.id, Event::Finished, l.title, l.season).await;
        }
        Ok(())
    }

    /// Gives premieres of months that are over the counts they ended with.
    async fn freeze(&self, u: &User, this: i64) -> Res<()> {
        let sql = "SELECT month, title, season, kind FROM month_line WHERE person = ? AND month < ? AND watched IS NULL AND kind IN ('new', 'returning')";
        let due = self.db.rows(sql, &vals![u.id, this]).await?;
        let mut steps = vec![];
        for r in &due {
            let (month, title, season) = (r.int(0), r.int(1), r.int(2));
            let end = day::begins(day::month_start(month + 1), &u.zone);
            let sql = "SELECT COUNT(DISTINCT number) FROM play WHERE person = ? AND title = ? AND season = ? AND number > 0 AND at < ?";
            let seen = self.db.count(sql, &vals![u.id, title, season, end]).await?;
            let total = self.describe(u, &[(title, season, 0)]).await?.first().map_or(0, |l| l.total);
            let sql =
                "UPDATE month_line SET watched = ?, total = ? WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = ?";
            steps.push(Stmt::new(sql, vals![if total > 0 { seen.min(total) } else { seen }, total, u.id, month, title, season, r.text(3)]));
        }
        for part in steps.chunks(200) {
            self.db.batch(part).await?;
        }
        Ok(())
    }

    /// Puts finished seasons back on the list when they turn out not to be: this month's when an
    /// episode was added or a play removed, and older ones when a later episode is watched. What was
    /// marked as finished by hand stays so until a later episode is watched.
    async fn reopen(&self, u: &User, this: i64) -> Res<()> {
        let sql = "SELECT m.title, m.season, m.month, m.total, m.created FROM month_line m WHERE m.person = ? AND m.kind = 'completed'
            AND NOT EXISTS (SELECT 1 FROM tracked t WHERE t.person = m.person AND t.title = m.title AND t.season = m.season)
            AND ((m.month = ? AND m.note <> ?) OR EXISTS (SELECT 1 FROM play p WHERE p.person = m.person AND p.title = m.title AND p.season = m.season AND p.number > m.total AND p.at > m.created))";
        let rows = self.db.rows(sql, &vals![u.id, this, BY_HAND]).await?;
        let wanted: Vec<_> = rows.iter().map(|r| (r.int(0), r.int(1), 0)).collect();
        for (r, l) in rows.iter().zip(self.describe(u, &wanted).await?) {
            if l.finished.is_some() || l.total == 0 || (l.title, l.season) != (r.int(0), r.int(1)) {
                continue;
            }
            let mut steps = vec![self.track(u.id, l.title, l.season, "watching", r.int(4))];
            if r.int(2) == this {
                let sql = "DELETE FROM month_line WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = 'completed'";
                steps.push(Stmt::new(sql, vals![u.id, this, l.title, l.season]).expect(1));
            }
            self.unless_done(&steps).await?;
        }
        Ok(())
    }

    fn track(&self, person: i64, title: i64, season: i64, state: &str, added: i64) -> Stmt {
        let sql = self.db.dialect().upsert("tracked", &["person", "title", "season"], &["person", "title", "season", "added", "state"], 1);
        Stmt::new(sql, vals![person, title, season, added, state])
    }

    pub async fn month(&self, u: &User, month: i64) -> Res<Month> {
        let (today, reading) = (u.today(), self.reading(u.id).await?);
        let this = day::month_of(today);
        if !(this - LONG_AGO..=this + SOON).contains(&month) {
            return Err(Fail::missing("month"));
        }
        let current = month == this;
        let open = if month >= this && !reading { self.bring_up_to_date(u).await? } else { vec![] };
        let records = self.records(u.id, month).await?;
        let mut groups: Vec<Group> = LISTS.iter().map(|p| Group { part: *p, lines: vec![] }).collect();
        let wanted: Vec<_> = records.iter().filter(|r| r.season > 0).map(|r| (r.title, r.season, 0)).collect();
        let described: HashMap<_, _> = self.describe(u, &wanted).await?.into_iter().map(|l| ((l.title, l.season), l)).collect();
        for r in &records {
            let (Some(g), Some(l)) = (groups.iter_mut().find(|g| g.part.name() == r.kind), described.get(&(r.title, r.season))) else {
                continue;
            };
            let mut l = l.clone();
            if let (Some(w), Some(t)) = (r.watched, r.total) {
                (l.watched, l.total, l.shape.episodes) = (w, t, t);
            }
            l.by_hand = r.kind == "completed" && r.note == BY_HAND;
            l.form = (!l.by_hand).then(|| r.note.clone());
            g.lines.push(l);
        }
        for l in &open {
            let part = season::standing(l.season, &l.shape, l.watched, today);
            // Premieres are already there from the record.
            let part = if l.unfiled.is_some() { Part::Cleanup } else { part };
            if current && matches!(part, Part::Cleanup | Part::Keepup) {
                groups.iter_mut().find(|g| g.part == part).expect("listed above").lines.push(l.clone());
            }
        }
        groups.push(Group { part: Part::Movies, lines: self.films_seen(u, month, &records).await? });
        if month >= this {
            let rows = self.db.rows("SELECT title FROM to_watch WHERE person = ?", &vals![u.id]).await?;
            let wanted: Vec<_> = rows.iter().map(|r| (r.int(0), 0, 0)).collect();
            groups.push(Group { part: Part::ToWatch, lines: self.describe(u, &wanted).await? });
        }
        for g in &mut groups {
            g.lines.sort_by_cached_key(|l| {
                (if matches!(g.part, Part::New | Part::Returning) { l.first } else { None }, sort_key(&l.name), l.season)
            });
        }
        let (mut later, mut backlog) = (vec![], vec![]);
        if current {
            let rows = self.db.rows("SELECT title, season, since FROM backlog WHERE person = ?", &vals![u.id]).await?;
            let wanted: Vec<_> = rows.iter().map(|r| (r.int(0), r.int(1), r.int(2))).collect();
            backlog = self.describe(u, &wanted).await?;
            backlog.sort_by_cached_key(|l| (sort_key(&l.name), l.season));
            let ahead = |l: &Line| l.unfiled.is_none() && l.watched == 0 && l.first.is_none_or(|d| day::month_of(d) > this);
            later = open.into_iter().filter(|l| ahead(l)).collect();
            later.sort_by_cached_key(|l| (l.first.unwrap_or(i64::MAX), sort_key(&l.name)));
        }
        let decide = current && !reading;
        Ok(Month {
            month: day::month_name(month),
            name: day::month_label(month),
            number: month,
            current,
            groups,
            questions: if decide { self.questions(u).await? } else { vec![] },
            returning: if decide { self.returning(u).await? } else { vec![] },
            later,
            backlog,
            reading,
        })
    }

    /// Films seen in a month, less those taken off it.
    async fn films_seen(&self, u: &User, month: i64, records: &[Record]) -> Res<Vec<Line>> {
        let edge = |m: i64| day::begins(day::month_start(m), &u.zone);
        let sql = "SELECT p.title, MAX(p.at) FROM play p WHERE p.person = ? AND p.season = 0 AND p.number = 0 AND p.at >= ? AND p.at < ? GROUP BY p.title";
        let rows = self.db.rows(sql, &vals![u.id, edge(month), edge(month + 1)]).await?;
        let off: HashMap<i64, i64> = records.iter().filter(|r| r.kind == "off").map(|r| (r.title, r.created)).collect();
        let mut wanted: Vec<_> =
            rows.iter().filter(|r| off.get(&r.int(0)).is_none_or(|t| r.int(1) > *t)).map(|r| (r.int(0), 0, 0)).collect();
        wanted.sort_unstable();
        self.describe(u, &wanted).await
    }

    /// Recent viewing the list doesn't account for.
    async fn questions(&self, u: &User) -> Res<Vec<Question>> {
        let sql = "SELECT p.title, p.season, MAX(p.at), COUNT(DISTINCT p.number) FROM play p WHERE p.person = ? AND p.season > 0 AND p.number > 0 AND p.at > ?
            AND NOT EXISTS (SELECT 1 FROM tracked t WHERE t.person = p.person AND t.title = p.title AND t.season = p.season)
            AND NOT EXISTS (SELECT 1 FROM backlog b WHERE b.person = p.person AND b.title = p.title AND b.season = p.season)
            AND NOT EXISTS (SELECT 1 FROM month_line m WHERE m.person = p.person AND m.title = p.title AND m.season = p.season AND m.kind = 'later' AND m.month = ?)
            GROUP BY p.title, p.season";
        let recent = self.db.rows(sql, &vals![u.id, now() - RECENT, day::month_of(u.today())]).await?;
        let ids: Vec<i64> = recent.iter().map(|r| r.int(0)).collect();
        // The latest time each season was filed as finished or given up.
        let sql = format!(
            "SELECT title, season, MAX(created), MAX(CASE WHEN kind = 'completed' THEN 1 ELSE 0 END), MAX(month) FROM month_line WHERE person = {} AND kind IN ('completed', 'abandoned') AND title IN ({{}}) GROUP BY title, season",
            u.id
        );
        let filed: HashMap<(i64, i64), (i64, bool, i64)> =
            self.about(&sql, &ids).await?.iter().map(|r| ((r.int(0), r.int(1)), (r.int(2), r.flag(3), r.int(4)))).collect();
        let mut ask = vec![];
        for r in &recent {
            let key = (r.int(0), r.int(1));
            match filed.get(&key) {
                // A play of the month it was finished in is part of finishing it.
                Some((at, _, month)) if r.int(2) <= *at || day::month_of(day::of_moment(r.int(2), &u.zone)) <= *month => {}
                Some((_, whole, _)) => ask.push((key.0, key.1, *whole)),
                None => ask.push((key.0, key.1, false)),
            }
        }
        let wanted: Vec<_> = ask.iter().map(|a| (a.0, a.1, 0)).collect();
        let again: HashSet<(i64, i64)> = ask.iter().filter(|a| a.2).map(|a| (a.0, a.1)).collect();
        let mut out: Vec<Question> = self
            .describe(u, &wanted)
            .await?
            .into_iter()
            .map(|l| Question { again: again.contains(&(l.title, l.season)), line: l })
            .collect();
        out.sort_by_cached_key(|q| (sort_key(&q.line.name), q.line.season));
        Ok(out)
    }

    /// Seasons starting this month or next, of shows someone watched most of a season of.
    async fn returning(&self, u: &User) -> Res<Vec<Line>> {
        let this = day::month_of(u.today());
        let sql = "SELECT s.title, s.number FROM season s WHERE s.number > 1 AND s.first BETWEEN ? AND ?
            AND EXISTS (SELECT 1 FROM play p WHERE p.person = ? AND p.title = s.title AND p.season = s.number - 1)
            AND NOT EXISTS (SELECT 1 FROM tracked t WHERE t.person = ? AND t.title = s.title AND t.season = s.number)
            AND NOT EXISTS (SELECT 1 FROM backlog b WHERE b.person = ? AND b.title = s.title AND b.season = s.number)
            AND NOT EXISTS (SELECT 1 FROM hidden h WHERE h.person = ? AND h.title = s.title)
            AND NOT EXISTS (SELECT 1 FROM month_line m WHERE m.person = ? AND m.title = s.title AND m.season = s.number AND (m.kind <> 'later' OR m.month = ?))";
        let args = vals![day::month_start(this), day::month_start(this + 2) - 1, u.id, u.id, u.id, u.id, u.id, this];
        let new: Vec<(i64, i64)> = self.db.rows(sql, &args).await?.iter().map(|r| (r.int(0), r.int(1))).collect();
        let before: Vec<_> = new.iter().map(|n| (n.0, n.1 - 1, 0)).collect();
        let liked: HashSet<i64> = self.describe(u, &before).await?.iter().filter(|l| l.watched * 2 > l.total).map(|l| l.title).collect();
        let wanted: Vec<_> = new.iter().filter(|n| liked.contains(&n.0)).map(|n| (n.0, n.1, 0)).collect();
        let mut out = self.describe(u, &wanted).await?;
        out.sort_by_cached_key(|l| (l.first, sort_key(&l.name)));
        Ok(out)
    }

    // ---- What people do ----

    /// The season someone means when they say they're watching a show: the one on now, else where
    /// they left off, else the next to come, else the first.
    async fn season_now(&self, person: i64, title: i64, today: i64) -> Res<i64> {
        let sql = "SELECT s.number, s.first, s.last, s.episodes, (SELECT COUNT(DISTINCT p.number) FROM play p WHERE p.person = ? AND p.title = s.title AND p.season = s.number AND p.number > 0)
            FROM season s WHERE s.title = ? AND s.number > 0 ORDER BY s.number";
        let seasons = self.db.rows(sql, &vals![person, title]).await?;
        let begun = |r: &&Row| r.opt_int(1).is_some_and(|f| f <= today);
        let on = seasons.iter().rev().filter(begun).find(|r| r.opt_int(2).is_none_or(|l| l >= today));
        let left_off = || {
            let last = seasons.iter().rev().find(|r| r.int(4) > 0)?;
            seasons.iter().filter(begun).find(|r| r.int(0) >= last.int(0) && r.int(4) < r.int(3))
        };
        let next = || seasons.iter().find(|r| r.opt_int(1).is_some_and(|f| f > today));
        if let Some(r) = on.or_else(left_off).or_else(next).or(seasons.first()) {
            return Ok(r.int(0));
        }
        let near = "SELECT season FROM airing WHERE title = ? AND season > 0 ORDER BY CASE WHEN day >= ? THEN 0 ELSE 1 END, day LIMIT 1";
        Ok(self.db.row(near, &vals![title, today]).await?.map_or(1, |r| r.int(0)))
    }

    /// Says someone is watching a title, or no longer. Watching also undoes hiding.
    pub async fn watch(&self, u: &User, title: i64, season: Option<i64>, on: bool) -> Res<()> {
        let sql = "SELECT t.movie, (SELECT COUNT(*) FROM season s WHERE s.title = t.id AND s.number > 0 AND s.episodes > 0) FROM title t WHERE t.id = ?";
        let r = self.db.row(sql, &vals![title]).await?.ok_or_else(|| Fail::missing("title"))?;
        let movie = r.flag(0);
        if on && !movie && r.int(1) == 0 {
            // Known only from a search or a calendar so far, which isn't enough to track it by.
            self.freshen(title).await;
        }
        let this = day::month_of(u.today());
        let sql = "SELECT season FROM tracked WHERE person = ? AND title = ? AND state <> 'dismissed' UNION SELECT 0 FROM to_watch WHERE person = ? AND title = ?";
        let before: Vec<i64> = self.db.rows(sql, &vals![u.id, title, u.id, title]).await?.iter().map(|r| r.int(0)).collect();
        // Which season to tell others of.
        let mut which = before.iter().copied().max().unwrap_or(0);
        let steps = match (on, movie) {
            (true, true) => {
                let sql = self.db.dialect().upsert("to_watch", &["person", "title"], &["person", "title", "added"], 1);
                vec![Stmt::new(sql, vals![u.id, title, now()]), not_put_off(u.id, title, 0), unhide(u.id, title)]
            }
            (true, false) => {
                let season = match season.filter(|s| *s > 0) {
                    Some(s) => s,
                    None => self.season_now(u.id, title, u.today()).await?,
                };
                which = season;
                if before.contains(&season) {
                    vec![unhide(u.id, title)]
                } else if let Some((since, _)) = self.is_put_off(u.id, title, season).await? {
                    let [gone, back] = self.back(u.id, title, season, since, now());
                    vec![gone, back, unhide(u.id, title)]
                } else {
                    vec![self.track(u.id, title, season, "watching", now()), unhide(u.id, title)]
                }
            }
            (false, true) => vec![Stmt::new("DELETE FROM to_watch WHERE person = ? AND title = ?", vals![u.id, title])],
            (false, false) => vec![
                Stmt::new("DELETE FROM tracked WHERE person = ? AND title = ? AND state <> 'dismissed'", vals![u.id, title]),
                Stmt::new(
                    "DELETE FROM month_line WHERE person = ? AND title = ? AND month >= ? AND kind IN ('new', 'returning')",
                    vals![u.id, title, this],
                ),
            ],
        };
        self.db.batch(&steps).await?;
        self.dealt_with(u.id, title).await?;
        if on && !before.contains(&which) {
            self.tell(u.id, Event::Watching, title, which).await;
        } else if !on && !before.is_empty() {
            self.tell(u.id, Event::Unwatched, title, which).await;
        }
        Ok(())
    }

    async fn on_list(&self, u: &User, title: i64, season: i64) -> Res<Line> {
        let sql = "SELECT CASE WHEN state = 'rewatch' THEN added ELSE 0 END FROM tracked WHERE person = ? AND title = ? AND season = ? AND state <> 'dismissed'";
        let since = self.db.row(sql, &vals![u.id, title, season]).await?.ok_or_else(|| Fail::missing("season on your list"))?.int(0);
        self.describe(u, &[(title, season, since)]).await?.pop().ok_or_else(|| Fail::missing("title"))
    }

    /// Gives a season up, writing down how it stood.
    pub async fn abandon(&self, u: &User, title: i64, season: i64) -> Res<()> {
        if season == 0 {
            return Err(Fail::bad("Only shows can be abandoned. Remove a film instead."));
        }
        let (l, gone) = match self.is_put_off(u.id, title, season).await? {
            Some((since, _)) => {
                let l = self.describe(u, &[(title, season, since)]).await?.pop().ok_or_else(|| Fail::missing("title"))?;
                (l, not_put_off(u.id, title, season))
            }
            None => {
                let sql = "DELETE FROM tracked WHERE person = ? AND title = ? AND season = ?";
                (self.on_list(u, title, season).await?, Stmt::new(sql, vals![u.id, title, season]))
            }
        };
        let form = post::form(&l.item(), u.today());
        let line = self.line(u.id, day::month_of(u.today()), (title, season), "abandoned", Some((l.watched, l.total)), &form);
        self.db.batch(&[gone.expect(1), line]).await?;
        Ok(())
    }

    /// Takes back finishing or giving up.
    pub async fn resume(&self, u: &User, month: i64, title: i64, season: i64) -> Res<()> {
        let sql = "DELETE FROM month_line WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = 'abandoned'";
        self.db
            .batch(&[Stmt::new(sql, vals![u.id, month, title, season]).expect(1), self.track(u.id, title, season, "watching", now())])
            .await?;
        Ok(())
    }

    /// Takes back that a season was marked as finished by hand, and puts it on the list again.
    pub async fn not_finished(&self, u: &User, month: i64, title: i64, season: i64) -> Res<()> {
        let sql = "DELETE FROM month_line WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = 'completed' AND note = ?";
        let gone = Stmt::new(sql, vals![u.id, month, title, season, BY_HAND]).expect(1);
        self.db.batch(&[gone, self.track(u.id, title, season, "watching", now())]).await?;
        Ok(())
    }

    /// When something in someone's Backlog was started again, or 0, and when it was put there.
    async fn is_put_off(&self, person: i64, title: i64, season: i64) -> Res<Option<(i64, i64)>> {
        let sql = "SELECT since, added FROM backlog WHERE person = ? AND title = ? AND season = ?";
        Ok(self.db.row(sql, &vals![person, title, season]).await?.map(|r| (r.int(0), r.int(1))))
    }

    /// The steps that take something out of the Backlog and put it on the list as of `added`.
    fn back(&self, person: i64, title: i64, season: i64, since: i64, added: i64) -> [Stmt; 2] {
        let back = match (season, since) {
            (0, _) => {
                let sql = self.db.dialect().upsert("to_watch", &["person", "title"], &["person", "title", "added"], 1);
                Stmt::new(sql, vals![person, title, added])
            }
            (_, 0) => self.track(person, title, season, "watching", added),
            _ => self.track(person, title, season, "rewatch", since),
        };
        [not_put_off(person, title, season).expect(1), back]
    }

    /// Puts a season or a film off: into the Backlog, and out of this month, those to come and
    /// their posts. Nothing that was counted is lost.
    pub async fn put_off(&self, u: &User, title: i64, season: i64) -> Res<()> {
        let sql = "SELECT movie FROM title WHERE id = ?";
        let movie = self.db.row(sql, &vals![title]).await?.ok_or_else(|| Fail::missing("title"))?.flag(0);
        if movie != (season == 0) || !SEASONS.contains(&season) {
            return Err(Fail::missing("season"));
        }
        if self.is_put_off(u.id, title, season).await?.is_some() {
            return Ok(());
        }
        let sql = "SELECT added FROM tracked WHERE person = ? AND title = ? AND season = ? AND state = 'rewatch'";
        let since = self.db.row(sql, &vals![u.id, title, season]).await?.map_or(0, |r| r.int(0));
        let columns = ["person", "title", "season", "added", "since"];
        let mut steps = vec![
            Stmt::new(self.db.dialect().upsert("backlog", &columns[..3], &columns, 1), vals![u.id, title, season, now(), since]),
            Stmt::new("DELETE FROM tracked WHERE person = ? AND title = ? AND season = ?", vals![u.id, title, season]),
            Stmt::new(
                "DELETE FROM month_line WHERE person = ? AND title = ? AND season = ? AND month >= ? AND kind IN ('new', 'returning', 'abandoned')",
                vals![u.id, title, season, day::month_of(u.today())],
            ),
        ];
        if movie {
            steps.push(Stmt::new("DELETE FROM to_watch WHERE person = ? AND title = ?", vals![u.id, title]));
        }
        self.db.batch(&steps).await?;
        self.dealt_with(u.id, title).await
    }

    /// Takes something out of the Backlog, back to where it would be on the list.
    pub async fn bring_back(&self, u: &User, title: i64, season: i64) -> Res<()> {
        let (since, _) = self.is_put_off(u.id, title, season).await?.ok_or_else(|| Fail::missing("title in your Backlog"))?;
        self.db.batch(&self.back(u.id, title, season, since, now())).await?;
        Ok(())
    }

    /// Who watches something they put off has taken it up again, so it goes back on the list.
    async fn taken_up(&self, person: i64) -> Res<()> {
        let sql = "SELECT b.title, b.season, b.since, b.added FROM backlog b WHERE b.person = ? AND EXISTS (SELECT 1 FROM play p WHERE p.person = b.person AND p.title = b.title AND p.season = b.season AND (p.number > 0 OR b.season = 0) AND p.at > b.added)";
        for r in self.db.rows(sql, &vals![person]).await? {
            // As of when it was put off, so that a film that was seen since counts as done.
            self.unless_done(&self.back(person, r.int(0), r.int(1), r.int(2), r.int(3))).await?;
        }
        Ok(())
    }

    /// Takes a season off the list without a trace, and without asking about it again. A film
    /// just leaves the list.
    pub async fn drop_season(&self, u: &User, title: i64, season: i64) -> Res<()> {
        self.title_name(title).await?;
        if season == 0 {
            let film = Stmt::new("DELETE FROM to_watch WHERE person = ? AND title = ?", vals![u.id, title]);
            self.db.batch(&[film, not_put_off(u.id, title, 0)]).await?;
            return Ok(());
        }
        let sql = "DELETE FROM month_line WHERE person = ? AND title = ? AND season = ? AND month >= ? AND kind IN ('new', 'returning')";
        let lines = Stmt::new(sql, vals![u.id, title, season, day::month_of(u.today())]);
        self.db.batch(&[self.track(u.id, title, season, "dismissed", now()), lines, not_put_off(u.id, title, season)]).await?;
        Ok(())
    }

    /// Leaves a question for next month.
    pub async fn not_now(&self, u: &User, title: i64, season: i64) -> Res<()> {
        self.title_name(title).await?;
        self.db.run(self.line(u.id, day::month_of(u.today()), (title, season), "later", None, "")).await?;
        Ok(())
    }

    /// Writes a season down as finished in this month or one that is over, whatever is known of its
    /// viewing.
    pub async fn file_in(&self, u: &User, title: i64, season: i64, month: i64) -> Res<()> {
        let this = day::month_of(u.today());
        if !(this - LONG_AGO..=this).contains(&month) {
            return Err(Fail::bad("Choose this month or one that is over."));
        }
        let l = self.describe(u, &[(title, season, 0)]).await?.pop().filter(|_| season > 0).ok_or_else(|| Fail::missing("season"))?;
        if l.first.is_some_and(|d| d > u.today()) {
            return Err(Fail::bad("That season hasn't started yet."));
        }
        let sql = "SELECT COUNT(*) FROM month_line WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = 'completed'";
        let known = self.db.count(sql, &vals![u.id, month, title, season]).await? > 0;
        let gone = Stmt::new(
            "DELETE FROM tracked WHERE person = ? AND title = ? AND season = ? AND state <> 'dismissed'",
            vals![u.id, title, season],
        );
        let line = self.line(u.id, month, (title, season), "completed", Some((l.total, l.total)), BY_HAND);
        self.db.batch(&[gone, line, not_put_off(u.id, title, season)]).await?;
        if month == this && !known {
            self.tell(u.id, Event::Finished, title, season).await;
        }
        Ok(())
    }

    /// Fills the record of a month that is over from what was watched: seasons finished in it, and
    /// premieres of shows that were watched. Adds what is missing and changes nothing else. Returns
    /// how many lines that made.
    pub async fn fill(&self, u: &User, month: i64) -> Res<usize> {
        let this = day::month_of(u.today());
        if !(this - LONG_AGO..this).contains(&month) {
            return Err(Fail::bad("Only a month that is over can be filled in. This one keeps itself up to date."));
        }
        let edge = |m: i64| day::begins(day::month_start(m), &u.zone);
        let sql = "SELECT DISTINCT p.title, p.season FROM play p WHERE p.person = ? AND p.season > 0 AND p.number > 0 AND p.at >= ? AND p.at < ?
            UNION SELECT s.title, s.number FROM season s WHERE s.number > 0 AND s.first BETWEEN ? AND ? AND EXISTS (SELECT 1 FROM play p WHERE p.person = ? AND p.title = s.title AND p.season = s.number)";
        let args = vals![u.id, edge(month), edge(month + 1), day::month_start(month) - 1, day::month_start(month + 1), u.id];
        let wanted: Vec<_> = self.db.rows(sql, &args).await?.iter().map(|r| (r.int(0), r.int(1), 0)).collect();
        let sql = "SELECT title, season, kind FROM month_line WHERE person = ? AND kind IN ('new', 'returning', 'completed') UNION SELECT title, season, 'dismissed' FROM tracked WHERE person = ? AND state = 'dismissed'";
        let there: HashSet<(i64, i64, String)> =
            self.db.rows(sql, &vals![u.id, u.id]).await?.into_iter().map(|mut r| (r.int(0), r.int(1), r.take(2))).collect();
        let mut steps = vec![];
        for l in self.describe(u, &wanted).await? {
            let has = |kind: &str| there.contains(&(l.title, l.season, kind.to_string()));
            let premiere = season::premiere(l.season).name();
            if has("dismissed") {
                continue;
            }
            if l.first.is_some_and(|d| day::month_of(d) == month) && !has(premiere) {
                steps.push(self.line(u.id, month, (l.title, l.season), premiere, None, ""));
            }
            if l.finished.is_some_and(|t| day::month_of(day::of_moment(t, &u.zone)) == month) && !has("completed") {
                steps.push(self.line(u.id, month, (l.title, l.season), "completed", Some((l.watched, l.total)), ""));
            }
        }
        self.db.batch(&steps).await?;
        // Its premieres get the counts the month ended with.
        self.freeze(u, this).await?;
        Ok(steps.len())
    }

    /// Removes one line from one month's record.
    pub async fn drop_line(&self, u: &User, month: i64, title: i64, season: i64, kind: &str) -> Res<()> {
        self.title_name(title).await?;
        let step = if kind == Part::Movies.name() {
            // Kept as a note, because the plays that put it there stay.
            self.line(u.id, month, (title, 0), "off", None, "")
        } else {
            let sql = "DELETE FROM month_line WHERE person = ? AND month = ? AND title = ? AND season = ? AND kind = ?";
            Stmt::new(sql, vals![u.id, month, title, season, kind]).expect(1)
        };
        // What was seen of it would otherwise come straight back as a question.
        let quiet = [Part::Completed, Part::Abandoned]
            .iter()
            .any(|p| p.name() == kind)
            .then(|| self.track(u.id, title, season, "dismissed", now()));
        self.db.batch(&[step].into_iter().chain(quiet).collect::<Vec<_>>()).await?;
        Ok(())
    }

    /// Files a finished season in the month it was finished, starting a record for that month.
    pub async fn file(&self, u: &User, title: i64, season: i64) -> Res<()> {
        let l = self.on_list(u, title, season).await?;
        let at = l.finished.ok_or_else(|| Fail::bad("That season isn't finished yet."))?;
        // Without a date, the month in which it was noticed is the honest one.
        let month = if at < NO_DATE_BEFORE { day::month_of(u.today()) } else { day::month_of(day::of_moment(at, &u.zone)) };
        self.finish(u, &l, month).await
    }

    /// Starts watching a season again. Only what is seen from `since` on counts.
    pub async fn watch_again(&self, u: &User, title: i64, season: i64, since: Option<i64>) -> Res<()> {
        self.title_name(title).await?;
        let since = match since {
            Some(t) => t,
            None => {
                // The question comes from plays after it was filed, and those are the new viewing.
                let sql = "SELECT MIN(p.at) FROM play p WHERE p.person = ? AND p.title = ? AND p.season = ? AND p.at > (SELECT MAX(m.created) FROM month_line m WHERE m.person = p.person AND m.title = p.title AND m.season = p.season AND m.kind = 'completed')";
                self.db.row(sql, &vals![u.id, title, season]).await?.and_then(|r| r.opt_int(0)).unwrap_or(now())
            }
        };
        self.db.batch(&[self.track(u.id, title, season, "rewatch", since.max(1)), not_put_off(u.id, title, season)]).await?;
        Ok(())
    }

    // ---- Marking things as seen here, beside what linked services say ----

    /// Whether nothing is linked that says what they watch.
    pub async fn keeps_own_history(&self, person: i64) -> Res<bool> {
        Ok(self.db.count("SELECT COUNT(*) FROM link WHERE person = ? AND service IN ('trakt', 'simkl')", &vals![person]).await? == 0)
    }

    /// Marks an episode as seen, or everything up to it. Season and episode are 0 for a film.
    /// Nothing is sent to a linked service. A moment of 0 is one nobody remembers. Returns the moment
    /// written down, which is what undoing it goes by.
    pub async fn saw(&self, u: &User, title: i64, season: i64, number: i64, up_to: bool, at: Option<i64>) -> Res<i64> {
        let movie =
            self.db.row("SELECT movie FROM title WHERE id = ?", &vals![title]).await?.ok_or_else(|| Fail::missing("title"))?.flag(0);
        let real = SEASONS.contains(&season) && EPISODES.contains(&number) && at.is_none_or(|t| (0..=now() + 60).contains(&t));
        if !real || movie != (season == 0 && number == 0) {
            return Err(Fail::bad("That can't be marked as seen."));
        }
        let at = at.unwrap_or(now());
        let numbers: Vec<i64> = if up_to {
            let sql = "SELECT a.number FROM airing a WHERE a.title = ? AND a.season = ? AND a.number BETWEEN 1 AND ? AND NOT EXISTS (SELECT 1 FROM play p WHERE p.person = ? AND p.title = a.title AND p.season = a.season AND p.number = a.number)";
            self.db.rows(sql, &vals![title, season, number, u.id]).await?.iter().map(|r| r.int(0)).collect()
        } else {
            vec![number]
        };
        let columns = ["person", "title", "season", "number", "at", "service", "ref"];
        let rows: Vec<Vec<Val>> = numbers.iter().map(|n| vals![u.id, title, season, *n, at, season::HERE, ""].to_vec()).collect();
        self.db.upsert_many("play", &columns[..5], &columns, rows).await?;
        Ok(at)
    }

    /// The moment meant by one of the ways to say when something was seen.
    pub async fn moment(&self, u: &User, title: i64, season: i64, number: i64, when: When) -> Res<i64> {
        Ok(match when {
            When::Now => now(),
            When::Unknown => 0,
            When::Aired => {
                let sql = "SELECT day, at FROM airing WHERE title = ? AND season = ? AND number = ?";
                let r = self.db.row(sql, &vals![title, season, number]).await?.ok_or_else(|| Fail::bad("Nobody knows when it aired."))?;
                // Noon, for an episode that only has a day.
                r.opt_int(1).unwrap_or(day::begins(r.int(0), &u.zone) + 43_200).min(now())
            }
        })
    }

    /// Marks the next episode that has aired as seen.
    pub async fn saw_next(&self, u: &User, title: i64, season: i64, seen: Moment) -> Res<()> {
        let next = self.on_list(u, title, season).await?.next.filter(|n| n.day <= u.today());
        let next = next.ok_or_else(|| Fail::bad("There is no episode to mark yet."))?;
        let at = match seen {
            Moment::At(at) => at,
            Moment::When(w) => self.moment(u, title, season, next.number, w).await?,
        };
        self.saw(u, title, season, next.number, false, Some(at)).await?;
        Ok(())
    }

    /// Takes back marks made here: of one episode or a whole season, and from one moment or any.
    /// What a service says stays.
    pub async fn unsaw(&self, u: &User, title: i64, season: i64, number: Option<i64>, at: Option<i64>) -> Res<()> {
        let mut sql = "DELETE FROM play WHERE person = ? AND title = ? AND season = ? AND service = 'here'".to_string();
        let mut args = vals![u.id, title, season].to_vec();
        for (column, value) in [("number", number), ("at", at)] {
            if let Some(v) = value {
                sql += &format!(" AND {column} = ?");
                args.push(v.into());
            }
        }
        if self.db.run(Stmt::new(sql, args)).await? == 0 {
            return Err(Fail::bad("That was marked at a service you've linked. Change it there, and it will follow here."));
        }
        Ok(())
    }

    /// Every time someone saw an episode or film, latest first.
    pub async fn viewings(&self, u: &User, title: i64, season: i64, number: i64) -> Res<Vec<Viewing>> {
        let sql = "SELECT at, service FROM play WHERE person = ? AND title = ? AND season = ? AND number = ? ORDER BY at DESC";
        let rows = self.db.rows(sql, &vals![u.id, title, season, number]).await?;
        Ok(rows.into_iter().map(|mut r| Viewing { at: r.int(0), service: r.take(1) }).collect())
    }

    // ---- Posts ----

    pub async fn save_layout(&self, u: &User, l: Layout) -> Res<()> {
        l.check().map_err(Fail::bad)?;
        let mut p = u.prefs.clone();
        // The usual look isn't kept, so that it can still improve.
        p.layout = Some(l).filter(|l| *l != Layout::default());
        self.save_prefs(u, &p).await
    }

    pub fn posts(&self, u: &User, m: &Month, layout: &Layout, nitro: bool, link: Option<&str>) -> Res<Vec<Written>> {
        let items = |p: Part| m.lines(p).iter().map(Line::item).collect::<Vec<_>>();
        let day = u.today().min(day::month_start(m.number + 1) - 1);
        layout
            .posts
            .iter()
            .map(|p| {
                let messages = post::write(p, &items, &|n| u.prefs.emoji_for(n), link, day, message_limit(nitro)).map_err(Fail::bad)?;
                Ok(Written { name: p.name.clone(), messages })
            })
            .collect()
    }

    /// The months someone has a record of, latest first.
    pub async fn months(&self, person: i64) -> Res<Vec<i64>> {
        let rows = self
            .db
            .rows("SELECT DISTINCT month FROM month_line WHERE person = ? AND kind <> 'later' ORDER BY month DESC", &vals![person])
            .await?;
        Ok(rows.iter().map(|r| r.int(0)).collect())
    }

    /// Networks someone's shows are on, for choosing an emoji for each.
    pub async fn own_networks(&self, person: i64) -> Res<Vec<String>> {
        let sql = "SELECT DISTINCT t.network FROM (SELECT title FROM tracked WHERE person = ? UNION SELECT title FROM month_line WHERE person = ?) m JOIN title t ON t.id = m.title WHERE t.network <> '' ORDER BY t.network";
        Ok(self.db.rows(sql, &vals![person, person]).await?.into_iter().map(|mut r| r.take(0)).collect())
    }

    // ---- Details ----

    /// Everything the details panel shows about a title for one person.
    pub async fn details(&self, u: &User, id: i64) -> Res<Details> {
        let sql = format!("SELECT {} FROM title t WHERE t.id = ?", crate::titles::TITLE);
        let r = self.db.row(&sql, &vals![id]).await?.ok_or_else(|| Fail::missing("title"))?;
        let t = crate::titles::title(&r);
        let seasons =
            self.db.rows("SELECT number, episodes, name, overview FROM season WHERE title = ? ORDER BY number", &vals![id]).await?;
        let about: HashMap<i64, (String, String)> = seasons.iter().map(|r| (r.int(0), (r.text(2).into(), r.text(3).into()))).collect();
        let mut counts: BTreeMap<i64, i64> = seasons.iter().map(|r| (r.int(0), r.int(1))).collect();
        let sql = "SELECT season, number, day, at, name, finale, runtime, rating FROM airing WHERE title = ? ORDER BY season, number";
        let airings = self.db.rows(sql, &vals![id]).await?;
        airings.iter().for_each(|r| *counts.entry(r.int(0)).or_default() += 0);
        let mut seen: Seen = HashMap::new();
        let mut by_service: HashMap<i64, Vec<(i64, i64, String)>> = HashMap::new();
        let mut plays = 0;
        let mut own: HashMap<i64, i64> = HashMap::new();
        for mut r in self.db.rows("SELECT season, number, at, service FROM play WHERE person = ? AND title = ?", &vals![u.id, id]).await? {
            plays += 1;
            *own.entry(r.int(0)).or_default() += i64::from(r.text(3) == season::HERE);
            seen.entry((id, r.int(0))).or_default().entry(r.int(1)).and_modify(|t| *t = r.int(2).max(*t)).or_insert(r.int(2));
            by_service.entry(r.int(0)).or_default().push((r.int(1), r.int(2), r.take(3)));
        }
        let list = self.db.rows("SELECT season, state FROM tracked WHERE person = ? AND title = ?", &vals![u.id, id]).await?;
        let put_off: HashSet<i64> = self
            .db
            .rows("SELECT season FROM backlog WHERE person = ? AND title = ?", &vals![u.id, id])
            .await?
            .iter()
            .map(|r| r.int(0))
            .collect();
        let seasons = counts
            .into_iter()
            .map(|(number, total)| {
                let mut episodes: BTreeMap<i64, Episode> = airings
                    .iter()
                    .filter(|r| r.int(0) == number)
                    .map(|r| {
                        let on = r.opt_int(3).map_or(r.int(2), |t| day::of_moment(t, &u.zone));
                        let e = Episode {
                            number: r.int(1),
                            name: r.text(4).into(),
                            day: Some(on),
                            at: r.opt_int(3),
                            finale: r.int(5),
                            runtime: r.opt_int(6),
                            rating: r.opt_int(7),
                            seen: None,
                        };
                        (r.int(1), e)
                    })
                    .collect();
                for (n, at) in seen.get(&(id, number)).into_iter().flatten() {
                    episodes
                        .entry(*n)
                        .or_insert(Episode {
                            number: *n,
                            name: String::new(),
                            day: None,
                            at: None,
                            finale: 0,
                            runtime: None,
                            rating: None,
                            seen: None,
                        })
                        .seen = Some(*at);
                }
                let episodes: Vec<Episode> = episodes.into_values().collect();
                let listed = total.max(episodes.iter().filter(|e| e.day.is_some()).count() as i64);
                let counts: Vec<_> = by_service.get(&number).into_iter().flatten().map(|p| (p.0, p.1, p.2.as_str())).collect();
                let so_far = season::progress(listed, &counts);
                let (name, overview) = about.get(&number).cloned().unwrap_or_default();
                SeasonDetails {
                    number,
                    name,
                    overview,
                    own: own.get(&number).copied().unwrap_or(0),
                    total: so_far.total,
                    watched: so_far.watched,
                    tracked: list.iter().any(|r| r.int(0) == number && r.text(1) != "dismissed"),
                    put_off: put_off.contains(&number),
                    episodes,
                }
            })
            .filter(|s| !t.movie && !s.episodes.is_empty() || s.total > 0)
            .collect();
        let sql = "SELECT region, kind, day FROM movie_release WHERE title = ? ORDER BY day";
        let releases = self
            .db
            .rows(sql, &vals![id])
            .await?
            .into_iter()
            .map(|mut r| Release { region: r.take(0), kind: r.int(1), day: r.int(2) })
            .collect();
        let refs =
            self.db.rows("SELECT source, ref FROM title_ref WHERE title = ? AND movie = ? ORDER BY source", &vals![id, t.movie]).await?;
        Ok(Details {
            picture: self.poster(&t.poster, 342),
            mark: self.marks(u.id).await?.of(id),
            watching: list.iter().any(|r| r.text(1) != "dismissed")
                || self.db.count("SELECT COUNT(*) FROM to_watch WHERE person = ? AND title = ?", &vals![u.id, id]).await? > 0,
            put_off: t.movie && put_off.contains(&0),
            own_history: self.keeps_own_history(u.id).await?,
            last_seen: seen.get(&(id, 0)).and_then(|s| s.get(&0)).copied().filter(|_| t.movie),
            times: if t.movie { plays } else { 0 },
            seasons,
            releases,
            elsewhere: refs.into_iter().map(|mut r| (r.take(0), r.take(1))).collect(),
            title: t,
        })
    }
}

fn not_put_off(person: i64, title: i64, season: i64) -> Stmt {
    Stmt::new("DELETE FROM backlog WHERE person = ? AND title = ? AND season = ?", vals![person, title, season])
}

fn unhide(person: i64, title: i64) -> Stmt {
    Stmt::new("DELETE FROM hidden WHERE person = ? AND title = ?", vals![person, title])
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Episode {
    pub number: i64,
    pub name: String,
    #[serde(serialize_with = "maybe_date")]
    #[schema(value_type = Option<String>)]
    pub day: Option<i64>,
    /// The moment it airs, in seconds since 1970, when that is known.
    pub at: Option<i64>,
    pub finale: i64,
    pub runtime: Option<i64>,
    /// Out of 100.
    pub rating: Option<i64>,
    /// When you last saw it.
    pub seen: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeasonDetails {
    pub number: i64,
    pub name: String,
    pub overview: String,
    /// How many of its viewings were marked here rather than at a linked service.
    pub own: i64,
    pub total: i64,
    pub watched: i64,
    /// Whether it's on your list.
    pub tracked: bool,
    /// Whether it's in your Backlog.
    pub put_off: bool,
    pub episodes: Vec<Episode>,
}

/// One time someone saw something.
#[derive(Debug, Serialize, ToSchema)]
pub struct Viewing {
    /// In seconds since 1970. 0 when no service says when.
    pub at: i64,
    /// `here` when it was marked here, otherwise the service that says so.
    pub service: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Release {
    /// A country, or empty when it isn't known where the date applies.
    pub region: String,
    /// 1 premiere, 2 limited, 3 cinemas, 4 digital, 5 disc, 6 television.
    pub kind: i64,
    #[serde(serialize_with = "as_date")]
    #[schema(value_type = String)]
    pub day: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Details {
    #[serde(flatten)]
    pub title: Title,
    #[serde(rename = "poster")]
    pub picture: Option<String>,
    pub mark: crate::calendar::Mark,
    pub watching: bool,
    /// Whether it's a film in your Backlog. Seasons of a show say so themselves.
    pub put_off: bool,
    /// Whether no service is linked that says what you watch.
    pub own_history: bool,
    /// For a film: when you last saw it, and how many times.
    pub last_seen: Option<i64>,
    pub times: i64,
    pub seasons: Vec<SeasonDetails>,
    pub releases: Vec<Release>,
    /// Its numbers at other services.
    #[schema(value_type = Vec<Vec<String>>)]
    pub elsewhere: Vec<(String, String)>,
}
