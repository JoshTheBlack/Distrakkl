//! Emails people ask for: the week's episodes of what they're watching, and their monthly posts.

use crate::{
    App,
    auth::User,
    calendar::{Ask, Card, Kind},
    error::{Fail, Res},
    ids::now,
    lookup::Scene,
    mail::{About, Mail},
    mail_page::{Page, Part, Row},
};
use distrakkl_rules::{day, filter::Filter};
use distrakkl_store::{Stmt, vals};
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc};
use utoipa::ToSchema;

/// The hour of the morning, where they are, from which one is sent.
const HOUR: i8 = 7;

/// Days after which one that was missed is left until the next time.
const LATE: i64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Letter {
    Week,
    Posts,
}

/// Someone confirming a new address of their own.
#[derive(Serialize, Deserialize)]
struct Confirm {
    person: i64,
    email: String,
    expires: i64,
}

impl Letter {
    pub const ALL: [Self; 2] = [Self::Week, Self::Posts];

    pub fn name(self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::Posts => "posts",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Week => "Every Monday: the week's episodes of what I'm watching",
            Self::Posts => "On the 1st: my Distrakt posts, for the new month and the one that ended",
        }
    }

    pub fn parse(s: &str) -> Res<Self> {
        Self::ALL.into_iter().find(|l| l.name() == s).ok_or_else(|| Fail::missing("email"))
    }

    /// The last day one was due.
    fn due(self, today: i64) -> i64 {
        match self {
            Self::Week => today - (day::weekday(today) as i64 + 6) % 7,
            Self::Posts => day::month_start(day::month_of(today)),
        }
    }
}

/// Whether it is time for one, given the day the last one was for.
fn time(l: Letter, today: i64, hour: i8, last: i64) -> bool {
    let due = l.due(today);
    due > last && today - due < LATE && (today > due || hour >= HOUR)
}

/// Sizes of pictures, twice as large as they're shown, for sharp screens.
const WIDE: (u32, u32) = (1_084, 610);
const POSTER: (u32, u32) = (152, 228);

/// The most of a description that is worth reading in an email.
const ABOUT: usize = 260;

/// Turns the address of a picture into one of the right size.
type Pictures<'a> = dyn Fn(&str, (u32, u32)) -> Option<String> + 'a;

/// What a week's email is made of, besides the cards.
struct Week<'a> {
    zone: &'a TimeZone,
    /// Where titles are, without their number.
    titles: String,
    from: i64,
    scenes: HashMap<(i64, i64, i64), Scene>,
    picture: &'a Pictures<'a>,
}

/// How much something stands out: endings first, then beginnings, then films.
fn weight(c: &Card) -> i64 {
    match (c.finale, c.first == 1, c.season == 1) {
        (3, ..) => 6,
        (_, true, true) => 5,
        (2, ..) => 4,
        (_, true, _) => 3,
        _ if c.movie => 2,
        (1, ..) => 1,
        _ => 0,
    }
}

fn shorten(text: &str) -> String {
    if text.chars().count() <= ABOUT {
        return text.to_string();
    }
    let cut: String = text.chars().take(ABOUT).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |c| c.0).trim_end_matches([',', '.', ';', ':', ' ']))
}

