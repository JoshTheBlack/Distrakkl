//! Where a season stands: how it is released, and which part of a month's posts it belongs to.

use serde::{Deserialize, Serialize};

/// The facts about a season that decide everything else.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub episodes: i64,
    /// The day of the first episode, where one is known.
    pub first: Option<i64>,
    /// The day of the last episode. Unknown while any of the season is still to be scheduled.
    pub last: Option<i64>,
    /// The weekday most of the episodes air on, counted from Sunday.
    pub weekday: Option<usize>,
}

impl Shape {
    /// From the days known so far. `episodes` is how many the season is said to have, which can be
    /// more than have a date.
    pub fn of(days: &[i64], episodes: i64) -> Self {
        let whole = days.len() as i64 >= episodes;
        let mut on = [0; 7];
        days.iter().for_each(|&d| on[crate::day::weekday(d)] += 1);
        let first = days.iter().min().copied();
        // On a tie, the weekday it started on.
        let weekday = first.map(|f| (0..7).map(|i| (crate::day::weekday(f) + i) % 7).rev().max_by_key(|&d| on[d]).unwrap_or(0));
        Self { episodes: episodes.max(days.len() as i64), first, last: days.iter().max().copied().filter(|_| whole), weekday }
    }

    /// Everything arrives on one day, so there is nothing to keep up with.
    pub fn binge(&self) -> bool {
        self.first.is_some() && self.first == self.last
    }

    /// `b` for a binge, or the weekday it airs on.
    pub fn rhythm(&self) -> Option<&'static str> {
        if self.binge() { Some("b") } else { self.weekday.map(|d| crate::day::WEEKDAYS[d]) }
    }

    pub fn started(&self, today: i64) -> bool {
        self.first.is_some_and(|d| d <= today)
    }

    pub fn ended(&self, today: i64) -> bool {
        self.last.is_some_and(|d| d <= today)
    }
}

/// The parts of a month. The names are what is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    New,
    Returning,
    Cleanup,
    Keepup,
    Completed,
    Abandoned,
    Movies,
    ToWatch,
}

impl Part {
    pub fn name(self) -> &'static str {
        match self {
            Part::New => "new",
            Part::Returning => "returning",
            Part::Cleanup => "cleanup",
            Part::Keepup => "keepup",
            Part::Completed => "completed",
            Part::Abandoned => "abandoned",
            Part::Movies => "movies",
            Part::ToWatch => "towatch",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Part::New => "New Shows",
            Part::Returning => "Returning",
            Part::Cleanup => "Cleanup",
            Part::Keepup => "Keepup",
            Part::Completed => "Completed",
            Part::Abandoned => "Abandoned",
            Part::Movies => "Movies",
            Part::ToWatch => "Intend to watch",
        }
    }
}

/// Which part a premiere is announced under.
pub fn premiere(season: i64) -> Part {
    if season <= 1 { Part::New } else { Part::Returning }
}

/// Where a season someone follows stands today, unless they gave it up.
///
/// A season whose length isn't known is never counted as finished: that would complete every show
/// a service was briefly unable to describe.
pub fn standing(season: i64, s: &Shape, watched: i64, today: i64) -> Part {
    if s.episodes > 0 && watched >= s.episodes {
        Part::Completed
    } else if !s.started(today) && (s.first.is_some() || watched == 0) {
        premiere(season)
    } else if s.binge() || s.ended(today) {
        Part::Cleanup
    } else {
        Part::Keepup
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weekly_season_moves_through_its_life() {
        let weekly = Shape::of(&[100, 107, 114], 3);
        assert_eq!(weekly.rhythm(), Some(crate::day::WEEKDAYS[crate::day::weekday(100)]));
        let at = |today, watched| standing(2, &weekly, watched, today);
        assert_eq!(at(99, 0), Part::Returning);
        assert_eq!(at(100, 0), Part::Keepup);
        assert_eq!(at(113, 2), Part::Keepup);
        assert_eq!(at(114, 2), Part::Cleanup, "nothing more will air once the finale's day comes");
        assert_eq!(at(115, 3), Part::Completed);
        assert_eq!(standing(1, &weekly, 0, 99), Part::New);
    }

    #[test]
    fn a_binge_is_a_pile_from_the_day_it_lands() {
        let binge = Shape::of(&[100; 8], 8);
        assert_eq!(binge.rhythm(), Some("b"));
        assert_eq!(standing(1, &binge, 3, 100), Part::Cleanup);
    }

    #[test]
    fn an_unscheduled_end_is_unknown_and_not_over() {
        let partly = Shape::of(&[100, 107], 10);
        assert_eq!((partly.last, partly.episodes), (None, 10));
        assert_eq!(standing(1, &partly, 2, 500), Part::Keepup);
    }

    #[test]
    fn nothing_known_is_never_finished() {
        assert_eq!(standing(1, &Shape::default(), 4, 500), Part::Keepup);
        assert_eq!(standing(1, &Shape::default(), 0, 500), Part::New);
    }

    #[test]
    fn the_weekday_is_the_usual_one() {
        // A two-part opener on a Sunday, then Tuesdays.
        let sunday = 3;
        let s = Shape::of(&[sunday, sunday + 2, sunday + 9, sunday + 16], 4);
        assert_eq!(s.rhythm(), Some("Tue"));
        assert_eq!(Shape::of(&[sunday, sunday + 2], 8).rhythm(), Some("Sun"), "a tie goes to the first");
    }
}
