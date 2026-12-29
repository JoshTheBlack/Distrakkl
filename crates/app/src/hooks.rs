//! Webhooks: telling an address someone entered that something happened.
//!
//! Discord and Slack get a message that looks like the title's card. Every other app gets all there
//! is to say as one flat piece of JSON, or a body its owner writes.

use crate::{
    App,
    arrivals::{self, Entry},
    auth::User,
    calendar::{Ask, Card, Kind, parse_query},
    error::{Fail, Res},
    ids::{self, now},
    messages::Message,
    net::Trust,
    people::tidy,
    titles::unbar,
};
use distrakkl_rules::day;
use distrakkl_store::{Row, Stmt, vals};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    time::Duration,
};
use url::Url;
use utoipa::ToSchema;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Event {
    /// You marked something as watching.
    Watching,
    /// You took that back.
    Unwatched,
    /// You hid something.
    Hidden,
    /// You finished a season on Distrakt, or a film you wanted to watch.
    Finished,
    /// Something appeared on a calendar.
    New,
}

impl Event {
    pub const EVERY: [(Event, &'static str, &'static str); 5] = [
        (Event::Watching, "watching", "I mark something as watching"),
        (Event::Unwatched, "unwatched", "I stop watching something"),
        (Event::Hidden, "hidden", "I hide something"),
        (Event::Finished, "finished", "I finish a season, or a film I wanted to watch"),
        (Event::New, "new", "Something new appears on a calendar"),
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Self::EVERY.iter().find(|e| e.1 == s).map(|e| e.0)
    }

    pub fn name(self) -> &'static str {
        Self::EVERY.iter().find(|e| e.0 == self).map_or("", |e| e.1)
    }

    pub fn label(self) -> &'static str {
        Self::EVERY.iter().find(|e| e.0 == self).map_or("", |e| e.2)
    }
}

/// Which app listens, and so what a message looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Listener {
    Discord,
    Slack,
    Other,
}

impl Listener {
    /// As it is written down, and what people call it.
    pub const EVERY: [(Listener, &'static str, &'static str); 3] =
        [(Listener::Discord, "discord", "Discord"), (Listener::Slack, "slack", "Slack"), (Listener::Other, "other", "Other")];

    pub fn parse(s: &str) -> Option<Self> {
        Self::EVERY.iter().find(|e| e.1 == s).map(|e| e.0)
    }

    pub fn name(self) -> &'static str {
        Self::EVERY.iter().find(|e| e.0 == self).map_or("", |e| e.1)
    }

    pub fn label(self) -> &'static str {
        Self::EVERY.iter().find(|e| e.0 == self).map_or("", |e| e.2)
    }

    /// Whose address it is. Nobody said so when the first webhooks were made.
    fn of(site: &str) -> Self {
        if ["discord.com", "discordapp.com"].iter().any(|d| site == *d || site.strip_suffix(d).is_some_and(|s| s.ends_with('.'))) {
            Self::Discord
        } else if site == "hooks.slack.com" {
            Self::Slack
        } else {
            Self::Other
        }
    }

    /// What was said about it, or else what its address says.
    fn read(said: Option<&str>, site: &str, body: &str) -> Self {
        said.and_then(Self::parse).unwrap_or_else(|| if body.is_empty() { Self::of(site) } else { Self::Other })
    }

    /// What is wrong with an address for this app, as far as can be told by looking at it. Other
    /// sites can take the same messages, so only a mix-up is refused.
    fn wrong(self, url: &Url) -> Option<&'static str> {
        let (whose, path) = (Self::of(url.host_str().unwrap_or_default()), url.path().trim_end_matches('/'));
        match (self, whose) {
            (Self::Discord, Self::Slack) => Some("That is an address at Slack. Make a webhook for Slack instead."),
            (Self::Slack, Self::Discord) => Some("That is an address at Discord. Make a webhook for Discord instead."),
            (Self::Discord, Self::Discord) if path.ends_with("/slack") || path.ends_with("/github") => {
                Some("Leave off the last part of that address, /slack or /github.")
            }
            (Self::Slack, Self::Slack) if !path.starts_with("/services/") => {
                Some("That address belongs to a workflow. Use one from Incoming Webhooks, which has /services/ in it.")
            }
            _ => None,
        }
    }
}