fn count(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

impl Week<'_> {
    fn scene(&self, c: &Card) -> Option<&Scene> {
        self.scenes.get(&(c.title, c.season, c.first))
    }

    fn row(&self, c: &Card) -> Row {
        let at = c.at.and_then(|a| jiff::Timestamp::from_second(a).ok()).map(|at| self.zone.to_datetime(at).strftime("%H:%M").to_string());
        let what = [Some(if c.movie { c.release.to_string() } else { c.code() }), (c.episodes == 1).then(|| c.episode_name.clone())];
        let more = [
            at,
            Some(c.network.clone()),
            c.runtime.filter(|m| *m > 0 && c.episodes < 2).map(|m| format!("{m} min")),
            c.imdb.filter(|r| *r > 0).map(|r| format!("IMDb {}.{}", r / 10, r % 10)),
        ];
        let join = |parts: Vec<Option<String>>| parts.into_iter().flatten().filter(|m| !m.is_empty()).collect::<Vec<_>>().join(" · ");
        // A new show is told by what it's about, and anything else by what happens in it.
        let about = self.scene(c).map(|s| s.about.as_str()).filter(|a| !a.is_empty());
        let whole = if c.movie || c.first == 1 { c.overview.as_str() } else { "" };
        Row {
            name: c.name.clone(),
            link: format!("{}{}", self.titles, c.title),
            what: join(what.to_vec()),
            tag: c.occasion().unwrap_or_default().to_string(),
            more: join(more.to_vec()),
            about: shorten(if c.season == 1 && c.first == 1 && !whole.is_empty() { whole } else { about.unwrap_or(whole) }),
            picture: (self.picture)(&c.poster, POSTER).unwrap_or_default(),
            far: c.in_season.as_ref().filter(|s| c.last > 1 && c.last <= s.episodes).map(|s| {
                // Services don't always agree on how many there are, but a finale is the last one.
                (c.last, if c.finale > 1 { c.last } else { s.episodes })
            }),
        }
    }

    /// The days at a glance, the one that stands out, and then everything a day at a time.
    fn parts(&self, cards: &[Card]) -> Vec<Part> {
        let films = cards.iter().filter(|c| c.movie).count();
        let episodes: usize = cards.iter().filter(|c| !c.movie).map(|c| c.episodes.max(1) as usize).sum();
        let what = [(episodes, "episode"), (films, "film")].into_iter().filter(|w| w.0 > 0).map(|(n, w)| count(n, w)).collect::<Vec<_>>();
        let date = |d: i64, form: &str| day::date(d).strftime(form).to_string();
        let mut out =
            vec![Part::Text(format!("{}, from {} to {}.", what.join(" and "), date(self.from, "%-d %B"), date(self.from + 6, "%-d %B")))];
        let on = |d: i64| cards.iter().filter(|c| c.day == d).map(|c| c.episodes.max(1) as usize).sum();
        out.push(Part::Days((self.from..self.from + 7).map(|d| (date(d, "%a"), date(d, "%-d"), on(d))).collect()));
        // Of those that stand out most, the best rated, and only when it has a picture to show for it.
        let wide = |c: &Card| self.scene(c).and_then(|s| s.wide.as_deref()).and_then(|w| (self.picture)(w, WIDE));
        let best = cards.iter().filter(|c| weight(c) > 0 && wide(c).is_some()).max_by_key(|c| (weight(c), c.imdb, -c.day));
        if let Some(c) = best {
            let r = self.row(c);
            let more = [date(c.day, "%A"), r.more].into_iter().filter(|m| !m.is_empty()).collect::<Vec<_>>().join(" · ");
            out.push(Part::Feature(Row { picture: wide(c).unwrap_or_default(), more, ..r }));
        }
        for day in cards.chunk_by(|a, b| a.day == b.day) {
            out.push(Part::Heading(date(day[0].day, "%A %-d %B")));
            let row = |c: &Card| {
                let r = self.row(c);
                // What it's about was said at the top.
                if best.is_some_and(|b| std::ptr::eq(b, c)) { Row { about: String::new(), ..r } } else { r }
            };
            out.push(Part::List(day.iter().map(row).collect()));
        }
        out
    }
}

impl App {
    /// Sends everyone what they've asked for and is due.
    pub async fn send_letters(self: &Arc<Self>) -> Res<String> {
        if !self.sends_mail() {
            return Ok("Nothing to do".into());
        }
        let ids = self.db.rows("SELECT id FROM person WHERE disabled = 0 AND email IS NOT NULL AND email <> ''", &[]).await?;
        let mut sent = 0;
        for r in ids {
            let Some(u) = self.user(r.int(0)).await? else { continue };
            for l in Letter::ALL.into_iter().filter(|l| u.prefs.mail.contains(l.name())) {
                let last = self.db.row("SELECT day FROM letter WHERE person = ? AND kind = ?", &vals![u.id, l.name()]).await?;
                let hour = u.zone.to_datetime(jiff::Timestamp::now()).hour();
                if !time(l, u.today(), hour, last.map_or(0, |r| r.int(0))) {
                    continue;
                }
                // Noted first: should sending fail half-way, one is missed rather than sent every hour.
                self.db
                    .upsert_many(
                        "letter",
                        &["person", "kind"],
                        &["person", "kind", "day"],
                        vec![vals![u.id, l.name(), l.due(u.today())].to_vec()],
                    )
                    .await?;
                // One person's trouble shouldn't keep anyone else from getting theirs.
                match self.send_letter(&u, l).await {
                    Ok(done) => sent += done as usize,
                    Err(f) => f.log(),
                }
            }
        }
        Ok(if sent == 0 { "Nothing to do".into() } else { format!("Wrote {sent} emails") })
    }

    /// Writes one because its reader asked for it just now.
    pub async fn send_letter_now(self: &Arc<Self>, u: &User, l: Letter) -> Res<bool> {
        self.allow_mail(u.id)?;
        self.send_letter(u, l).await
    }

