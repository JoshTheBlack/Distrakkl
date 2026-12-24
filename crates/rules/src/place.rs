//! "Help me rank": finding a title's place by halving what is left.
//!
//! Nothing is remembered on the server. The range still in question is the whole state, so it can
//! travel in a form or an API call, and going back is just asking with the previous range.

use serde::{Deserialize, Serialize};

/// The new title belongs somewhere from `low` to `high`, counting places from the best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Range {
    pub low: usize,
    pub high: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Better,
    Worse,
    /// Too close to call: put it directly after the title it was compared with.
    Same,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Compare with the title in this place.
    Ask(usize),
    /// It goes in before whatever is in this place now.
    Done(usize),
}

impl Range {
    pub fn all(ranked: usize) -> Self {
        Self { low: 0, high: ranked }
    }

    /// Keeps a range that came from outside within a list of `ranked` titles.
    pub fn within(self, ranked: usize) -> Self {
        let high = self.high.min(ranked);
        Self { low: self.low.min(high), high }
    }

    pub fn step(self) -> Step {
        if self.low >= self.high { Step::Done(self.low) } else { Step::Ask(self.low + (self.high - self.low) / 2) }
    }

    pub fn after(self, answer: Answer) -> Self {
        let Step::Ask(mid) = self.step() else { return self };
        match answer {
            Answer::Better => Self { low: self.low, high: mid },
            Answer::Worse => Self { low: mid + 1, high: self.high },
            Answer::Same => Self { low: mid + 1, high: mid + 1 },
        }
    }

    /// The most questions still to come.
    pub fn questions_left(self) -> u32 {
        usize::BITS - (self.high - self.low.min(self.high)).leading_zeros()
    }
}

/// The most questions it takes to put all of `of` titles in order, when `sorted` of them are.
pub fn questions_to_sort(sorted: usize, of: usize) -> u32 {
    (sorted..of).map(|n| Range::all(n).questions_left()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn putting_all_in_order_counts_every_title() {
        assert_eq!([(1, 1), (1, 2), (1, 4), (3, 4), (1, 50)].map(|(n, of)| questions_to_sort(n, of)), [0, 1, 5, 2, 237]);
        assert_eq!(questions_to_sort(5, 3), 0);
    }

    #[test]
    fn every_title_finds_its_own_place() {
        for size in [0usize, 1, 2, 3, 10, 100, 2000] {
            for place in (0..=size).step_by((size / 37).max(1)) {
                let (mut r, mut asked) = (Range::all(size), 0);
                let most = r.questions_left();
                while let Step::Ask(mid) = r.step() {
                    r = r.after(if place <= mid { Answer::Better } else { Answer::Worse });
                    asked += 1;
                }
                assert_eq!(r.step(), Step::Done(place), "place {place} of {size}");
                assert!(asked <= most, "{asked} questions for {size}, expected at most {most}");
            }
        }
        assert_eq!([100, 500, 2000].map(|n| Range::all(n).questions_left()), [7, 9, 11]);
    }

    #[test]
    fn too_close_to_call_puts_it_next_to_the_other() {
        assert_eq!(Range::all(9).after(Answer::Same).step(), Step::Done(5));
    }

    #[test]
    fn a_made_up_range_cannot_point_outside_the_list() {
        assert_eq!(Range { low: 50, high: 900 }.within(10).step(), Step::Done(10));
        assert_eq!(Range { low: 7, high: 3 }.within(10).step(), Step::Done(3));
    }
}