/// What someone wants a webhook to be.
#[derive(Clone, Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Wish {
    pub name: String,
    /// Where to send to. Leave it empty to keep the one that is saved.
    #[serde(default)]
    pub url: String,
    pub events: Vec<Event>,
    /// For `new`: which calendar, such as `kind=premieres&genre=-news`. With `usual=yes` it goes by
    /// your usual filter, and so do all premieres, which it is when empty.
    #[serde(default)]
    pub query: String,
    /// JSON to send in place of the usual, with words like `{title}` where something is filled in.
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub paused: bool,
    /// Which app it is for. Left out, it stays as it is, and a new one goes by its address.
    #[serde(default)]
    pub app: Option<Listener>,
    /// How many seconds something you mark waits, so that you can take it back: 0 to 3600. Left
    /// out, it stays as it is, and a new one waits 5.
    #[serde(default)]
    pub delay: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Hook {
    pub id: i64,
    pub name: String,
    pub app: Listener,
    /// The site it sends to. The rest of the address isn't shown again.
    pub site: String,
    pub events: Vec<Event>,
    pub query: String,
    pub body: String,
    pub paused: bool,
    /// How many seconds something you mark waits before it is sent.
    pub delay: i64,
    /// When something last arrived, or 0.
    pub sent: i64,
    /// How many are still to be sent.
    pub waiting: i64,
    /// What went wrong the last time, if anything did.
    pub note: String,
}

/// The words a body of one's own can use, each with an example.
pub const WORDS: [(&str, &str); 21] = [
    ("event", "watching"),
    ("text", "Sam is watching Silo, season 2"),
    ("person", "Sam"),
    ("title", "Silo"),
    ("year", "2023"),
    ("type", "show, or movie"),
    ("season", "2"),
    ("episodes", "10"),
    ("starts", "2024-11-15"),
    ("network", "Apple TV+"),
    ("genres", "drama, science-fiction"),
    ("overview", "What it is about"),
    ("poster", "Address of its picture"),
    ("link", "Its page here"),
    ("tmdb_id", "125988"),
    ("tvdb_id", "403245"),
    ("imdb_id", "tt14688458"),
    ("trakt_id", "180770"),
    ("simkl_id", "1639612"),
    ("at", "1735689600"),
    ("content", "The same as text"),
];

/// The calendars most would choose from to hear of new titles, with the filter they usually have.
pub const USUAL: [(&str, &str); 4] = [
    ("kind=series&usual=yes", "New shows"),
    ("kind=premieres&usual=yes", "Premieres"),
    ("kind=finales&usual=yes", "Finales"),
    ("kind=movies&usual=yes", "Films"),
];

/// How long to wait after each attempt that failed. After the last one it is given up.
const WAITS: [i64; 7] = [60, 300, 1_800, 7_200, 21_600, 43_200, 0];
/// Something pressed by mistake can be taken back this many seconds before anyone hears of it,
/// unless its owner chose otherwise.
pub const GRACE: i64 = 5;
pub const LONGEST: i64 = 3_600;
/// How many days ahead something new is told of.
const AHEAD: i64 = 120;
/// How many new titles one webhook is told of at a time. The rest follow the next time.
const AT_ONCE: usize = 20;
/// Discord and Slack turn away whoever sends faster than about one a second.
const IN_A_ROW: usize = 4;
const REST: i64 = 4;

fn purpose(id: i64) -> String {
    format!("hook/{id}")
}

/// Fills in a body. Values take the place of words inside of texts, so nothing in a value can
/// change the shape of what is sent. A text that is one word alone becomes the value itself, which
/// keeps numbers numbers.
fn fill(body: &Value, with: &Map<String, Value>) -> Value {
    match body {
        Value::String(s) => {
            if let Some(v) = s.strip_prefix('{').and_then(|s| s.strip_suffix('}')).and_then(|w| with.get(w)) {
                return v.clone();
            }
            let (mut out, mut rest) = (String::with_capacity(s.len()), s.as_str());
            while let Some(from) = rest.find('{') {
                out.push_str(&rest[..from]);
                rest = &rest[from..];
                let word = rest.find('}').and_then(|to| Some((to, with.get(&rest[1..to])?)));
                let Some((to, v)) = word else {
                    out.push('{');
                    rest = &rest[1..];
                    continue;
                };
                match v {
                    Value::String(v) => out.push_str(v),
                    Value::Null => {}
                    v => out.push_str(&v.to_string()),
                }
                rest = &rest[to + 1..];
            }
            out.push_str(rest);
            Value::String(out)
        }
        Value::Array(a) => a.iter().map(|v| fill(v, with)).collect(),
        Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), fill(v, with))).collect::<Map<_, _>>().into(),
        v => v.clone(),
    }
}

