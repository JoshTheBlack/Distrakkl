//! Every table, in one place.
//!
//! Names must be ordinary words on every engine, since they are never quoted; the driver test
//! catches one that isn't.
//!
//! The same list creates the database on every engine and copies one engine's data to another.

use crate::Dialect;
use Kind::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Text that can be part of a key or index. 191 characters is the most every engine can index.
    Key,
    Text,
    Int,
    /// Like the above, but may hold no value.
    OptKey,
    OptInt,
}

pub struct Table {
    pub name: &'static str,
    pub columns: &'static [(&'static str, Kind)],
    /// The primary key.
    pub key: &'static str,
    pub unique: &'static [&'static str],
    pub index: &'static [&'static str],
}

const fn table(name: &'static str, key: &'static str, columns: &'static [(&'static str, Kind)]) -> Table {
    Table { name, columns, key, unique: &[], index: &[] }
}

impl Table {
    const fn unique(mut self, u: &'static [&'static str]) -> Self {
        self.unique = u;
        self
    }
    const fn index(mut self, i: &'static [&'static str]) -> Self {
        self.index = i;
        self
    }
}

pub const TABLES: &[Table] = &[
    // --- running the app ---
    table("setting", "name", &[("name", Key), ("value", Text)]),
    // Background work: when each job last ran and is next due.
    table("job", "name", &[("name", Key), ("due", Int), ("ran", Int), ("failed", Int), ("note", Text)]),
    table("audit", "id", &[("id", Int), ("at", Int), ("who", Text), ("what", Text)]).index(&["at"]),
    // --- people ---
    table(
        "person",
        "id",
        &[
            ("id", Int),
            ("name", Key),
            // Always lower case, so that one name can't be two people.
            ("handle", Key),
            ("email", OptKey),
            ("admin", Int),
            ("disabled", Int),
            ("zone", Key),
            ("picture", OptKey),
            // Only ever filled by an import from the previous version, and emptied once the person
            // has another way to sign in.
            ("old_password", OptKey),
            ("prefs", Text),
            ("created", Int),
            ("seen", Int),
        ],
    )
    .unique(&["handle"]),
    // Who a sign-in provider says someone is.
    table("identity", "issuer, subject", &[("issuer", Key), ("subject", Key), ("person", Int), ("created", Int)]).index(&["person"]),
    table("passkey", "id", &[("id", Key), ("person", Int), ("name", Text), ("data", Text), ("created", Int), ("used", Int)])
        .index(&["person"]),
    // Tokens are kept only as hashes, here and in the next three tables.
    table(
        "session",
        "hash",
        &[
            ("hash", Key),
            ("person", Int),
            ("csrf", Key),
            ("sid", OptKey),
            ("tokens", Text),
            ("checked", Int),
            ("expires", Int),
            ("viewing_as", OptInt),
        ],
    )
    .index(&["person", "sid"]),
    table(
        "api_key",
        "id",
        &[("id", Int), ("hash", Key), ("person", Int), ("name", Text), ("writes", Int), ("created", Int), ("expires", Int), ("used", Int)],
    )
    .unique(&["hash"])
    .index(&["person"]),
    // Links that work once: joining, linking an account after an import, emergency sign-in.
    table("ticket", "hash", &[("hash", Key), ("kind", Key), ("person", OptInt), ("data", Text), ("expires", Int)]),
    table(
        "feed",
        "id",
        &[("id", Int), ("hash", Key), ("person", Int), ("name", Text), ("query", Text), ("all_day", Int), ("created", Int), ("used", Int)],
    )
    .unique(&["hash"])
    .index(&["person"]),
    // A person's own Trakt, Simkl, Sonarr and so on. `secret` is encrypted. For Discord there is only
    // the name and the address of the picture that the sign-in provider passed on.
    table(
        "link",
        "person, service",
        &[
            ("person", Int),
            ("service", Key),
            ("remote", Key),
            ("name", Text),
            ("secret", Text),
            ("expires", Int),
            ("progress", Text),
            ("synced", Int),
            // Whether what they watch is put on their watchlist there.
            ("lists", Int),
        ],
    ),
    // What has been put on a watchlist, and whether the app did that or found it there.
    table("listed", "person, service, title", &[("person", Int), ("service", Key), ("title", Int), ("ours", Int)]),
    table(
        "mail",
        "id",
        &[("id", Int), ("recipient", Text), ("subject", Text), ("body", Text), ("stop", Text), ("due", Int), ("tries", Int)],
    )
    .index(&["due"]),
    // The day the last of each kind of email someone asked for was due.
    table("letter", "person, kind", &[("person", Int), ("kind", Key), ("day", Int)]),
    // Addresses that are told when something happens. The address is encrypted, because whoever has
    // it can use it. `site` is the part of it that can be shown. `events` is written like genres, and
    // `query` says which calendar's new titles to tell of. An empty `body` sends everything.
    table(
        "hook",
        "id",
        &[
            ("id", Int),
            ("person", Int),
            ("name", Text),
            ("secret", Text),
            ("site", Text),
            ("events", Text),
            ("query", Text),
            ("body", Text),
            ("paused", Int),
            ("sent", Int),
            ("note", Text),
            ("created", Int),
        ],
    )
    .index(&["person"]),
    // Which app a webhook is for, and how many seconds a mark waits before it is told.
    table("hook_way", "hook", &[("hook", Int), ("person", Int), ("app", Key), ("delay", Int)]).index(&["person"]),
    table(
        "hook_send",
        "id",
        &[
            ("id", Int),
            ("hook", Int),
            ("person", Int),
            ("event", Key),
            ("title", Int),
            ("season", Int),
            ("at", Int),
            ("due", Int),
            ("tries", Int),
        ],
    )
    .index(&["due", "hook"]),
    // --- titles: facts shared by everyone ---
    table(
        "title",
        "id",
        &[
            ("id", Int),
            ("movie", Int),
            ("name", Text),
            // Lower case, accents and a leading "the" removed: for sorting and searching.
            ("sort", Key),
            ("year", OptInt),
            ("language", Key),
            ("country", Key),
            ("network", Text),
            ("status", Key),
            // Each genre between bars, as in "|crime|drama|", so one can be searched for exactly.
            ("genres", Text),
            ("overview", Text),
            ("poster", Text),
            ("runtime", OptInt),
            ("rating", OptInt),
            // What TMDB calls popularity, times 100.
            ("popularity", OptInt),
            // The American age rating, such as tv-ma, and what TMDB calls the kind of show.
            ("age", Key),
            ("form", Key),
            // Written like genres.
            ("keywords", Text),
            // Its score at IMDb, out of 100.
            ("imdb", OptInt),
            // Which services list it, a bit for each.
            ("services", Int),
            // Which service described it (see the rank of a source), and when.
            ("source", Int),
            ("described", Int),
        ],
    )
    .index(&["sort"]),
    // Where TMDB keeps each network's logo, and whether it is light, once someone has looked.
    table("logo", "network", &[("network", Key), ("path", Text), ("light", OptInt)]),
    // What each service calls a title. One title can have several numbers at one service.
    table("title_ref", "source, movie, ref", &[("source", Key), ("movie", Int), ("ref", Key), ("title", Int)]).index(&["title"]),
    // Shows a service was asked about and doesn't have, and when.
    table("absent", "service, title", &[("service", Key), ("title", Int), ("at", Int)]),
    // One episode's place in the calendar.
    table(
        "airing",
        "title, season, number",
        &[
            ("title", Int),
            ("season", Int),
            ("number", Int),
            // The day it airs where it airs, and the moment when a service knows it.
            ("day", Int),
            ("at", OptInt),
            // 0 ordinary, 1 mid-season finale, 2 season finale, 3 series finale.
            ("finale", Int),
            ("name", Text),
            ("runtime", OptInt),
            ("rating", OptInt),
            ("source", Int),
            // When a service first listed it. An episode that drops off a full listing is removed.
            ("listed", Int),
        ],
    )
    .index(&["day", "at"]),
    table(
        "movie_release",
        "title, region, kind",
        &[("title", Int), ("region", Key), ("kind", Int), ("day", Int), ("source", Int), ("listed", Int)],
    )
    .index(&["day"]),
    // The shape of a season: enough to say how far through it someone is.
    table(
        "season",
        "title, number",
        &[
            ("title", Int),
            ("number", Int),
            ("episodes", Int),
            ("first", OptInt),
            ("last", OptInt),
            ("weekday", OptInt),
            ("name", Text),
            ("poster", Text),
            ("overview", Text),
            ("checked", Int),
        ],
    ),
    // --- calendar ---
    table("hidden", "person, title", &[("person", Int), ("title", Int), ("created", Int)]),
    table("view", "id", &[("id", Int), ("person", Int), ("name", Text), ("query", Text), ("position", Int)]).index(&["person"]),
    // How many titles a month of someone's calendar had, on each day they looked.
    table(
        "tally",
        "person, kind, month, day",
        &[("person", Int), ("kind", Key), ("month", Int), ("day", Int), ("titles", Int), ("at", Int)],
    ),
    // What was on a month of a calendar when its owner last said they had seen what's new there. For
    // a webhook that tells of new titles, what it has told already; its month is 0. `titles` holds a
    // title and season for each, as in "12-1 15-0".
    table("known", "person, kind, month", &[("person", Int), ("kind", Key), ("month", Int), ("titles", Text), ("at", Int)]),
    // Not secret: its owner has to be able to see it again, and gives it to others. `options` is
    // written like the rest of an address.
    table("share", "id", &[("id", Int), ("path", Key), ("person", Int), ("options", Text), ("created", Int)])
        .unique(&["path"])
        .index(&["person"]),
    // Addresses that were given out once. Nobody else can have them, or old links would lead to a stranger.
    table("retired", "path", &[("path", Key), ("owner", Int), ("at", Int)]),
    // What its owner wants to see in the picture other sites show of a shared page.
    table("featured", "share, month, title", &[("share", Int), ("month", Int), ("title", Int), ("person", Int)]).index(&["person"]),
    // --- Distrakt ---
    table(
        "play",
        "person, title, season, number, at",
        &[("person", Int), ("title", Int), ("season", Int), ("number", Int), ("at", Int), ("service", Key), ("ref", Key)],
    ),
    // The seasons someone is following.
    table("tracked", "person, title, season", &[("person", Int), ("title", Int), ("season", Int), ("added", Int), ("state", Key)]),
    table("to_watch", "person, title", &[("person", Int), ("title", Int), ("added", Int)]),
    // What someone put off. `season` is 0 for a film, and `since` is when they began watching it again, or 0.
    table("backlog", "person, title, season", &[("person", Int), ("title", Int), ("season", Int), ("added", Int), ("since", Int)]),
    // One line of one month's posts. Months are numbered year * 12 + month - 1.
    table(
        "month_line",
        "person, month, title, season, kind",
        &[
            ("person", Int),
            ("month", Int),
            ("title", Int),
            ("season", Int),
            ("kind", Key),
            ("watched", OptInt),
            ("total", OptInt),
            ("note", Text),
            ("created", Int),
        ],
    ),
    // --- Ranker ---
    table("board", "id", &[("id", Int), ("person", Int), ("name", Text), ("version", Int), ("position", Int), ("created", Int)])
        .index(&["person"]),
    table("board_list", "id", &[("id", Int), ("board", Int), ("name", Text), ("rules", Text), ("position", Int)]).index(&["board"]),
    // A removed tier remembers which titles it held, so that it can be put back.
    table(
        "tier",
        "id",
        &[("id", Int), ("list", Int), ("name", Text), ("colour", Key), ("position", Int), ("removed", OptInt), ("held", Text)],
    )
    .index(&["list"]),
    // Season 0 means the whole show or a film; real specials are never ranked on their own.
    // No tier means the title is still in the pool.
    table(
        "board_item",
        "board, title, season",
        &[
            ("board", Int),
            ("title", Int),
            ("season", Int),
            ("list", OptInt),
            ("tier", OptInt),
            ("position", Int),
            ("added", Int),
            ("removed", OptInt),
        ],
    )
    .index(&["tier"]),
];

