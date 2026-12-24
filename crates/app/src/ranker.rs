//! Ranking: boards, each with one or more lists of tiers, and a pool of titles still to be ranked.
//!
//! A title is on a board once: in the pool, or in one tier of one list. Every change names the
//! version of the board it was made against, so two open tabs can't overwrite each other.

use crate::{
    App,
    auth::User,
    distrakt::SEASONS,
    error::{Fail, Res},
    ids::{self, now},
    people,
};
use distrakkl_rules::{
    filter::{Facts, Filter},
    place::{Answer, Range, Step, questions_to_sort},
    text::sort_key,
};
use distrakkl_store::{Stmt, Val, vals};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use utoipa::ToSchema;

/// The most titles on one board.
pub const MOST: usize = 2_000;

pub const TIERS: [(&str, &str); 6] =
    [("S", "#ff7f7f"), ("A", "#ffbf7f"), ("B", "#ffdf7f"), ("C", "#bfff7f"), ("D", "#7fdfff"), ("F", "#bf9fff")];

/// Which titles of the pool a list offers. It never changes what is already ranked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct Rules {
    /// Only films, or only shows.
    pub movie: Option<bool>,
    /// Written as in a calendar's address, such as `drama,-crime`.
    pub genre: String,
    pub language: String,
    pub country: String,
    pub network: String,
    pub from_year: Option<i64>,
    pub to_year: Option<i64>,
    /// Words that have to be in the title.
    pub words: String,
}

impl Rules {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The same without what a form or a file shouldn't have in it.
    fn tidied(&self) -> Self {
        let tidy = |s: &str| people::tidy(s, 1_000);
        Self {
            movie: self.movie,
            genre: tidy(&self.genre),
            language: tidy(&self.language),
            country: tidy(&self.country),
            network: tidy(&self.network),
            from_year: self.from_year,
            to_year: self.to_year,
            words: tidy(&self.words),
        }
    }

    pub fn filter(&self) -> Filter {
        Filter::parse([
            ("genre", self.genre.as_str()),
            ("language", &self.language),
            ("country", &self.country),
            ("network", &self.network),
        ])
    }

    /// The items these rules let through, in the same order.
    pub fn pick<'a>(&self, items: impl IntoIterator<Item = &'a Item>) -> Vec<&'a Item> {
        let (f, words) = (self.filter(), sort_key(&self.words));
        let years = self.from_year.is_some() || self.to_year.is_some();
        items
            .into_iter()
            .filter(|i| self.movie.is_none_or(|m| m == i.movie))
            .filter(|i| !years || i.year.is_some_and(|y| self.from_year.is_none_or(|a| y >= a) && self.to_year.is_none_or(|b| y <= b)))
            .filter(|i| words.is_empty() || sort_key(&i.name).contains(&words))
            .filter(|i| {
                let network = i.network.to_lowercase();
                f.hides(&Facts {
                    genres: &i.genres,
                    language: &i.language,
                    country: &i.country,
                    network: &network,
                    poster: true,
                    ..Facts::default()
                })
                .is_none()
            })
            .collect()
    }
}

/// Something to rank: a show, one season of it, or a film.
#[derive(Clone, Debug, Default, Serialize, ToSchema)]
pub struct Item {
    pub title: i64,
    /// 0 for a whole show or a film.
    pub season: i64,
    pub name: String,
    /// The name without the season.
    #[serde(skip)]
    pub show: String,
    /// What the season is called.
    #[serde(skip)]
    pub part: String,
    pub movie: bool,
    pub year: Option<i64>,
    #[serde(skip)]
    pub poster: String,
    #[serde(skip)]
    pub genres: String,
    #[serde(skip)]
    pub language: String,
    #[serde(skip)]
    pub country: String,
    #[serde(skip)]
    pub network: String,
    #[serde(skip)]
    pub tier: Option<i64>,
    #[serde(skip)]
    pub position: i64,
}

impl Item {
    pub fn key(&self) -> (i64, i64) {
        (self.title, self.season)
    }

    pub fn dated(&self) -> String {
        self.year.map_or(self.name.clone(), |y| format!("{} ({y})", self.name))
    }
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Tier {
    pub id: i64,
    pub name: String,
    pub colour: String,
    /// Best first.
    pub items: Vec<Item>,
    /// Those that got their place by comparing them with each other.
    #[serde(skip)]
    pub sorted: Vec<(i64, i64)>,
}

impl Tier {
    /// The titles that are in order, and those still to compare with them. Dragging one that is in
    /// order moves it for good: only its place counts, not how it got there.
    fn split(&self) -> (Vec<&Item>, Vec<&Item>) {
        let known: HashSet<_> = self.sorted.iter().collect();
        let (mut sorted, mut rest): (Vec<_>, Vec<_>) = self.items.iter().partition(|i| known.contains(&i.key()));
        // One title is always in order.
        if sorted.is_empty() && !rest.is_empty() {
            sorted.push(rest.remove(0));
        }
        (sorted, rest)
    }

    /// Remembers which titles are in order. A tier that is there has no other use for `held`.
    fn mark(&self, sorted: &[(i64, i64)]) -> Stmt {
        let held = if sorted.is_empty() { String::new() } else { serde_json::to_string(sorted).unwrap_or_default() };
        Stmt::new("UPDATE tier SET held = ? WHERE id = ?", vals![held, self.id])
    }
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct List {
    pub id: i64,
    pub name: String,
    pub rules: Rules,
    /// Best first.
    pub tiers: Vec<Tier>,
}

impl List {
    /// The usual tiers it doesn't have.
    pub fn lacks(&self) -> impl Iterator<Item = &'static (&'static str, &'static str)> {
        TIERS.iter().filter(|t| !self.tiers.iter().any(|x| x.name.eq_ignore_ascii_case(t.0)))
    }

    /// Everything ranked in this list, best first.
    pub fn ranked(&self) -> Vec<&Item> {
        self.tiers.iter().flat_map(|t| &t.items).collect()
    }
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Board {
    pub id: i64,
    pub name: String,
    /// Send this with a change to be told if the board changed in the meantime.
    pub version: i64,
    pub lists: Vec<List>,
    /// Not ranked yet.
    pub pool: Vec<Item>,
}

impl Board {
    pub fn count(&self) -> usize {
        self.pool.len() + self.lists.iter().map(|l| l.ranked().len()).sum::<usize>()
    }

    pub fn list(&self, id: i64) -> Option<&List> {
        self.lists.iter().find(|l| l.id == id).or(self.lists.first())
    }