/// Why something didn't arrive.
struct Refused {
    why: String,
    /// Asking again wouldn't change it.
    for_good: bool,
    /// It was what was sent, and not the address.
    malformed: bool,
}

/// What an app gets that isn't Discord or Slack: everything there is, or what its owner wrote.
fn usual(body: &str, with: &Map<String, Value>) -> Res<Vec<Value>> {
    let body = if body.is_empty() {
        let mut all = with.clone();
        // A title could be called @everyone, and Discord would call everyone.
        all.insert("allowed_mentions".into(), json!({ "parse": [] }));
        all.into()
    } else {
        fill(&serde_json::from_str(body).map_err(|_| Fail::bad("What it sends isn't JSON any more."))?, with)
    };
    Ok(vec![body])
}

impl App {
    pub async fn hooks(&self, u: &User) -> Res<Vec<Hook>> {
        let sql = "SELECT h.id, h.name, h.site, h.events, h.query, h.body, h.paused, h.sent, h.note, (SELECT COUNT(*) FROM hook_send s WHERE s.hook = h.id), w.app, w.delay FROM hook h LEFT JOIN hook_way w ON w.hook = h.id WHERE h.person = ? ORDER BY h.id";
        let rows = self.db.rows(sql, &vals![u.id]).await?;
        let one = |mut r: Row| Hook {
            id: r.int(0),
            app: Listener::read(r.opt_text(10), r.text(2), r.text(5)),
            delay: r.opt_int(11).unwrap_or(GRACE),
            name: r.take(1),
            site: r.take(2),
            events: unbar(r.text(3)).iter().filter_map(|e| Event::parse(e)).collect(),
            query: r.take(4),
            body: r.take(5),
            paused: r.flag(6),
            sent: r.int(7),
            note: r.take(8),
            waiting: r.int(9),
        };
        Ok(rows.into_iter().map(one).collect())
    }

    pub async fn hook(&self, u: &User, id: i64) -> Res<Hook> {
        self.hooks(u).await?.into_iter().find(|h| h.id == id).ok_or_else(|| Fail::missing("webhook"))
    }

    fn hook_trust(admin: bool) -> Trust {
        if admin { Trust::Admin } else { Trust::Person }
    }