/// The statements that create everything, safe to run on a database that already has it.
pub(crate) fn create(d: Dialect) -> Vec<String> {
    let mut out = vec![];
    for t in TABLES {
        let mut parts: Vec<String> = t
            .columns
            .iter()
            .map(|(name, kind)| {
                let sql = match kind {
                    Key | OptKey => "VARCHAR(191)",
                    // MySQL's TEXT stops at 64 KB.
                    Text if d == Dialect::Mysql => "MEDIUMTEXT",
                    Text => "TEXT",
                    Int | OptInt => "BIGINT",
                };
                let need = if matches!(kind, OptKey | OptInt) { "" } else { " NOT NULL" };
                format!("{name} {sql}{need}")
            })
            .collect();
        parts.push(format!("PRIMARY KEY ({})", t.key));
        parts.extend(t.unique.iter().map(|u| format!("UNIQUE ({})", u)));
        let end = match d {
            // Without this, MySQL would treat "Silo" and "silo" as the same key.
            Dialect::Mysql => " CHARACTER SET utf8mb4 COLLATE utf8mb4_bin",
            // The primary key is the table itself, which saves an index and a lookup.
            Dialect::Sqlite => " WITHOUT ROWID",
            Dialect::Postgres => "",
        };
        out.push(format!("CREATE TABLE IF NOT EXISTS {} ({}){end}", t.name, parts.join(", ")));
        for i in t.index {
            let exists = if d == Dialect::Mysql { "" } else { "IF NOT EXISTS " };
            out.push(format!("CREATE INDEX {exists}ix_{}_{i} ON {} ({})", t.name, t.name, i));
        }
    }
    out
}
