//! Calendar feeds, in the format Google Calendar and others subscribe to (RFC 5545).

use crate::day;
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

/// Which episodes an entry is about: `S03E01`, `S03, episodes 1–10` or `S03, 2 episodes`.
pub fn numbers(season: i64, first: i64, last: i64, count: i64) -> String {
    if count <= 1 {
        format!("S{season:02}E{first:02}")
    } else if last - first == count - 1 {
        format!("S{season:02}, episodes {first}–{last}")
    } else {
        format!("S{season:02}, {count} episodes")
    }
}

/// How long to show an entry for. Episodes shown back to back fill the evening; a whole season
/// arriving at once doesn't fill ten hours.
pub fn minutes(each: Option<i64>, count: i64) -> i64 {
    (each.unwrap_or(30) * count.min(2)).clamp(5, 240)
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

    #[test]
    fn episodes_of_one_day_are_named_together() {
        assert_eq!(numbers(3, 1, 1, 1), "S03E01");
        assert_eq!(numbers(3, 1, 10, 10), "S03, episodes 1–10");
        assert_eq!(numbers(3, 1, 3, 2), "S03, 2 episodes");
        assert_eq!((minutes(Some(50), 1), minutes(Some(50), 10), minutes(None, 1)), (50, 100, 30));
    }

    #[test]
    fn timed_when_known_and_all_day_otherwise() {
        let e = [Entry { title: "Silo".into(), day: 20728, at: Some(1_790_989_200), minutes: 50, ..Entry::default() }];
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