    /// Makes a webhook, or changes the one with this number. Returns its number.
    pub async fn save_hook(&self, u: &User, id: Option<i64>, w: &Wish) -> Res<i64> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("This is a rehearsal copy, so it tells nobody anything."));
        }
        let before = match id {
            Some(id) => Some(self.hook(u, id).await?),
            None if self.hooks(u).await?.len() >= 20 => return Err(Fail::bad("You have 20 webhooks. Remove one first.")),
            None => None,
        };
        let name = tidy(&w.name, 60);
        if name.is_empty() {
            return Err(Fail::bad("Give the webhook a name."));
        }
        if w.events.is_empty() {
            return Err(Fail::bad("Choose at least one thing to tell of."));
        }
        if !w.query.is_empty() && !parse_query(&w.query)?.0.by_month() {
            return Err(Fail::bad("Every episode is too much to tell of. Choose a calendar of premieres, finales or films."));
        }
        let body = w.body.trim();
        if body.len() > 8_000 {
            return Err(Fail::bad("What it sends can be up to 8,000 characters long."));
        }
        if !body.is_empty() && !serde_json::from_str::<Value>(body).is_ok_and(|v| v.is_object() || v.is_array()) {
            return Err(Fail::bad("What it sends has to be JSON, such as {\"message\": \"{text}\"}."));
        }
        let delay = w.delay.or(before.as_ref().map(|b| b.delay)).unwrap_or(GRACE);
        if !(0..=LONGEST).contains(&delay) {
            return Err(Fail::bad("It can wait up to 3,600 seconds, which is an hour."));
        }
        let site = Url::parse(w.url.trim()).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
        let app = w.app.or(before.as_ref().map(|b| b.app)).unwrap_or_else(|| Listener::read(None, &site, body));
        if app != Listener::Other && !body.is_empty() {
            return Err(Fail::bad("Only a webhook for another app can send something you wrote. Discord and Slack get their own message."));
        }
        let new = id.unwrap_or_else(ids::next);
        let address = w.url.trim();
        let secret = match (address, &before) {
            ("", Some(_)) => None,
            ("", None) => return Err(Fail::bad("Enter the address to send to.")),
            (a, _) if a.len() > 2_000 => return Err(Fail::bad("That address is too long.")),
            (a, _) => {
                let url = Url::parse(a).map_err(|_| Fail::bad("Enter the whole address, starting with https://."))?;
                self.net.to(Self::hook_trust(u.admin), &url).map_err(Fail::bad)?;
                if let Some(why) = app.wrong(&url) {
                    return Err(Fail::bad(why));
                }
                Some((self.vault.seal(&purpose(new), url.as_str()), url.host_str().unwrap_or_default().to_string()))
            }
        };
        let events: Vec<&str> = Event::EVERY.iter().filter(|e| w.events.contains(&e.0)).map(|e| e.1).collect();
        let events = format!("|{}|", events.join("|"));
        let mut steps = vec![];
        if let Some(b) = &before {
            let sql = "UPDATE hook SET name = ?, events = ?, query = ?, body = ?, paused = ?, note = '' WHERE id = ? AND person = ?";
            steps.push(Stmt::new(sql, vals![name, &events, &w.query, body, w.paused, new, u.id]).expect(1));
            if let Some((secret, site)) = secret {
                steps.push(Stmt::new("UPDATE hook SET secret = ?, site = ? WHERE id = ?", vals![secret, site, new]));
            }
            // A webhook that now looks somewhere else starts from what is there today.
            if b.query != w.query || b.paused || !b.events.contains(&Event::New) {
                steps.push(self.forget_told(u.id, new));
            }
            // What was waiting was for how it used to be.
            steps.push(Stmt::new("DELETE FROM hook_send WHERE hook = ?", vals![new]));
        } else if let Some((secret, site)) = secret {
            let sql = "INSERT INTO hook (id, person, name, secret, site, events, query, body, paused, sent, note, created) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 0, '', ?)";
            steps.push(Stmt::new(sql, vals![new, u.id, name, secret, site, &events, &w.query, body, w.paused, now()]));
        }
        let row = vals![new, u.id, app.name(), delay].to_vec();
        steps.extend(self.db.upserts("hook_way", &["hook"], &["hook", "person", "app", "delay"], vec![row]));
        self.db.batch(&steps).await?;
        if w.events.contains(&Event::New) {
            // Writes down what is there already, so that only what comes after it is new.
            self.run_soon("New titles for webhooks").await?;
        }
        Ok(new)
    }

    fn forget_told(&self, person: i64, hook: i64) -> Stmt {
        Stmt::new("DELETE FROM known WHERE person = ? AND kind = ?", vals![person, purpose(hook)])
    }

    pub async fn remove_hook(&self, u: &User, id: i64) -> Res<()> {
        self.hook(u, id).await?;
        let steps = [
            Stmt::new("DELETE FROM hook WHERE id = ? AND person = ?", vals![id, u.id]),
            Stmt::new("DELETE FROM hook_send WHERE hook = ?", vals![id]),
            Stmt::new("DELETE FROM hook_way WHERE hook = ?", vals![id]),
            self.forget_told(u.id, id),
        ];
        self.db.batch(&steps).await?;
        Ok(())
    }

    /// Sends an example, and says what came of it.
    pub async fn test_hook(&self, u: &User, id: i64) -> Res<String> {
        if self.cfg.rehearsal {
            return Err(Fail::bad("This is a rehearsal copy, so it tells nobody anything."));
        }
        let app = self.hook(u, id).await?.app;
        self.allow_test(u.id)?;
        let r = self.db.row("SELECT secret, body FROM hook WHERE id = ?", &vals![id]).await?.ok_or_else(|| Fail::missing("webhook"))?;
        let mut with = Map::new();
        for (w, _) in WORDS {
            with.insert(w.into(), Value::Null);
        }
        let text = "This is a test from Distrakkl";
        with.extend([
            ("event".to_string(), json!("test")),
            ("text".into(), json!(text)),
            ("content".into(), json!(text)),
            ("person".into(), json!(u.name)),
            ("title".into(), json!("A test")),
            ("type".into(), json!("show")),
            ("season".into(), json!(1)),
            ("link".into(), json!(self.cfg.link("/"))),
            ("at".into(), json!(now())),
        ]);
        // Something real, to see what it will look like.
        let sql = "SELECT a.title, a.season FROM airing a JOIN title t ON t.id = a.title WHERE a.number = 1 AND a.season > 0 AND a.day BETWEEN ? AND ? AND t.poster <> '' AND t.overview <> '' AND NOT EXISTS (SELECT 1 FROM hidden h WHERE h.title = t.id AND h.person = ?) ORDER BY COALESCE(t.popularity, 0) DESC, t.id LIMIT 1";
        let real = match app {
            Listener::Other => None,
            _ => self.db.row(sql, &vals![u.today() - 30, u.today() + 30, u.id]).await?.map(|r| (r.int(0), r.int(1))),
        };
        let bodies = match real {
            Some(e) => self.message(u, app, None, text, e, now(), false).await?,
            None => usual(r.text(1), &with)?,
        };
        match self.deliver(id, u.admin, r.text(0), &bodies).await {
            Ok(()) => Ok("It arrived.".into()),
            Err(e) => Err(Fail::bad(e.why)),
        }
    }

    /// Queues what happened for everyone's webhooks that want to know. Never fails what happened.
    pub async fn tell(&self, person: i64, event: Event, title: i64, season: i64) {
        if self.cfg.rehearsal {
            return;
        }
        if let Err(f) = self.queue(person, event, title, season).await {
            f.log();
        }
    }

    async fn queue(&self, person: i64, event: Event, title: i64, season: i64) -> Res<()> {
        let back = match event {
            Event::Watching => self.untell(person, Event::Unwatched, title).await?,
            Event::Unwatched => self.untell(person, Event::Watching, title).await?,
            _ => HashSet::new(),
        };
        let sql = "SELECT h.id, w.delay FROM hook h LEFT JOIN hook_way w ON w.hook = h.id WHERE h.person = ? AND h.paused = 0 AND h.events LIKE ?";
        let hooks = self.db.rows(sql, &vals![person, format!("%|{}|%", event.name())]).await?;
        // Whoever hadn't heard of the one doesn't need to hear of the other.
        let mut soonest = None;
        let mut steps = vec![];
        for r in hooks.iter().filter(|r| !back.contains(&r.int(0))) {
            let wait = if event == Event::Finished { 0 } else { r.opt_int(1).unwrap_or(GRACE) };
            soonest = Some(wait.min(soonest.unwrap_or(wait)));
            steps.push(send(r.int(0), person, event, (title, season), wait));
        }
        self.db.batch(&steps).await?;
        if let Some(wait) = soonest {
            self.run_by("Webhooks", now() + wait).await?;
        }
        Ok(())
    }

    /// Takes back what hasn't been sent yet. Returns which webhooks would have been told.
    pub async fn untell(&self, person: i64, event: Event, title: i64) -> Res<HashSet<i64>> {
        let which = "FROM hook_send WHERE person = ? AND title = ? AND event = ? AND tries = 0";
        let args = vals![person, title, event.name()];
        let hooks: HashSet<i64> = self.db.rows(&format!("SELECT hook {which}"), &args).await?.iter().map(|r| r.int(0)).collect();
        if !hooks.is_empty() {
            self.db.run(Stmt::new(format!("DELETE {which}"), args)).await?;
        }
        Ok(hooks)
    }

    /// Everything there is to say about something that happened.
    async fn said(&self, person: &str, event: Event, (title, season): Entry, at: i64) -> Res<Map<String, Value>> {
        let sql = "SELECT t.name, t.movie, t.year, t.network, t.genres, t.overview, t.poster, s.episodes, COALESCE(s.first, (SELECT MIN(a.day) FROM airing a WHERE a.title = t.id AND a.season = ?)), s.poster, (SELECT MIN(m.day) FROM movie_release m WHERE m.title = t.id AND m.region IN (?, '')) FROM title t LEFT JOIN season s ON s.title = t.id AND s.number = ? WHERE t.id = ?";
        let r = self.db.row(sql, &vals![season, self.region(), season, title]).await?.ok_or_else(|| Fail::missing("title"))?;
        let (name, movie) = (r.text(0), r.flag(1));
        let refs = self.db.rows("SELECT source, MIN(ref) FROM title_ref WHERE title = ? GROUP BY source", &vals![title]).await?;
        let id = |source: &str| {
            let found = refs.iter().find(|r| r.text(0) == source).map(|r| r.text(1));
            found.map_or(Value::Null, |v| v.parse::<i64>().map_or(json!(v), |n| json!(n)))
        };
        let starts = if movie { r.opt_int(10) } else { r.opt_int(8) };
        let season = (!movie && season > 0).then_some(season);
        let whole = season.map_or(name.to_string(), |s| format!("{name}, season {s}"));
        let on = starts.map(|d| day::date(d).strftime("%-d %B %Y").to_string());
        let text = match event {
            Event::Watching => format!("{person} is watching {whole}"),
            Event::Unwatched => format!("{person} stopped watching {whole}"),
            Event::Hidden => format!("{person} isn't watching {whole}"),
            Event::Finished => format!("{person} finished {whole}"),
            Event::New => format!("New: {whole}{}", on.map(|d| format!(", {d}")).unwrap_or_default()),
        };
        let some = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
        let picture = Some(r.opt_text(9).unwrap_or("")).filter(|p| !p.is_empty()).unwrap_or(r.text(6));
        let mut out = Map::new();
        for (w, _) in WORDS {
            let v = match w {
                "event" => json!(event.name()),
                "text" | "content" => json!(text),
                "person" => json!(person),
                "title" => json!(name),
                "year" => json!(r.opt_int(2)),
                "type" => json!(if movie { "movie" } else { "show" }),
                "season" => json!(season),
                "episodes" => json!(r.opt_int(7).filter(|n| *n > 0)),
                "starts" => json!(starts.map(|d| day::date(d).to_string())),
                "network" => some(r.text(3)),
                "genres" => some(&unbar(r.text(4)).join(", ")),
                "overview" => some(r.text(5)),
                "poster" => json!(self.poster(picture, 500)),
                "link" => json!(self.cfg.link(&format!("/title/{title}"))),
                "at" => json!(at),
                _ => id(w.trim_end_matches("_id")),
            };
            out.insert(w.into(), v);
        }
        Ok(out)
    }

    /// A title's card as a message for Discord or Slack, and the same without pictures.
    #[allow(clippy::too_many_arguments)]
    async fn message(
        &self,
        u: &User,
        app: Listener,
        event: Option<Event>,
        text: &str,
        (title, season): Entry,
        at: i64,
        finale: bool,
    ) -> Res<Vec<Value>> {
        let mut card: Card = self.card_of(u, title, season, finale).await?;
        // Neither shows the smaller kind of picture that pages here use.
        card.picture = self.mail_picture(&card.poster, (400, 600));
        let logo = self.logos().await?.get(&card.network).and_then(|m| self.logo_at(&m.path, 80, "png")).filter(|a| !a.ends_with(".svg"));
        let color = match event {
            Some(Event::Watching) => 0x3b_82_f6,
            Some(Event::Unwatched) => 0xf5_9e_0b,
            Some(Event::Hidden) => 0x6b_72_80,
            Some(Event::Finished) => 0x22_c5_5e,
            Some(Event::New) | None => 0xea_b3_08,
        };
        let link = self.cfg.link(&format!("/title/{title}"));
        let m = Message { text, color, card: &card, link: &link, logo, zone: &u.zone, at };
        Ok([true, false].map(|pictures| if app == Listener::Slack { m.slack(pictures) } else { m.discord(pictures) }).into())
    }

    /// Sends the first of these that is taken.
    async fn deliver(&self, id: i64, admin: bool, secret: &str, bodies: &[Value]) -> Result<(), Refused> {
        let mut done = Err(Refused { why: "There was nothing to send.".into(), for_good: true, malformed: false });
        for body in bodies {
            done = self.push(id, admin, secret, body).await;
            // 400 is what a picture that can't be fetched gets.
            if !done.as_ref().is_err_and(|e| e.malformed) {
                break;
            }
        }
        done
    }

    async fn push(&self, id: i64, admin: bool, secret: &str, body: &Value) -> Result<(), Refused> {
        let no = |why: &str, for_good| Refused { why: why.into(), for_good, malformed: false };
        let lost = || no("Its address can't be read any more. Enter it again.", true);
        let url: Url = self.vault.open(&purpose(id), secret).and_then(|u| u.parse().ok()).ok_or_else(lost)?;
        let client = self.net.to(Self::hook_trust(admin), &url).map_err(|why| no(&why, true))?;
        // Only whether it worked is looked at: what an address answers is none of the reader's business.
        let r = client.post(url).timeout(Duration::from_secs(10)).json(body).send().await.map_err(|e| {
            if e.is_timeout() {
                no("It didn't answer in time.", false)
            } else {
                no("It can't be reached. On a private network, an administrator has to approve its name first.", false)
            }
        })?;
        match r.status().as_u16() {
            200..300 => Ok(()),
            n @ 300..400 => Err(no(&format!("It answered {n}, which means it has moved. Enter its new address."), true)),
            n @ (400 | 401 | 403 | 404 | 405 | 410 | 422) => {
                Err(Refused { malformed: n == 400, ..no(&format!("It answered {n}, so it doesn't take what was sent."), true) })
            }
            n => Err(no(&format!("It answered {n}."), false)),
        }
    }

    pub(crate) async fn send_hooks(&self) -> Res<String> {
        if self.cfg.rehearsal {
            return Ok("Nothing to do".into());
        }
        let sql = "SELECT s.id, s.hook, s.event, s.title, s.season, s.at, s.tries, h.secret, h.body, p.name, p.admin, h.site, h.query, w.app, p.id FROM hook_send s JOIN hook h ON h.id = s.hook LEFT JOIN hook_way w ON w.hook = h.id JOIN person p ON p.id = s.person WHERE s.due <= ? AND h.paused = 0 AND p.disabled = 0 ORDER BY s.id LIMIT 100";
        let started = now();
        let due = self.db.rows(sql, &vals![started]).await?;
        if due.is_empty() {
            self.send_the_next(started).await?;
            return Ok("Nothing to do".into());
        }
        let (mut sent, mut failed, mut resting) = (0, 0, HashSet::new());
        let mut given: HashMap<i64, usize> = HashMap::new();
        for r in &due {
            let (id, hook, tries) = (r.int(0), r.int(1), r.int(6));
            // One that doesn't answer keeps the others waiting only once.
            if resting.contains(&hook) {
                continue;
            }
            let n = given.entry(hook).or_default();
            if *n == IN_A_ROW {
                // The rest go in a moment.
                self.run_by("Webhooks", now() + REST).await?;
                continue;
            }
            *n += 1;
            let wait = WAITS.get(tries as usize).copied().unwrap_or(0);
            // Counted before it is sent, so that stopping half-way can't send it for ever.
            let sql = "UPDATE hook_send SET tries = tries + 1, due = ? WHERE id = ? AND tries = ?";
            if self.db.run(Stmt::new(sql, vals![now() + wait.max(60), id, tries])).await? == 0 {
                continue;
            }
            let gone = Stmt::new("DELETE FROM hook_send WHERE id = ?", vals![id]);
            let Some(event) = Event::parse(r.text(2)) else { continue };
            let Ok(bodies) = self.bodies(r, event).await else {
                self.db.run(gone).await?;
                continue;
            };
            let note = |note: String, at: Option<i64>| match at {
                Some(at) => Stmt::new("UPDATE hook SET note = ?, sent = ? WHERE id = ?", vals![note, at, hook]),
                None => Stmt::new("UPDATE hook SET note = ? WHERE id = ?", vals![note, hook]),
            };
            match self.deliver(hook, r.flag(10), r.text(7), &bodies).await {
                Ok(()) => {
                    sent += 1;
                    self.db.batch(&[gone, note(String::new(), Some(now()))]).await?;
                }
                Err(e) => {
                    failed += 1;
                    resting.insert(hook);
                    let mut steps = vec![note(e.why, None)];
                    if e.for_good || wait == 0 {
                        steps.push(gone);
                    }
                    self.db.batch(&steps).await?;
                }
            }
        }
        self.send_the_next(started).await?;
        Ok(format!("Sent {sent} webhooks, {failed} failed"))
    }

    /// Comes back when the next one that wasn't due yet is.
    async fn send_the_next(&self, after: i64) -> Res<()> {
        let next = self.db.row("SELECT MIN(due) FROM hook_send WHERE due > ?", &vals![after]).await?.and_then(|r| r.opt_int(0));
        if let Some(when) = next { self.run_by("Webhooks", when).await } else { Ok(()) }
    }

    /// What to send for a row of `send_hooks`.
    async fn bodies(&self, r: &Row, event: Event) -> Res<Vec<Value>> {
        let (what, at) = ((r.int(3), r.int(4)), r.int(5));
        let with = self.said(r.text(9), event, what, at).await?;
        match Listener::read(r.opt_text(13), r.text(11), r.text(8)) {
            Listener::Other => usual(r.text(8), &with),
            app => {
                let u = self.user(r.int(14)).await?.ok_or_else(|| Fail::missing("person"))?;
                let finale = event == Event::New && parse_query(r.text(12)).is_ok_and(|q| q.0 == Kind::Finales);
                self.message(&u, app, Some(event), with["text"].as_str().unwrap_or_default(), what, at, finale).await
            }
        }
    }

    /// Looks for titles that webhooks haven't told of yet.
    pub(crate) async fn find_new_for_hooks(&self) -> Res<String> {
        let sql = "SELECT id, person, query FROM hook WHERE paused = 0 AND events LIKE '%|new|%' ORDER BY id";
        let hooks = if self.cfg.rehearsal { vec![] } else { self.db.rows(sql, &[]).await? };
        if hooks.is_empty() {
            return Ok("Nothing to do".into());
        }
        let mut told = 0;
        for r in &hooks {
            let (hook, person) = (r.int(0), r.int(1));
            let Some(u) = self.user(person).await? else { continue };
            // One that can't be read any more doesn't hold up the others.
            let query = if r.text(2).is_empty() { USUAL[1].0 } else { r.text(2) };
            let Ok((kind, mut filter)) = parse_query(query) else { continue };
            if url::form_urlencoded::parse(query.as_bytes()).any(|p| p.0 == "usual" && p.1 == "yes") {
                filter = u.prefs.usual(kind == Kind::Movies);
            }
            let found = self.calendar(&u, &Ask::new(kind, u.today(), u.today() + AHEAD, filter)).await?;
            let shown: BTreeSet<Entry> = found.cards.iter().map(|c| (c.title, c.season)).collect();
            let sql = "SELECT titles FROM known WHERE person = ? AND kind = ? AND month = 0";
            let before = self.db.row(sql, &vals![person, purpose(hook)]).await?.map(|r| arrivals::read(r.text(0)));
            let mut after = before.clone().unwrap_or_default();
            // Something a filter leaves out isn't new later on, when the filter changes. But until it
            // has been described, nobody knows yet what a filter makes of it.
            after.extend(found.listed.iter().filter(|(e, described)| *described && !shown.contains(e)).map(|l| l.0));
            let mut steps = vec![];
            match &before {
                None => after.extend(&shown),
                Some(b) => {
                    for e in shown.iter().filter(|e| !b.contains(e)).take(AT_ONCE) {
                        after.insert(*e);
                        steps.push(send(hook, person, Event::New, *e, 0));
                    }
                }
            }
            if before.as_ref() == Some(&after) {
                continue;
            }
            told += steps.len();
            let row = vals![person, purpose(hook), 0, arrivals::write(&after), now()].to_vec();
            let columns = ["person", "kind", "month", "titles", "at"];
            steps.extend(self.db.upserts("known", &columns[..3], &columns, vec![row]));
            self.db.batch(&steps).await?;
        }
        if told > 0 {
            self.run_by("Webhooks", now()).await?;
        }
        Ok(format!("{told} new titles for {} webhooks", hooks.len()))
    }
}

