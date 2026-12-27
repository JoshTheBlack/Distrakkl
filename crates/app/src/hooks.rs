//! Webhooks: telling an address someone entered that something happened.
//!
//! Nothing here knows who is listening. Everything there is to say is sent as one flat piece of
//! JSON, which also carries the sentence that Discord, Slack and the like show. Whoever listens for
//! something else gets a body its owner writes.

use crate::{
    App,
    arrivals::{self, Entry},
    auth::User,
    calendar::{Ask, Kind, parse_query},
    error::{Fail, Res},
    ids::{self, now},
    net::Trust,
    people::tidy,
    titles::unbar,
};
use distrakkl_rules::day;
use distrakkl_store::{Stmt, vals};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashSet},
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
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Hook {
    pub id: i64,
    pub name: String,
    /// The site it sends to. The rest of the address isn't shown again.
    pub site: String,
    pub events: Vec<Event>,
    pub query: String,
    pub body: String,
    pub paused: bool,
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
/// Something pressed by mistake can be taken back this long before anyone hears of it.
const GRACE: i64 = 60;
/// How many days ahead something new is told of.
const AHEAD: i64 = 120;
/// How many new titles one webhook is told of at a time. The rest follow the next time.
const AT_ONCE: usize = 20;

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
}

impl App {
    pub async fn hooks(&self, u: &User) -> Res<Vec<Hook>> {
        let sql = "SELECT id, name, site, events, query, body, paused, sent, note, (SELECT COUNT(*) FROM hook_send s WHERE s.hook = hook.id) FROM hook WHERE person = ? ORDER BY id";
        let rows = self.db.rows(sql, &vals![u.id]).await?;
        let one = |mut r: distrakkl_store::Row| Hook {
            id: r.int(0),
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
        let new = id.unwrap_or_else(ids::next);
        let address = w.url.trim();
        let secret = match (address, &before) {
            ("", Some(_)) => None,
            ("", None) => return Err(Fail::bad("Enter the address to send to.")),
            (a, _) if a.len() > 2_000 => return Err(Fail::bad("That address is too long.")),
            (a, _) => {
                let url = Url::parse(a).map_err(|_| Fail::bad("Enter the whole address, starting with https://."))?;
                self.net.to(Self::hook_trust(u.admin), &url).map_err(Fail::bad)?;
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
        self.hook(u, id).await?;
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
        match self.deliver(id, u.admin, r.text(0), r.text(1), &with).await {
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
        let sql = "SELECT id FROM hook WHERE person = ? AND paused = 0 AND events LIKE ?";
        let hooks = self.db.rows(sql, &vals![person, format!("%|{}|%", event.name())]).await?;
        // Whoever hadn't heard of the one doesn't need to hear of the other.
        let steps: Vec<Stmt> = hooks
            .iter()
            .map(|r| r.int(0))
            .filter(|h| !back.contains(h))
            .map(|h| send(h, person, event, (title, season), if event == Event::Finished { 0 } else { GRACE }))
            .collect();
        self.db.batch(&steps).await?;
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

    async fn deliver(&self, id: i64, admin: bool, secret: &str, body: &str, with: &Map<String, Value>) -> Result<(), Refused> {
        let no = |why: &str, for_good| Refused { why: why.into(), for_good };
        let lost = || no("Its address can't be read any more. Enter it again.", true);
        let url: Url = self.vault.open(&purpose(id), secret).and_then(|u| u.parse().ok()).ok_or_else(lost)?;
        let client = self.net.to(Self::hook_trust(admin), &url).map_err(|why| no(&why, true))?;
        let body = if body.is_empty() {
            let mut all = with.clone();
            // A title could be called @everyone, and Discord would call everyone.
            all.insert("allowed_mentions".into(), json!({ "parse": [] }));
            all.into()
        } else {
            fill(&serde_json::from_str(body).map_err(|_| no("What it sends isn't JSON any more.", true))?, with)
        };
        // Only whether it worked is looked at: what an address answers is none of the reader's business.
        let r = client.post(url).timeout(Duration::from_secs(10)).json(&body).send().await.map_err(|e| {
            if e.is_timeout() {
                no("It didn't answer in time.", false)
            } else {
                no("It can't be reached. On a private network, an administrator has to approve its name first.", false)
            }
        })?;
        match r.status().as_u16() {
            200..300 => Ok(()),
            n @ 300..400 => Err(no(&format!("It answered {n}, which means it has moved. Enter its new address."), true)),
            n @ (400 | 401 | 403 | 404 | 405 | 410 | 422) => Err(no(&format!("It answered {n}, so it doesn't take what was sent."), true)),
            n => Err(no(&format!("It answered {n}."), false)),
        }
    }

    pub(crate) async fn send_hooks(&self) -> Res<String> {
        if self.cfg.rehearsal {
            return Ok("Nothing to do".into());
        }
        let sql = "SELECT s.id, s.hook, s.event, s.title, s.season, s.at, s.tries, h.secret, h.body, p.name, p.admin FROM hook_send s JOIN hook h ON h.id = s.hook JOIN person p ON p.id = s.person WHERE s.due <= ? AND h.paused = 0 AND p.disabled = 0 ORDER BY s.id LIMIT 100";
        let due = self.db.rows(sql, &vals![now()]).await?;
        if due.is_empty() {
            return Ok("Nothing to do".into());
        }
        let (mut sent, mut failed, mut resting) = (0, 0, HashSet::new());
        for r in &due {
            let (id, hook, tries) = (r.int(0), r.int(1), r.int(6));
            // One that doesn't answer keeps the others waiting only once.
            if resting.contains(&hook) {
                continue;
            }
            let wait = WAITS.get(tries as usize).copied().unwrap_or(0);
            // Counted before it is sent, so that stopping half-way can't send it for ever.
            let sql = "UPDATE hook_send SET tries = tries + 1, due = ? WHERE id = ? AND tries = ?";
            if self.db.run(Stmt::new(sql, vals![now() + wait.max(60), id, tries])).await? == 0 {
                continue;
            }
            let gone = Stmt::new("DELETE FROM hook_send WHERE id = ?", vals![id]);
            let Some(event) = Event::parse(r.text(2)) else { continue };
            let Ok(with) = self.said(r.text(9), event, (r.int(3), r.int(4)), r.int(5)).await else {
                self.db.run(gone).await?;
                continue;
            };
            let note = |note: String, at: Option<i64>| match at {
                Some(at) => Stmt::new("UPDATE hook SET note = ?, sent = ? WHERE id = ?", vals![note, at, hook]),
                None => Stmt::new("UPDATE hook SET note = ? WHERE id = ?", vals![note, hook]),
            };
            match self.deliver(hook, r.flag(10), r.text(7), r.text(8), &with).await {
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
        Ok(format!("Sent {sent} webhooks, {failed} failed"))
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
    fn every_event_reads_back() {
        for (e, name, label) in Event::EVERY {
            assert_eq!((Event::parse(name), e.name(), e.label()), (Some(e), name, label));
        }
    }
}