    /// Writes one. False when there is nothing to say.
    async fn send_letter(self: &Arc<Self>, u: &User, l: Letter) -> Res<bool> {
        if !self.sends_mail() {
            return Err(Fail::bad("Email isn't set up here."));
        }
        let r = self.db.row("SELECT email FROM person WHERE id = ?", &vals![u.id]).await?;
        let to = r.and_then(|r| r.opt_text(0).map(String::from)).filter(|e| !e.is_empty());
        let to = to.ok_or_else(|| Fail::bad("Add your email address first."))?;
        let Some((subject, page)) = (match l {
            Letter::Week => self.week_letter(u).await?,
            Letter::Posts => self.posts_letter(u).await?,
        }) else {
            return Ok(false);
        };
        let stop = self.cfg.link(&format!("/mail/stop/{}", self.vault.seal("unsubscribe", &format!("{}/{}", u.id, l.name()))));
        let about = About { quiet: true, ..About::new("Distrakkl", "something they asked for") };
        self.queue_mail(&Mail { to, subject, page, about, stop: Some(stop) }).await?;
        Ok(true)
    }

    async fn week_letter(&self, u: &User) -> Res<Option<(String, Page)>> {
        let today = u.today();
        // They marked these themselves, so no filter gets to leave any out.
        let mut found = self.calendar(u, &Ask::new(Kind::Watching, today, today + 6, Filter::default())).await?;
        if found.cards.is_empty() {
            return Ok(None);
        }
        self.dress(u, &mut found.cards).await?;
        let week = Week {
            zone: &u.zone,
            titles: self.cfg.link("/title/"),
            from: today,
            scenes: self.scenes(&found.cards).await,
            picture: &|p, size| self.mail_picture(p, size),
        };
        let page = Page {
            preview: format!("Starting with {}.", found.cards[0].name),
            headline: "Your week.".into(),
            parts: week.parts(&found.cards),
            button: Some(("Open the calendar".into(), self.cfg.link("/calendar/watching"))),
            ..Page::default()
        };
        Ok(Some((format!("Distrakkl: your week from {}", day::date(today).strftime("%-d %B")), page)))
    }

    async fn posts_letter(self: &Arc<Self>, u: &User) -> Res<Option<(String, Page)>> {
        self.read_history_soon(u).await?;
        let this = day::month_of(u.today());
        let layout = u.prefs.layout.clone().unwrap_or_default();
        let mut parts = vec![];
        for m in [this, this - 1] {
            let month = self.month(u, m).await?;
            if month.groups.iter().all(|g| g.lines.is_empty()) {
                continue;
            }
            let link = self.post_link(u, m).await?;
            for p in self.posts(u, &month, &layout, u.prefs.nitro, link.as_deref())? {
                parts.push(Part::Heading(format!("{}: {}", month.name, p.name)));
                parts.extend(p.messages.into_iter().map(Part::Copy));
            }
        }
        if parts.is_empty() {
            return Ok(None);
        }
        parts.insert(0, Part::Text(format!("Hello {}. These are ready to copy.", u.name)));
        let page = Page {
            headline: "Your posts.".into(),
            parts,
            button: Some(("Open Distrakt".into(), self.cfg.link("/distrakt"))),
            ..Page::default()
        };
        Ok(Some((format!("Distrakkl: your posts for {}", day::month_label(this)), page)))
    }

    /// Chooses which emails someone gets.
    pub async fn choose_letters(&self, u: &User, which: &[Letter]) -> Res<()> {
        let mut p = u.prefs.clone();
        p.mail = which.iter().map(|l| l.name().to_string()).collect();
        self.save_prefs(u, &p).await
    }

    /// Whose email a link to stop one is about, and which.
    pub fn letter_of(&self, sealed: &str) -> Res<(i64, Letter)> {
        let what = self.vault.open("unsubscribe", sealed);
        let parts = what.as_deref().and_then(|w| w.split_once('/')).and_then(|(p, l)| Some((p.parse().ok()?, Letter::parse(l).ok()?)));
        parts.ok_or_else(|| Fail::new(404, "This link doesn't work. You can choose your emails on your account page."))
    }

    /// Stops one for whoever its link was sent to.
    pub async fn stop_letter(&self, sealed: &str) -> Res<()> {
        let (person, l) = self.letter_of(sealed)?;
        if let Some(u) = self.user(person).await? {
            let mut p = u.prefs.clone();
            if p.mail.remove(l.name()) {
                self.save_prefs(&u, &p).await?;
            }
        }
        Ok(())
    }

    pub async fn own_email(&self, u: &User) -> Res<Option<String>> {
        let r = self.db.row("SELECT email FROM person WHERE id = ?", &vals![u.id]).await?;
        Ok(r.and_then(|r| r.opt_text(0).map(String::from)))
    }