fn send(hook: i64, person: i64, event: Event, (title, season): Entry, wait: i64) -> Stmt {
    let sql = "INSERT INTO hook_send (id, hook, person, event, title, season, at, due, tries) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)";
    Stmt::new(sql, vals![ids::next(), hook, person, event.name(), title, season, now(), now() + wait])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_is_filled_in_without_changing_its_shape() {
        let with = json!({"title": "He said \"hi\", {\"a\": 1}", "season": 2, "year": null, "tmdb_id": 5});
        let body = json!({"id": "{tmdb_id}", "year": "{year}", "m": ["{title} S{season} ({year}) {nothing} {", 7], "{title}": "x"});
        assert_eq!(
            fill(&body, with.as_object().unwrap()),
            json!({"id": 5, "year": null, "m": ["He said \"hi\", {\"a\": 1} S2 () {nothing} {", 7], "{title}": "x"})
        );
    }

    #[test]
    fn an_address_says_whose_it_is() {
        for (site, whose) in [
            ("discord.com", Listener::Discord),
            ("ptb.discord.com", Listener::Discord),
            ("notdiscord.com", Listener::Other),
            ("hooks.slack.com", Listener::Slack),
            ("a.example", Listener::Other),
        ] {
            assert_eq!(Listener::read(None, site, ""), whose, "{site}");
        }
        assert_eq!(Listener::read(None, "discord.com", "{}"), Listener::Other);
        let wrong = |l: Listener, a: &str| l.wrong(&a.parse().unwrap()).is_some();
        assert!(!wrong(Listener::Discord, "https://discord.com/api/webhooks/1/x?thread_id=2"));
        assert!(wrong(Listener::Discord, "https://discord.com/api/webhooks/1/x/slack"));
        assert!(wrong(Listener::Slack, "https://discord.com/api/webhooks/1/x"));
        assert!(!wrong(Listener::Slack, "https://hooks.slack.com/services/T/B/x"));
        assert!(wrong(Listener::Slack, "https://hooks.slack.com/triggers/T/1/x"));
        assert!(!wrong(Listener::Slack, "https://chat.a.example/hooks/x"));
    }

    #[test]
    fn every_event_reads_back() {
        for (e, name, label) in Event::EVERY {
            assert_eq!((Event::parse(name), e.name(), e.label()), (Some(e), name, label));
        }
    }
}
