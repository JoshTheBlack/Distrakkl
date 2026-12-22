//! Calendar feeds, in the format Google Calendar and others subscribe to (RFC 5545).

use crate::{day, text::sort_key};
use jiff::Timestamp;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// Stays the same when the entry changes, so that a calendar updates it instead of adding another.
    pub key: String,
    pub title: String,
    /// The day it airs, used when the moment isn't known or an all-day entry is wanted.
    pub day: i64,
    pub at: Option<i64>,
    pub minutes: i64,
    pub notes: String,
    pub link: String,
}

pub struct Episode {
    pub title_id: i64,
    pub title: String,
    pub season: i64,
    pub number: i64,
    pub name: String,
    pub day: i64,
    pub at: Option<i64>,
    pub minutes: Option<i64>,
    pub network: String,
}

/// One entry for each show and season on each day, so that a whole season landing at once is one
/// entry and not ten.
pub fn entries(mut episodes: Vec<Episode>, link: &dyn Fn(i64) -> String) -> Vec<Entry> {
    episodes.sort_by_cached_key(|e| (e.day, sort_key(&e.title), e.title_id, e.season, e.number));
    episodes
        .chunk_by(|a, b| (a.day, a.title_id, a.season) == (b.day, b.title_id, b.season))
        .map(|group| {
            let (first, last) = (&group[0], &group[group.len() - 1]);
            let numbers = if group.len() == 1 {
                format!("S{:02}E{:02}", first.season, first.number)
            } else if last.number - first.number == group.len() as i64 - 1 {
                format!("S{:02}, episodes {}–{}", first.season, first.number, last.number)
            } else {
                format!("S{:02}, {} episodes", first.season, group.len())
            };
            let name = if group.len() == 1 { first.name.trim() } else { "" };
            let notes = [first.network.trim(), name].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            Entry {
                key: format!("{}-{}-{}", first.title_id, first.season, first.number),
                title: format!("{} {numbers}", first.title),
                day: first.day,
                at: group.iter().filter_map(|e| e.at).min(),
                // Episodes shown back to back fill the evening; a whole season doesn't fill ten hours.
                minutes: (first.minutes.unwrap_or(30) * (group.len() as i64).min(2)).clamp(5, 240),
                notes,
                link: link(first.title_id),
            }
        })
        .collect()
}

/// `now` stamps the file. `host` makes the entries' names unique in the world.
pub fn write(name: &str, host: &str, entries: &[Entry], all_day: bool, now: i64) -> String {
    let mut out = String::with_capacity(400 + entries.len() * 300);
    let mut line = |s: String| fold(&mut out, &s);
    line("BEGIN:VCALENDAR".into());
    line("VERSION:2.0".into());
    line("PRODID:-//Distrakkl//Calendar//EN".into());
    line("CALSCALE:GREGORIAN".into());
    line("METHOD:PUBLISH".into());
    line(format!("X-WR-CALNAME:{}", escape(name)));
    // A request, not a promise: each calendar decides for itself how often to look.
    line("REFRESH-INTERVAL;VALUE=DURATION:PT6H".into());
    line("X-PUBLISHED-TTL:PT6H".into());
    for e in entries {
        line("BEGIN:VEVENT".into());
        line(format!("UID:{}@{host}", escape(&e.key)));
        line(format!("DTSTAMP:{}", moment(now)));
        match e.at.filter(|_| !all_day) {
            Some(at) => {
                line(format!("DTSTART:{}", moment(at)));
                line(format!("DTEND:{}", moment(at + e.minutes * 60)));
            }
            None => {
                line(format!("DTSTART;VALUE=DATE:{}", date(e.day)));
                line(format!("DTEND;VALUE=DATE:{}", date(e.day + 1)));
            }
        }
        // Watching television shouldn't make someone look busy.
        line("TRANSP:TRANSPARENT".into());
        line(format!("SUMMARY:{}", escape(&e.title)));
        if !e.notes.is_empty() {
            line(format!("DESCRIPTION:{}", escape(&e.notes)));
        }
        if !e.link.is_empty() {
            line(format!("URL:{}", e.link.replace(char::is_control, "")));
        }
        line("END:VEVENT".into());
    }
    line("END:VCALENDAR".into());
    out
}

fn date(d: i64) -> String {
    day::date(d).to_string().replace('-', "")
}

fn moment(at: i64) -> String {
    let t = Timestamp::from_second(at).unwrap_or_default().to_string();
    t.replace(['-', ':'], "")
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | ';' | ',' => out.extend(['\\', c]),
            '\n' => out += "\\n",
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Lines are at most 75 bytes; a longer one carries on after a line break and a space.
fn fold(out: &mut String, s: &str) {
    let mut used = 0;
    for c in s.chars() {
        if used + c.len_utf8() > 75 {
            *out += "\r\n ";
            used = 1;
        }
        out.push(c);
        used += c.len_utf8();
    }
    *out += "\r\n";
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(number: i64, on: i64, at: Option<i64>) -> Episode {
        Episode {
            title_id: 7,
            title: "Silo".into(),
            season: 3,
            number,
            name: "Name".into(),
            day: on,
            at,
            minutes: Some(50),
            network: "Apple TV".into(),
        }
    }

    #[test]
    fn a_season_on_one_day_is_one_entry() {
        let e = entries((1..=10).map(|n| ep(n, 100, None)).collect(), &|id| format!("https://x/{id}"));
        assert_eq!(e.len(), 1);
        assert_eq!((e[0].title.as_str(), e[0].link.as_str()), ("Silo S03, episodes 1–10", "https://x/7"));
        let e = entries(vec![ep(2, 107, None), ep(1, 100, None)], &|_| String::new());
        assert_eq!(e.iter().map(|e| e.title.as_str()).collect::<Vec<_>>(), ["Silo S03E01", "Silo S03E02"]);
        assert_eq!(entries(vec![ep(1, 100, None), ep(3, 100, None)], &|_| String::new())[0].title, "Silo S03, 2 episodes");
    }

    #[test]
    fn timed_when_known_and_all_day_otherwise() {
        let e = entries(vec![ep(1, 20728, Some(1_790_989_200))], &|_| String::new());
        let timed = write("Mine", "x.example", &e, false, 0);
        assert!(timed.contains("DTSTART:20261003T010000Z\r\nDTEND:20261003T015000Z\r\n"), "{timed}");
        assert!(timed.contains("DTSTAMP:19700101T000000Z"));
        let day = write("Mine", "x.example", &e, true, 0);
        assert!(day.contains("DTSTART;VALUE=DATE:20261002\r\nDTEND;VALUE=DATE:20261003\r\n"), "{day}");
    }

    #[test]
    fn text_cannot_add_lines_of_its_own() {
        let e = Entry { title: "A, B; \\ C\r\nBEGIN:VEVENT".into(), link: "https://x\r\nX:1".into(), ..Entry::default() };
        let out = write("n", "h", &[e], true, 0);
        assert!(out.contains("SUMMARY:A\\, B\\; \\\\ C\\nBEGIN:VEVENT\r\n"), "{out}");
        assert_eq!(out.matches("\r\nBEGIN:VEVENT").count(), 1);
        assert!(!out.contains("\r\nX:1"));
    }

    #[test]
    fn long_lines_are_folded_between_characters() {
        let e = Entry { title: "é🎬".repeat(40), ..Entry::default() };
        let out = write("n", "h", std::slice::from_ref(&e), true, 0);
        assert!(out.split("\r\n").all(|l| l.len() <= 75));
        assert!(out.replace("\r\n ", "").contains(&format!("SUMMARY:{}", e.title)));
    }
}