    /// The pool, then every list from the best.
    pub fn items(&self) -> impl Iterator<Item = &Item> {
        self.pool.iter().chain(self.lists.iter().flat_map(|l| l.tiers.iter().flat_map(|t| &t.items)))
    }

    pub fn item(&self, title: i64, season: i64) -> Option<&Item> {
        self.items().find(|i| (i.title, i.season) == (title, season))
    }

    /// Whether adding this would rank something twice: it's here, or one season of the show is.
    pub fn has(&self, title: i64, season: i64) -> bool {
        self.items().any(|i| i.title == title && (i.season == season || season == 0))
    }

    /// Where a title is ranked: its place counted from the best, and the tier.
    pub fn standing(&self, title: i64, season: i64) -> Option<(usize, &Tier)> {
        self.lists.iter().find_map(|l| {
            let mut all = l.tiers.iter().flat_map(|t| t.items.iter().map(move |i| (i, t))).enumerate();
            all.find(|(_, (i, _))| (i.title, i.season) == (title, season)).map(|(n, (_, t))| (n + 1, t))
        })
    }

    /// The tier a title is in, and its place there counted from 0.
    pub fn spot(&self, title: i64, season: i64) -> Option<(i64, usize)> {
        self.lists
            .iter()
            .flat_map(|l| &l.tiers)
            .find_map(|t| Some((t.id, t.items.iter().position(|i| (i.title, i.season) == (title, season))?)))
    }

    /// The board as text for a post or a note.
    pub fn markdown(&self) -> String {
        let plain = |s: &str| {
            let special = |c: char| "\\`*_[]<>#|~".contains(c);
            s.chars().flat_map(|c| special(c).then_some('\\').into_iter().chain([c])).collect::<String>()
        };
        let mut out = format!("# {}\n", plain(&self.name));
        for l in &self.lists {
            out += &format!("\n## {}\n", plain(&l.name));
            let mut n = 0;
            for t in l.tiers.iter().filter(|t| !t.items.is_empty()) {
                out += &format!("\n### {}\n\n", plain(&t.name));
                for i in &t.items {
                    n += 1;
                    out += &format!("{n}. {}\n", plain(&i.dated()));
                }
            }
        }
        out
    }

    fn tier(&self, id: i64) -> Res<(&List, &Tier)> {
        self.lists.iter().find_map(|l| Some((l, l.tiers.iter().find(|t| t.id == id)?))).ok_or_else(|| Fail::missing("tier"))
    }
}

#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct BoardName {
    pub id: i64,
    pub name: String,
    pub titles: i64,
}

/// Something on a board that was taken off and can still be put back.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Removed {
    pub item: Item,
    pub at: i64,
}

/// A tier that was removed and can still be put back.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct RemovedTier {
    pub id: i64,
    pub name: String,
    pub list: String,
    pub at: i64,
    /// How many titles it held.
    pub titles: usize,
}

/// Something someone has seen and could rank.
#[derive(Clone, Debug, Serialize, ToSchema)]
pub struct Seen {
    pub item: Item,
    pub last_seen: i64,
    pub finished: bool,
}

/// Where the questions about one title have got to.
#[derive(Debug, Serialize, ToSchema)]
pub struct Question {
    pub item: Item,
    /// The title to compare it with. None when its place is found.
    pub against: Option<Item>,
    pub low: usize,
    pub high: usize,
    /// The most questions still to come.
    pub left: u32,
}

/// How far putting one tier in order has got.
#[derive(Debug, Serialize, ToSchema)]
pub struct Arranging {
    /// The board's version, which changes when a title gets its place.
    pub version: i64,
    /// How many of the tier's titles are in order.
    pub done: usize,
    pub of: usize,
    /// The most questions still to come for the whole tier.
    pub left: u32,
    /// The next question. None when the tier is in order.
    pub question: Option<Question>,
}

/// What can be said while putting a tier in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Turn {
    Better,
    Worse,
    /// Too close to call: directly after the other.
    Same,
    /// Ask about this title after all the others.
    Later,
    /// Take back the place a title got and ask about it again.
    Undo,
    /// Forget what is in order and ask about everything.
    Again,
}

const ITEM: &str = "i.title, i.season, t.name, t.movie, t.year, COALESCE(NULLIF(s.poster, ''), t.poster), t.genres, t.language, t.country, t.network, i.tier, i.position, COALESCE(s.name, '')";
const FROM: &str =
    "FROM board_item i JOIN title t ON t.id = i.title LEFT JOIN season s ON s.title = i.title AND s.number = i.season AND i.season > 0";

fn item(r: &distrakkl_store::Row) -> Item {
    let season = r.int(1);
    let (name, part) = (r.text(2), r.text(12));
    Item {
        title: r.int(0),
        season,
        name: if season > 0 { format!("{name} S{season:02}") } else { name.into() },
        show: name.into(),
        part: match part {
            _ if season == 0 => String::new(),
            "" => format!("Season {season}"),
            p => p.into(),
        },
        movie: r.flag(3),
        year: r.opt_int(4),
        poster: r.text(5).into(),
        genres: r.text(6).into(),
        language: r.text(7).into(),
        country: r.text(8).into(),
        network: r.text(9).into(),
        tier: r.opt_int(10),
        position: r.int(11),
    }
}

fn name(s: &str) -> Res<String> {
    let s = people::tidy(s, 80);
    if s.is_empty() { Err(Fail::bad("Give it a name.")) } else { Ok(s) }
}

/// Titles chosen together, each once.
fn chosen(which: &[(i64, i64)]) -> Res<Vec<(i64, i64)>> {
    if which.len() > MOST {
        return Err(Fail::bad(format!("That's more than {MOST} titles at once.")));
    }
    let mut seen = HashSet::new();
    Ok(which.iter().copied().filter(|k| seen.insert(*k)).collect())
}

fn colour(s: &str) -> Res<String> {
    let hex = s.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    if hex { Ok(s.to_lowercase()) } else { Err(Fail::bad("A colour looks like #ff7f7f.")) }
}

/// The parts of a stored colour. Some boards from the previous version have none.
pub fn colour_of(s: &str) -> (u8, u8, u8) {
    let part = |n: usize| s.get(n..n + 2).and_then(|h| u8::from_str_radix(h, 16).ok());
    match (s.len() == 7, part(1), part(3), part(5)) {
        (true, Some(r), Some(g), Some(b)) => (r, g, b),
        _ => (138, 147, 166),
    }
}

