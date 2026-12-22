//! Numbers for new rows.
//!
//! The app makes its own, rather than letting the database count, so that rows which refer to
//! each other can be written in one batch. Later numbers are larger, and all of them stay below
//! 2^53, the most a JSON number can hold exactly.

use std::sync::atomic::{AtomicI64, Ordering};

static LAST: AtomicI64 = AtomicI64::new(0);

pub fn next() -> i64 {
    // Milliseconds since 2025, with room for 2,048 a millisecond. That lasts until 2164.
    let now = (jiff::Timestamp::now().as_millisecond() - 1_735_689_600_000).max(1) << 11;
    let step = |last: i64| Some(now.max(last + 1));
    LAST.fetch_update(Ordering::Relaxed, Ordering::Relaxed, step).map_or(now, |last| now.max(last + 1))
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_are_never_repeated_and_fit_in_json() {
        let all: Vec<i64> = (0..50_000).map(|_| super::next()).collect();
        assert!(all.windows(2).all(|w| w[0] < w[1]));
        assert!(all[49_999] < 1 << 53);
    }
}