    /// Asks whoever reads `address` to confirm it, so that nobody gets emails meant for another.
    pub async fn offer_email(&self, u: &User, address: &str) -> Res<()> {
        let Some(email) = crate::people::email(address)? else {
            self.db.run(Stmt::new("UPDATE person SET email = NULL WHERE id = ?", vals![u.id])).await?;
            return Ok(());
        };
        if !self.sends_mail() {
            return Err(Fail::bad("Email isn't set up here."));
        }
        // It goes to an address nobody has confirmed, so to anyone at all.
        self.allow_mail(u.id)?;
        let c = Confirm { person: u.id, email: email.clone(), expires: now() + 86_400 };
        let link = self.cfg.link(&format!("/account/email/{}", self.vault.seal("email", &serde_json::to_string(&c).unwrap_or_default())));
        let page = Page {
            headline: "Is this your address?".into(),
            parts: vec![Part::Text(format!(
                "{} wants Distrakkl to write to them here. If that's you, use the button below in a browser where you're signed in.",
                u.name
            ))],
            button: Some(("Yes, this is my address".into(), link)),
            small: "The link expires in 24 hours.".into(),
            footer: "Isn't this you? Ignore this email and nothing more will come.".into(),
            ..Page::default()
        };
        let about = About::new(&u.name, "a request to confirm the address");
        self.queue_mail(&Mail { to: email, subject: "Confirm your address for Distrakkl".into(), page, about, stop: None }).await
    }

    pub async fn confirm_email(&self, u: &User, sealed: &str) -> Res<()> {
        let c: Option<Confirm> = self.vault.open("email", sealed).and_then(|t| serde_json::from_str(&t).ok());
        let c = c.filter(|c| c.expires > now()).ok_or_else(|| Fail::bad("This link has expired. Enter your address again."))?;
        if c.person != u.id {
            return Err(Fail::bad("This link is for someone else's account. Sign in as them and open it again."));
        }
        self.db.run(Stmt::new("UPDATE person SET email = ? WHERE id = ?", vals![c.email, u.id])).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(s: &str) -> i64 {
        day::parse(s).unwrap()
    }

    #[test]
    fn each_is_sent_once_in_the_morning_it_is_due() {
        // 21 December 2026 is a Monday.
        let monday = on("2026-12-21");
        assert!(!time(Letter::Week, monday, 6, 0));
        assert!(time(Letter::Week, monday, 7, monday - 7));
        assert!(!time(Letter::Week, monday, 9, monday));
        assert!(time(Letter::Week, monday + 1, 0, monday - 7), "the server was away on Monday");
        assert!(!time(Letter::Week, monday + 3, 9, monday - 7), "too late to be of use");
        assert!(time(Letter::Posts, on("2027-01-01"), 8, on("2026-12-01")));
        assert!(!time(Letter::Posts, on("2027-01-05"), 8, on("2026-12-01")));
    }

    #[test]
    fn a_week_is_written_a_day_at_a_time() {
        let zone = TimeZone::get("Europe/Paris").unwrap();
        let day = on("2026-12-21");
        let show = Card {
            name: "Tide".into(),
            season: 1,
            first: 2,
            last: 2,
            episodes: 1,
            episode_name: "Ebb".into(),
            network: "HBO".into(),
            day,
            at: Some(day * 86_400 + 72_000),
            ..Card::default()
        };
        let film = Card {
            name: "Dune".into(),
            title: 2,
            movie: true,
            release: "Digital",
            day: day + 1,
            episodes: 1,
            overview: "Sand.".into(),
            ..Card::default()
        };
        let still = Scene { about: "The water goes.".into(), wide: Some("https://image.tmdb.org/a.jpg".into()) };
        let week = Week {
            zone: &zone,
            titles: "https://tv.test/title/".into(),
            from: day,
            scenes: HashMap::from([((0, 1, 2), still)]),
            picture: &|p, _| (!p.is_empty()).then(|| p.to_string()),
        };
        let page = Page { headline: "Your week.".into(), parts: week.parts(&[show, film]), ..Page::default() };
        // Nothing stands out that has a picture, so nothing is shown twice.
        assert_eq!(
            page.text(None),
            "Your week.\n\n1 episode and 1 film, from 21 December to 27 December.\n\n== Monday 21 December ==\n\n- Tide: S01E02 · Ebb · 21:00 · HBO\n  The water goes.\n\n== Tuesday 22 December ==\n\n- Dune: Digital\n  Sand.\n"
        );
        assert!(page.html("Week", None).contains("Mon<br>"));
    }

    #[test]
    fn long_descriptions_end_at_a_word() {
        let long = "word ".repeat(100);
        let s = shorten(&long);
        assert!(s.ends_with("word…") && s.chars().count() <= ABOUT + 1);
        assert_eq!(shorten("Short."), "Short.");
    }
}