/// A board as a file, which another copy of the app can read too.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct Backup {
    /// Always "distrakkl board 1".
    pub format: String,
    pub name: String,
    pub lists: Vec<BackupList>,
    pub pool: Vec<BackupItem>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BackupList {
    pub name: String,
    #[serde(default)]
    pub rules: Rules,
    pub tiers: Vec<BackupTier>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BackupTier {
    pub name: String,
    #[serde(default)]
    pub colour: String,
    pub items: Vec<BackupItem>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BackupItem {
    pub name: String,
    pub movie: bool,
    #[serde(default)]
    pub season: i64,
    /// What services call it, such as `{"tmdb": "1438"}`.
    pub ids: BTreeMap<String, String>,
}

/// The services whose names for titles are kept.
pub fn service(name: &str) -> Option<&'static str> {
    ["tmdb", "imdb", "tvdb", "simkl", "trakt"].into_iter().find(|s| *s == name)
}

const FORMAT: &str = "distrakkl board 1";

impl App {
    pub async fn boards(&self, u: &User) -> Res<Vec<BoardName>> {
        let sql = "SELECT b.id, b.name, (SELECT COUNT(*) FROM board_item i WHERE i.board = b.id AND i.removed IS NULL) FROM board b WHERE b.person = ? ORDER BY b.position, b.id";
        Ok(self
            .db
            .rows(sql, &vals![u.id])
            .await?
            .into_iter()
            .map(|mut r| BoardName { id: r.int(0), name: r.take(1), titles: r.int(2) })
            .collect())
    }

    pub async fn board(&self, u: &User, id: i64) -> Res<Board> {
        let b = self.db.row("SELECT name, version FROM board WHERE id = ? AND person = ?", &vals![id, u.id]).await?;
        let mut b = b.ok_or_else(|| Fail::missing("board"))?;
        let mut lists: Vec<List> = self
            .db
            .rows("SELECT id, name, rules FROM board_list WHERE board = ? ORDER BY position, id", &vals![id])
            .await?
            .into_iter()
            .map(|mut r| List { id: r.int(0), name: r.take(1), rules: serde_json::from_str(r.text(2)).unwrap_or_default(), tiers: vec![] })
            .collect();
        let sql = "SELECT t.id, t.list, t.name, t.colour, t.held FROM tier t JOIN board_list l ON l.id = t.list WHERE l.board = ? AND t.removed IS NULL ORDER BY t.position, t.id";
        let mut place = HashMap::new();
        for mut r in self.db.rows(sql, &vals![id]).await? {
            if let Some(i) = lists.iter().position(|l| l.id == r.int(1)) {
                place.insert(r.int(0), (i, lists[i].tiers.len()));
                let sorted = serde_json::from_str(r.text(4)).unwrap_or_default();
                lists[i].tiers.push(Tier { id: r.int(0), name: r.take(2), colour: r.take(3), items: vec![], sorted });
            }
        }
        let mut pool = vec![];
        let sql = format!("SELECT {ITEM} {FROM} WHERE i.board = ? AND i.removed IS NULL ORDER BY i.position, i.added, i.title, i.season");
        for r in self.db.rows(&sql, &vals![id]).await? {
            let i = item(&r);
            match i.tier.and_then(|t| place.get(&t)) {
                Some(&(l, t)) => lists[l].tiers[t].items.push(i),
                None => pool.push(i),
            }
        }
        pool.sort_by_cached_key(|i| (sort_key(&i.name), i.season));
        Ok(Board { id, name: b.take(0), version: b.int(1), lists, pool })
    }

    /// Runs a change to a board that is still as `version` says. Returns the version after it.
    pub async fn change_board(&self, u: &User, board: i64, version: i64, mut steps: Vec<Stmt>) -> Res<i64> {
        let sql = "UPDATE board SET version = version + 1 WHERE id = ? AND person = ? AND version = ?";
        steps.insert(0, Stmt::new(sql, vals![board, u.id, version]).expect(1));
        self.db.batch(&steps).await?;
        Ok(version + 1)
    }

    // ---- Boards ----

    fn list_rows(board: i64, list: i64, label: &str, rules: &Rules, position: i64) -> Stmt {
        let rules = serde_json::to_string(rules).unwrap_or_default();
        Stmt::new(
            "INSERT INTO board_list (id, board, name, rules, position) VALUES (?, ?, ?, ?, ?)",
            vals![list, board, label, rules, position],
        )
    }

    pub fn tier_row(id: i64, list: i64, label: &str, colour: &str, position: i64) -> Stmt {
        Stmt::new(
            "INSERT INTO tier (id, list, name, colour, position, removed, held) VALUES (?, ?, ?, ?, ?, NULL, '')",
            vals![id, list, label, colour, position],
        )
    }

    fn usual_tiers(list: i64) -> impl Iterator<Item = Stmt> {
        TIERS.iter().enumerate().map(move |(i, (n, c))| Self::tier_row(ids::next(), list, n, c, i as i64))
    }

    /// The number of a new board, and what makes it.
    async fn new_board(&self, u: &User, label: &str) -> Res<(i64, Stmt)> {
        let label = name(label)?;
        if self.boards(u).await?.len() >= 100 {
            return Err(Fail::bad("You have 100 boards already. Remove one first."));
        }
        let id = ids::next();
        let sql = "INSERT INTO board (id, person, name, version, position, created) VALUES (?, ?, ?, 1, ?, ?)";
        Ok((id, Stmt::new(sql, vals![id, u.id, label, id, now()])))
    }

    pub async fn make_board(&self, u: &User, label: &str, tiers: bool) -> Res<i64> {
        let ((id, make), list) = (self.new_board(u, label).await?, ids::next());
        let mut steps = vec![make, Self::list_rows(id, list, "Ranking", &Rules::default(), 0)];
        if tiers {
            steps.extend(Self::usual_tiers(list));
        }
        self.db.batch(&steps).await?;
        Ok(id)
    }

    pub async fn rename_board(&self, u: &User, b: &Board, label: &str) -> Res<i64> {
        self.change_board(u, b.id, b.version, vec![Stmt::new("UPDATE board SET name = ? WHERE id = ?", vals![name(label)?, b.id])]).await
    }

    pub async fn remove_board(&self, u: &User, id: i64) -> Res<()> {
        let mine = "(SELECT id FROM board WHERE id = ? AND person = ?)";
        self.db
            .batch(&[
                Stmt::new(format!("DELETE FROM board_item WHERE board IN {mine}"), vals![id, u.id]),
                Stmt::new(format!("DELETE FROM tier WHERE list IN (SELECT id FROM board_list WHERE board IN {mine})"), vals![id, u.id]),
                Stmt::new(format!("DELETE FROM board_list WHERE board IN {mine}"), vals![id, u.id]),
                Stmt::new("DELETE FROM board WHERE id = ? AND person = ?", vals![id, u.id]),
            ])
            .await?;
        Ok(())
    }

    /// Makes a board from another, whether it comes from here or from a file.
    pub async fn copy_board(&self, u: &User, from: &Board, label: &str) -> Res<i64> {
        let (id, make) = self.new_board(u, label).await?;
        let mut steps = vec![make];
        let mut rows = vec![];
        let row = |i: &Item, list: Option<i64>, tier: Option<i64>, at: usize| {
            vals![id, i.title, i.season, list, tier, at as i64, now(), None::<i64>].to_vec()
        };
        for (n, l) in from.lists.iter().enumerate() {
            let list = ids::next();
            steps.push(Self::list_rows(id, list, &l.name, &l.rules, n as i64));
            for (n, t) in l.tiers.iter().enumerate() {
                let tier = ids::next();
                steps.push(Self::tier_row(tier, list, &t.name, &t.colour, n as i64));
                rows.extend(t.items.iter().enumerate().map(|(n, i)| row(i, Some(list), Some(tier), n)));
            }
        }
        rows.extend(from.pool.iter().map(|i| row(i, None, None, 0)));
        steps.extend(self.put_items(rows));
        self.db.batch(&steps).await?;
        Ok(id)
    }

    pub async fn back_up(&self, b: &Board) -> Res<Backup> {
        let all: Vec<i64> = b.items().map(|i| i.title).collect::<HashSet<_>>().into_iter().collect();
        let ids = self.ids_of(&all).await?;
        let item = |i: &Item| BackupItem {
            name: i.name.clone(),
            movie: i.movie,
            season: i.season,
            ids: ids.get(&i.title).cloned().unwrap_or_default(),
        };
        let tier = |t: &Tier| BackupTier { name: t.name.clone(), colour: t.colour.clone(), items: t.items.iter().map(item).collect() };
        let list = |l: &List| BackupList { name: l.name.clone(), rules: l.rules.clone(), tiers: l.tiers.iter().map(tier).collect() };
        Ok(Backup {
            format: FORMAT.into(),
            name: b.name.clone(),
            lists: b.lists.iter().map(list).collect(),
            pool: b.pool.iter().map(item).collect(),
        })
    }

    /// Makes a board from a file. Returns it, and how many titles aren't known here.
    pub async fn restore(&self, u: &User, file: &Backup) -> Res<(i64, usize)> {
        let tiers = || file.lists.iter().flat_map(|l| &l.tiers);
        let all: Vec<&BackupItem> = tiers().flat_map(|t| &t.items).chain(&file.pool).collect();
        if file.format != FORMAT || file.lists.is_empty() {
            return Err(Fail::bad("That isn't a board saved by Distrakkl."));
        }
        if all.len() > MOST || file.lists.len() > 30 || file.lists.iter().any(|l| l.tiers.len() > 50) {
            return Err(Fail::bad(format!("That board is too big. The most is {MOST} titles, 30 lists and 50 tiers in each.")));
        }
        let mut found = self.recognise(&all.iter().map(|i| (i.movie, &i.ids)).collect::<Vec<_>>()).await?.into_iter();
        let (mut used, mut lost) = (HashSet::new(), 0);
        // Asked in the same order as they were looked up: tier by tier, and then the pool.
        let mut find = |list: &[BackupItem]| {
            let mut out = vec![];
            for i in list {
                match found.next().flatten() {
                    Some(t) if SEASONS.contains(&i.season) => {
                        if used.insert((t, i.season)) {
                            out.push(Item { title: t, season: i.season, name: i.name.clone(), movie: i.movie, ..Item::default() });
                        }
                    }
                    _ => lost += 1,
                }
            }
            out
        };
        let mut lists = vec![];
        for l in &file.lists {
            let mut tiers = vec![];
            for t in &l.tiers {
                tiers.push(Tier {
                    id: 0,
                    name: name(&t.name)?,
                    colour: colour(&t.colour).unwrap_or_default(),
                    items: find(&t.items),
                    sorted: vec![],
                });
            }
            lists.push(List { id: 0, name: name(&l.name)?, rules: l.rules.tidied(), tiers });
        }
        let pool = find(&file.pool);
        let id = self.copy_board(u, &Board { id: 0, name: file.name.clone(), version: 0, lists, pool }, &file.name).await?;
        Ok((id, lost))
    }

    /// What puts titles on a board, replacing ones that were taken off it.
    fn put_items(&self, rows: Vec<Vec<Val>>) -> Vec<Stmt> {
        let columns = ["board", "title", "season", "list", "tier", "position", "added", "removed"];
        self.db.upserts("board_item", &columns[..3], &columns, rows)
    }

    // ---- Lists and tiers ----

    pub async fn add_list(&self, u: &User, b: &Board, label: &str) -> Res<i64> {
        if b.lists.len() >= 30 {
            return Err(Fail::bad("A board can have up to 30 lists."));
        }
        let id = ids::next();
        let mut steps = vec![Self::list_rows(b.id, id, &name(label)?, &Rules::default(), b.lists.len() as i64)];
        steps.extend(Self::usual_tiers(id));
        self.change_board(u, b.id, b.version, steps).await?;
        Ok(id)
    }

    pub async fn save_list(&self, u: &User, b: &Board, list: i64, label: &str, rules: &Rules) -> Res<i64> {
        let rules = serde_json::to_string(&rules.tidied()).unwrap_or_default();
        self.change_board(
            u,
            b.id,
            b.version,
            vec![Stmt::new("UPDATE board_list SET name = ?, rules = ? WHERE id = ? AND board = ?", vals![name(label)?, rules, list, b.id])],
        )
        .await
    }

    /// Its titles go back to the pool.
    pub async fn remove_list(&self, u: &User, b: &Board, list: i64) -> Res<i64> {
        if b.lists.len() < 2 {
            return Err(Fail::bad("A board needs at least one list."));
        }
        let steps = vec![
            Stmt::new("UPDATE board_item SET list = NULL, tier = NULL, position = 0 WHERE board = ? AND list = ?", vals![b.id, list]),
            Stmt::new("DELETE FROM tier WHERE list IN (SELECT id FROM board_list WHERE id = ? AND board = ?)", vals![list, b.id]),
            Stmt::new("DELETE FROM board_list WHERE id = ? AND board = ?", vals![list, b.id]),
        ];
        self.change_board(u, b.id, b.version, steps).await
    }

    /// Puts a list or tier in another place among its own kind.
    fn reorder(table: &str, mut ids: Vec<i64>, id: i64, to: usize) -> Vec<Stmt> {
        ids.retain(|i| *i != id);
        ids.insert(to.min(ids.len()), id);
        ids.iter()
            .enumerate()
            .map(|(n, i)| Stmt::new(format!("UPDATE {table} SET position = ? WHERE id = ?"), vals![n as i64, *i]))
            .collect()
    }

    pub async fn move_list(&self, u: &User, b: &Board, list: i64, to: usize) -> Res<i64> {
        let ids: Vec<i64> = b.lists.iter().map(|l| l.id).collect();
        if !ids.contains(&list) {
            return Err(Fail::missing("list"));
        }
        self.change_board(u, b.id, b.version, Self::reorder("board_list", ids, list, to)).await
    }

    pub async fn add_tier(&self, u: &User, b: &Board, list: i64, label: &str) -> Res<i64> {
        let l = b.lists.iter().find(|l| l.id == list).ok_or_else(|| Fail::missing("list"))?;
        if l.tiers.len() >= 50 {
            return Err(Fail::bad("A list can have up to 50 tiers."));
        }
        let colour = TIERS[l.tiers.len() % TIERS.len()].1;
        self.change_board(u, b.id, b.version, vec![Self::tier_row(ids::next(), list, &name(label)?, colour, l.tiers.len() as i64)]).await
    }

    pub async fn save_tier(&self, u: &User, b: &Board, tier: i64, label: &str, shade: &str) -> Res<i64> {
        b.tier(tier)?;
        self.change_board(
            u,
            b.id,
            b.version,
            vec![Stmt::new("UPDATE tier SET name = ?, colour = ? WHERE id = ?", vals![name(label)?, colour(shade)?, tier])],
        )
        .await
    }

    /// Its titles go back to the pool.
    pub async fn remove_tier(&self, u: &User, b: &Board, tier: i64) -> Res<i64> {
        let held: Vec<(i64, i64)> = b.tier(tier)?.1.items.iter().map(|i| (i.title, i.season)).collect();
        let held = serde_json::to_string(&held).unwrap_or_default();
        let steps = vec![
            Stmt::new("UPDATE board_item SET list = NULL, tier = NULL, position = 0 WHERE board = ? AND tier = ?", vals![b.id, tier]),
            Stmt::new("UPDATE tier SET removed = ?, held = ? WHERE id = ?", vals![now(), held, tier]),
        ];
        self.change_board(u, b.id, b.version, steps).await
    }

    /// Tiers that were removed and can still be put back.
    pub async fn removed_tiers(&self, u: &User, board: i64) -> Res<Vec<RemovedTier>> {
        let sql = "SELECT t.id, t.name, l.name, t.removed, t.held FROM tier t JOIN board_list l ON l.id = t.list JOIN board b ON b.id = l.board WHERE b.id = ? AND b.person = ? AND t.removed IS NOT NULL ORDER BY t.removed DESC";
        let rows = self.db.rows(sql, &vals![board, u.id]).await?;
        Ok(rows
            .into_iter()
            .map(|mut r| {
                let titles = serde_json::from_str::<Vec<(i64, i64)>>(r.text(4)).map_or(0, |h| h.len());
                RemovedTier { id: r.int(0), name: r.take(1), list: r.take(2), at: r.int(3), titles }
            })
            .collect())
    }

    /// Puts a tier back where it was, with those of its titles that are still in the pool.
    pub async fn restore_tier(&self, u: &User, b: &Board, tier: i64) -> Res<i64> {
        let sql = "SELECT t.list, t.held, t.position FROM tier t JOIN board_list l ON l.id = t.list WHERE t.id = ? AND l.board = ? AND t.removed IS NOT NULL";
        let r = self.db.row(sql, &vals![tier, b.id]).await?.ok_or_else(|| Fail::missing("tier"))?;
        let l = b.lists.iter().find(|l| l.id == r.int(0)).ok_or_else(|| Fail::missing("list"))?;
        if l.tiers.len() >= 50 {
            return Err(Fail::bad("A list can have up to 50 tiers."));
        }
        let held: Vec<(i64, i64)> = serde_json::from_str(r.text(1)).unwrap_or_default();
        let mut steps = vec![Stmt::new("UPDATE tier SET removed = NULL, held = '' WHERE id = ?", vals![tier])];
        let ids = l.tiers.iter().map(|t| t.id).chain([tier]).collect();
        steps.extend(Self::reorder("tier", ids, tier, r.int(2).max(0) as usize));
        let sql = "UPDATE board_item SET list = ?, tier = ?, position = ? WHERE board = ? AND title = ? AND season = ? AND tier IS NULL";
        steps.extend(held.iter().enumerate().map(|(n, k)| Stmt::new(sql, vals![l.id, tier, n as i64, b.id, k.0, k.1])));
        self.change_board(u, b.id, b.version, steps).await
    }

    /// Adds those of the usual tiers a list doesn't have.
    pub async fn add_usual_tiers(&self, u: &User, b: &Board, list: i64) -> Res<i64> {
        let l = b.lists.iter().find(|l| l.id == list).ok_or_else(|| Fail::missing("list"))?;
        let new: Vec<_> = l.lacks().collect();
        if l.tiers.len() + new.len() > 50 {
            return Err(Fail::bad("A list can have up to 50 tiers."));
        }
        let steps = new.iter().enumerate().map(|(i, t)| Self::tier_row(ids::next(), list, t.0, t.1, (l.tiers.len() + i) as i64)).collect();
        self.change_board(u, b.id, b.version, steps).await
    }

    pub async fn move_tier(&self, u: &User, b: &Board, tier: i64, to: usize) -> Res<i64> {
        let ids = b.tier(tier)?.0.tiers.iter().map(|t| t.id).collect();
        self.change_board(u, b.id, b.version, Self::reorder("tier", ids, tier, to)).await
    }

    // ---- Titles ----

    /// Puts a title in a tier, before whatever is at `at` there now, or back in the pool.
    pub async fn place(&self, u: &User, b: &Board, title: i64, season: i64, tier: Option<i64>, at: Option<usize>) -> Res<i64> {
        self.place_all(u, b, &[(title, season)], tier, at).await
    }

    /// Puts several titles in a tier in the order given, or back in the pool. They go before what
    /// is at `at` there when they aren't counted, or at the end.
    pub async fn place_all(&self, u: &User, b: &Board, which: &[(i64, i64)], tier: Option<i64>, at: Option<usize>) -> Res<i64> {
        self.change_board(u, b.id, b.version, Self::placing(b, &chosen(which)?, tier, at)?).await
    }

    fn placing(b: &Board, which: &[(i64, i64)], tier: Option<i64>, at: Option<usize>) -> Res<Vec<Stmt>> {
        if which.iter().any(|(t, s)| b.item(*t, *s).is_none()) {
            return Err(Fail::missing("title on this board"));
        }
        let to = tier.map(|t| b.tier(t)).transpose()?;
        let others: Vec<&Item> = to.iter().flat_map(|(_, t)| &t.items).filter(|i| !which.contains(&(i.title, i.season))).collect();
        let mut steps = vec![];
        // The title that will follow says where they go, so gaps between positions don't matter.
        let first = match at.and_then(|n| others.get(n)) {
            Some(next) => {
                let sql = "UPDATE board_item SET position = position + ? WHERE board = ? AND tier = ? AND position >= ?";
                steps.push(Stmt::new(sql, vals![which.len() as i64, b.id, tier, next.position]));
                next.position
            }
            None => others.last().map_or(0, |i| i.position + 1),
        };
        let sql = "UPDATE board_item SET list = ?, tier = ?, position = ? WHERE board = ? AND title = ? AND season = ?";
        steps.extend(which.iter().enumerate().map(|(n, k)| {
            let at = if tier.is_some() { first + n as i64 } else { 0 };
            Stmt::new(sql, vals![to.map(|t| t.0.id), tier, at, b.id, k.0, k.1])
        }));
        // In another tier it was never compared, and neither will it be when it comes back.
        for t in b.lists.iter().flat_map(|l| &l.tiers).filter(|t| Some(t.id) != tier && t.sorted.iter().any(|k| which.contains(k))) {
            steps.push(t.mark(&t.sorted.iter().filter(|k| !which.contains(k)).copied().collect::<Vec<_>>()));
        }
        Ok(steps)
    }

    /// Takes several titles off. They can be put back for 30 days.
    pub async fn remove_items(&self, u: &User, b: &Board, which: &[(i64, i64)]) -> Res<i64> {
        let sql = "UPDATE board_item SET removed = ? WHERE board = ? AND title = ? AND season = ? AND removed IS NULL";
        // One moment for all of them, by which they can be put back together.
        let at = now();
        let steps = chosen(which)?.iter().map(|k| Stmt::new(sql, vals![at, b.id, k.0, k.1]).expect(1)).collect();
        self.change_board(u, b.id, b.version, steps).await
    }

    /// Ranks one season instead of the whole show, or the other way round, in the same place.
    pub async fn rank_as(&self, u: &User, b: &Board, title: i64, season: i64, to: i64) -> Res<i64> {
        let i = b.item(title, season).ok_or_else(|| Fail::missing("title on this board"))?;
        let real = "SELECT COUNT(*) FROM season WHERE title = ? AND number = ?";
        if i.movie || to < 0 || (to > 0 && self.db.count(real, &vals![title, to]).await? == 0) {
            return Err(Fail::missing("season"));
        }
        if to == season {
            return Ok(b.version);
        }
        if b.item(title, to).is_some() {
            return Err(Fail::bad("That is on the board already."));
        }
        let steps = vec![
            // One that was taken off would be in the way.
            Stmt::new("DELETE FROM board_item WHERE board = ? AND title = ? AND season = ?", vals![b.id, title, to]),
            Stmt::new("UPDATE board_item SET season = ? WHERE board = ? AND title = ? AND season = ?", vals![to, b.id, title, season])
                .expect(1),
        ];
        self.change_board(u, b.id, b.version, steps).await
    }

    /// Adds titles to the pool. Returns how many were new. What is on the board already isn't added
    /// again, wherever it is. A season of a show that is there as a whole takes its place, because
    /// the two would rank the same thing twice.
    pub async fn add_items(&self, u: &User, b: &Board, wanted: &[(i64, i64)]) -> Res<usize> {
        let mut new = chosen(wanted)?;
        new.retain(|(t, s)| !b.has(*t, *s) && SEASONS.contains(s));
        new.sort_unstable();
        let ids: Vec<i64> = new.iter().map(|n| n.0).collect();
        let real: HashSet<i64> = self.about("SELECT id FROM title WHERE id IN ({})", &ids).await?.iter().map(|r| r.int(0)).collect();
        new.retain(|n| real.contains(&n.0));
        // The latest of several seasons is the one the whole show most likely stood for.
        let mut instead: HashMap<i64, i64> = HashMap::new();
        for (t, s) in new.iter().filter(|(t, s)| *s > 0 && b.item(*t, 0).is_some()) {
            instead.insert(*t, *s);
        }
        let changed = instead.len();
        new.retain(|(t, s)| instead.get(t) != Some(s));
        if b.count() + new.len() > MOST {
            return Err(Fail::bad(format!(
                "A board can hold {MOST} titles. This one has {}, and you chose {} more.",
                b.count(),
                new.len()
            )));
        }
        // The version moves first, so that a board that changed or isn't theirs gets nothing.
        let gone = "DELETE FROM board_item WHERE board = ? AND title = ? AND season = ? AND removed IS NOT NULL";
        let take = "UPDATE board_item SET season = ? WHERE board = ? AND title = ? AND season = 0 AND removed IS NULL";
        let step = |(t, s): (i64, i64)| [Stmt::new(gone, vals![b.id, t, s]), Stmt::new(take, vals![s, b.id, t]).expect(1)];
        let rows = new.iter().map(|n| vals![b.id, n.0, n.1, None::<i64>, None::<i64>, 0, now(), None::<i64>].to_vec()).collect();
        let steps = instead.into_iter().flat_map(step).chain(self.put_items(rows)).collect();
        self.change_board(u, b.id, b.version, steps).await?;
        Ok(new.len() + changed)
    }

    /// Takes a title off. It can be put back for 30 days.
    pub async fn remove_item(&self, u: &User, b: &Board, title: i64, season: i64) -> Res<i64> {
        self.remove_items(u, b, &[(title, season)]).await
    }

    pub async fn restore_item(&self, u: &User, b: &Board, title: i64, season: i64) -> Res<i64> {
        self.restore_items(u, b, &[(title, season)]).await
    }

    /// Puts back all of these that aren't on the board again by now.
    pub async fn restore_items(&self, u: &User, b: &Board, which: &[(i64, i64)]) -> Res<i64> {
        let which = chosen(which)?;
        let whole = |t: i64| b.item(t, 0).is_some() || which.contains(&(t, 0));
        let which: Vec<_> = which.iter().filter(|(t, s)| !b.has(*t, *s) && (*s == 0 || !whole(*t))).collect();
        if which.is_empty() {
            return Err(Fail::bad("That is on the board already."));
        }
        if b.count() + which.len() > MOST {
            return Err(Fail::bad(format!("A board can hold {MOST} titles, and this one has {}.", b.count())));
        }
        // Back where it was if that tier still exists. The pool otherwise.
        let sql = "UPDATE board_item SET removed = NULL WHERE board = ? AND title = ? AND season = ? AND removed IS NOT NULL";
        let lost = "UPDATE board_item SET list = NULL, tier = NULL WHERE board = ? AND title = ? AND season = ? AND tier NOT IN (SELECT id FROM tier WHERE removed IS NULL)";
        let step = |k: &(i64, i64)| [Stmt::new(sql, vals![b.id, k.0, k.1]).expect(1), Stmt::new(lost, vals![b.id, k.0, k.1])];
        self.change_board(u, b.id, b.version, which.into_iter().flat_map(step).collect()).await
    }

    pub async fn removed_items(&self, u: &User, board: i64) -> Res<Vec<Removed>> {
        let sql = format!(
            "SELECT {ITEM}, i.removed {FROM} JOIN board b ON b.id = i.board WHERE i.board = ? AND b.person = ? AND i.removed IS NOT NULL ORDER BY i.removed DESC"
        );
        Ok(self.db.rows(&sql, &vals![board, u.id]).await?.iter().map(|r| Removed { item: item(r), at: r.int(13) }).collect())
    }

    /// What someone has seen, to choose from: "shows", "seasons" or "films". `year` is the year
    /// they last watched it in.
    pub async fn seen_titles(&self, u: &User, what: &str, year: Option<i64>, finished: bool) -> Res<Vec<Seen>> {
        let films = what == "films";
        let sql = "SELECT p.title, p.season, t.name, t.movie, t.year, COALESCE(NULLIF(s.poster, ''), t.poster), t.genres, t.language, t.country, t.network, p.seen, p.last, s.episodes
            FROM (SELECT title, season, COUNT(DISTINCT number) AS seen, MAX(at) AS last FROM play WHERE person = ? GROUP BY title, season) p
            JOIN title t ON t.id = p.title LEFT JOIN season s ON s.title = p.title AND s.number = p.season AND p.season > 0 WHERE t.movie = ?";
        let mut out: Vec<Seen> = vec![];
        let mut place: HashMap<i64, usize> = HashMap::new();
        for r in self.db.rows(sql, &vals![u.id, films]).await? {
            let (season, last) = (r.int(1), r.int(11));
            if !films && season == 0 {
                continue;
            }
            let whole = films || r.opt_int(12).is_some_and(|n| n > 0 && r.int(10) >= n);
            let mut i = item(&r);
            (i.tier, i.position) = (None, 0);
            if what == "shows" {
                (i.season, i.name) = (0, r.text(2).into());
                if let Some(&at) = place.get(&i.title) {
                    let s = &mut out[at];
                    // A show counts as finished with every season of it that was started.
                    (s.last_seen, s.finished) = (s.last_seen.max(last), s.finished && whole);
                    continue;
                }
                place.insert(i.title, out.len());
            }
            out.push(Seen { item: i, last_seen: last, finished: whole });
        }
        let of = |t: i64| distrakkl_rules::day::month_of(distrakkl_rules::day::of_moment(t, &u.zone)) / 12;
        out.retain(|s| (!finished || s.finished) && year.is_none_or(|y| s.last_seen > 0 && of(s.last_seen) == y));
        out.sort_by_cached_key(|s| (sort_key(&s.item.name), s.item.season));
        Ok(out)
    }

    // ---- Help me rank ----

    /// The part of a list's ranking that a tier covers.
    pub fn span(l: &List, tier: i64, me: (i64, i64)) -> Range {
        let mut low = 0;
        for t in &l.tiers {
            let high = low + t.items.iter().filter(|i| (i.title, i.season) != me).count();
            if t.id == tier {
                return Range { low, high };
            }
            low = high;
        }
        Range::all(low)
    }

    pub fn question(&self, b: &Board, list: i64, title: i64, season: i64, range: Option<Range>) -> Res<Question> {
        let l = b.list(list).ok_or_else(|| Fail::missing("list"))?;
        let i = b.item(title, season).ok_or_else(|| Fail::missing("title on this board"))?;
        let ranked: Vec<&Item> = l.ranked().into_iter().filter(|x| (x.title, x.season) != (title, season)).collect();
        let range = range.unwrap_or(Range::all(ranked.len())).within(ranked.len());
        let against = match range.step() {
            Step::Ask(n) => Some(ranked[n].clone()),
            Step::Done(_) => None,
        };
        Ok(Question { item: i.clone(), against, low: range.low, high: range.high, left: range.questions_left() })
    }

    /// Takes one answer. Returns the range after it, or None when that was the last one and the
    /// title has been put in its place.
    pub async fn answer(&self, u: &User, b: &Board, list: i64, q: &Question, tier: Option<i64>, a: Option<Answer>) -> Res<Option<Range>> {
        let range = Range { low: q.low, high: q.high };
        let range = a.map_or(range, |a| range.after(a));
        let Step::Done(at) = range.step() else { return Ok(Some(range)) };
        let l = b.list(list).ok_or_else(|| Fail::missing("list"))?;
        let me = (q.item.title, q.item.season);
        let mut left = at;
        let mut to = None;
        for t in &l.tiers {
            let n = t.items.iter().filter(|i| (i.title, i.season) != me).count();
            // Between two tiers it could end one or start the next. The tier that was picked
            // decides; otherwise the upper one.
            if tier.map_or(n > 0, |x| x == t.id) && left <= n {
                to = Some((t.id, left));
                break;
            }
            left = left.saturating_sub(n);
        }
        let first = l.tiers.first().ok_or_else(|| Fail::bad("Add a tier to this list first."))?;
        let (tier, place) = to.unwrap_or((first.id, usize::MAX));
        self.place(u, b, me.0, me.1, Some(tier), Some(place)).await?;
        Ok(None)
    }

    // ---- Putting one tier in order ----

    /// The next question about a tier. Titles are compared one by one with those that are in order
    /// already, so stopping halfway loses nothing and a title added later is all there is to ask about.
    pub fn arranging(&self, b: &Board, tier: i64, range: Option<Range>) -> Res<Arranging> {
        let (sorted, rest) = b.tier(tier)?.1.split();
        let (done, of) = (sorted.len(), sorted.len() + rest.len());
        let Some(next) = rest.first() else { return Ok(Arranging { version: b.version, done, of, left: 0, question: None }) };
        let range = range.unwrap_or(Range::all(done)).within(done);
        // A range with nothing left in it was made up, because an answer that leaves none is acted on.
        let (range, at) = match range.step() {
            Step::Ask(n) => (range, n),
            Step::Done(_) => (Range::all(done), done / 2),
        };
        let left = range.questions_left();
        let q = Question { item: (*next).clone(), against: Some(sorted[at].clone()), low: range.low, high: range.high, left };
        Ok(Arranging { version: b.version, done, of, left: left + questions_to_sort(done + 1, of), question: Some(q) })
    }

    /// Takes one answer about the title `me`. Returns the range after it when there's more to ask
    /// about the same title.
    pub async fn arrange(
        &self,
        u: &User,
        b: &Board,
        tier: i64,
        me: Option<(i64, i64)>,
        range: Option<Range>,
        turn: Turn,
    ) -> Res<Option<Range>> {
        let t = b.tier(tier)?.1;
        let (sorted, rest) = t.split();
        let mut sorted: Vec<_> = sorted.iter().map(|i| i.key()).collect();
        if turn == Turn::Again {
            self.change_board(u, b.id, b.version, vec![t.mark(&[])]).await?;
            return Ok(None);
        }
        let me = me.ok_or_else(|| Fail::bad("Say which title this is about."))?;
        let others: Vec<_> = t.items.iter().map(Item::key).filter(|k| *k != me).collect();
        let place = |k: &(i64, i64)| others.iter().position(|o| o == k);
        let at = match turn {
            Turn::Undo => {
                if !t.sorted.contains(&me) {
                    return Err(Fail::missing("title in this tier"));
                }
                sorted.retain(|k| *k != me);
                // Before all that is still to come, so that it's asked about next.
                rest.first().and_then(|i| place(&i.key()))
            }
            _ if rest.first().is_none_or(|i| i.key() != me) => return Err(Fail::stale()),
            Turn::Later => None,
            _ => {
                let a = match turn {
                    Turn::Better => Answer::Better,
                    Turn::Worse => Answer::Worse,
                    _ => Answer::Same,
                };
                let range = range.unwrap_or(Range::all(sorted.len())).within(sorted.len()).after(a);
                let Step::Done(n) = range.step() else { return Ok(Some(range)) };
                let at = match sorted.get(n) {
                    Some(next) => place(next),
                    None => sorted.last().and_then(place).map(|p| p + 1),
                };
                sorted.insert(n, me);
                at
            }
        };
        let mut steps = Self::placing(b, &[me], Some(tier), at)?;
        steps.push(t.mark(&sorted));
        self.change_board(u, b.id, b.version, steps).await?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(title: i64, name: &str, movie: bool, year: i64, genres: &str) -> Item {
        Item {
            title,
            season: 0,
            name: name.into(),
            movie,
            year: Some(year),
            poster: String::new(),
            genres: genres.into(),
            language: "en".into(),
            country: "us".into(),
            network: "HBO".into(),
            tier: None,
            position: 0,
            ..Item::default()
        }
    }

    #[test]
    fn rules_choose_what_a_list_offers() {
        let pool = [
            it(1, "The Wire", false, 2002, "|crime|drama|"),
            it(2, "Heat", true, 1995, "|crime|"),
            it(3, "Barry", false, 2018, "|comedy|"),
        ];
        let got = |r: Rules| r.pick(&pool).iter().map(|i| i.title).collect::<Vec<_>>();
        assert_eq!(got(Rules::default()), [1, 2, 3]);
        assert_eq!(got(Rules { movie: Some(false), ..Default::default() }), [1, 3]);
        assert_eq!(got(Rules { genre: "crime".into(), to_year: Some(2000), ..Default::default() }), [2]);
        assert_eq!(got(Rules { genre: "-crime".into(), ..Default::default() }), [3]);
        assert_eq!(got(Rules { network: "hbo".into(), words: "wire".into(), ..Default::default() }), [1]);
    }

    #[test]
    fn what_comes_from_a_file_is_tidied() {
        let r = Rules { genre: " drama\n".into(), words: "x".repeat(5_000), from_year: Some(1990), ..Rules::default() }.tidied();
        assert_eq!((r.genre.as_str(), r.words.len(), r.from_year), ("drama", 1_000, Some(1990)));
    }

    #[test]
    fn titles_chosen_twice_count_once() {
        assert_eq!(chosen(&[(3, 0), (1, 2), (3, 0), (1, 1)]).unwrap(), [(3, 0), (1, 2), (1, 1)]);
        assert!(chosen(&vec![(1, 0); MOST + 1]).is_err());
    }

    #[test]
    fn a_tier_knows_what_is_in_order() {
        let items: Vec<Item> = (1..=4).map(|n| it(n, "x", false, 2000, "")).collect();
        let mut t = Tier { id: 1, name: "A".into(), colour: "#ffffff".into(), items, sorted: vec![] };
        let split = |t: &Tier| {
            let (a, b) = t.split();
            [a, b].map(|l| l.iter().map(|i| i.title).collect::<Vec<_>>())
        };
        assert_eq!(split(&t), [vec![1], vec![2, 3, 4]]);
        // The order is the tier's own, and what left it doesn't count.
        t.sorted = vec![(4, 0), (9, 0), (2, 0)];
        assert_eq!(split(&t), [vec![2, 4], vec![1, 3]]);
        t.items.clear();
        assert_eq!(split(&t), [Vec::<i64>::new(), vec![]]);
    }

    #[test]
    fn colours_are_colours() {
        assert_eq!(colour("#FF7f00").unwrap(), "#ff7f00");
        assert!(colour("#ff7f0").is_err() && colour("red;x").is_err() && colour("#ff7f0g").is_err());
    }
}
