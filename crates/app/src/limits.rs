//! How often things may be asked for.

use crate::{
    App,
    error::{Fail, Res},
    ids::now,
};
use std::collections::HashMap;

/// How long an attempt counts.
const WINDOW: i64 = 15 * 60;
/// How many attempts one name gets in that time, and all names together.
const EACH: u32 = 6;
const ALL: u32 = 200;

/// Attempts at something that is allowed only now and then, by name.
#[derive(Default)]
pub struct Tries(HashMap<String, (i64, u32)>);

impl Tries {
    /// Counts an attempt. False when it's one too many, and then it isn't counted: otherwise a
    /// single name could use up what there is for everybody.
    fn take(&mut self, who: &str, now: i64) -> bool {
        self.0.retain(|_, (since, _)| now - *since < WINDOW);
        let who: String = who.chars().take(100).collect();
        let before = self.0.get(&who).map_or(0, |t| t.1);
        // Checked before anything is added, so that made-up names can't fill the memory.
        if before >= EACH || self.0.values().map(|t| t.1).sum::<u32>() >= ALL {
            return false;
        }
        self.0.entry(who).or_insert((now, 0)).1 += 1;
        true
    }
}

impl App {
    /// Counts an attempt at an old password.
    pub fn allow_guess(&self, handle: &str) -> Res<()> {
        let taken = self.guesses.lock().unwrap_or_else(|e| e.into_inner()).take(handle, now());
        if taken { Ok(()) } else { Err(Fail::new(429, "Too many attempts. Wait 15 minutes and try again.")) }
    }

    /// Counts an email someone has sent by hand, so that nobody can flood a mailbox from here.
    pub fn allow_mail(&self, person: i64) -> Res<()> {
        let taken = self.mailed.lock().unwrap_or_else(|e| e.into_inner()).take(&person.to_string(), now());
        if taken { Ok(()) } else { Err(Fail::new(429, "That's a lot of emails in a short time. Wait 15 minutes and try again.")) }
    }

    /// Counts a webhook someone tries out.
    pub fn allow_test(&self, person: i64) -> Res<()> {
        let taken = self.tested.lock().unwrap_or_else(|e| e.into_inner()).take(&person.to_string(), now());
        if taken { Ok(()) } else { Err(Fail::new(429, "That's a lot of tests in a short time. Wait 15 minutes and try again.")) }
    }

    /// Keeps a runaway script or a stolen session from slowing the app down for everyone.
    pub fn allow(&self, who: i64) -> Res<()> {
        let mut map = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        let minute = now() / 60;
        map.retain(|_, (m, _)| *m == minute);
        let n = &mut map.entry(who).or_insert((minute, 0)).1;
        *n += 1;
        if *n > 600 { Err(Fail::new(429, "Too many requests. Wait a minute and try again.")) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_name_cannot_use_up_the_attempts_of_all() {
        let mut t = Tries::default();
        let taken = (0..1_000).filter(|_| t.take("anna", 1_000)).count();
        assert_eq!(taken, EACH as usize);
        assert!(t.take("ben", 1_000));
        assert!(!t.take("anna", 1_000 + WINDOW - 1) && t.take("anna", 1_000 + WINDOW));
    }

    #[test]
    fn made_up_names_run_out() {
        let mut t = Tries::default();
        assert_eq!((0..1_000).filter(|n| t.take(&n.to_string(), 5)).count(), ALL as usize);
        assert!(t.0.len() <= ALL as usize);
    }
}
