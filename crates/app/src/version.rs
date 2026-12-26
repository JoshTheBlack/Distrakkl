//! Which build this is. The workflow that makes the image fills these in.

use serde::Serialize;

#[derive(Serialize)]
pub struct Version {
    pub build: &'static str,
    pub commit: &'static str,
    /// In UTC, such as 2026-12-26T15:55:00Z.
    pub built: &'static str,
}

const fn or(given: Option<&'static str>, otherwise: &'static str) -> &'static str {
    match given {
        Some(v) if !v.is_empty() => v,
        _ => otherwise,
    }
}

pub const VERSION: Version = Version {
    build: or(option_env!("DISTRAKKL_BUILD"), "dev"),
    commit: or(option_env!("DISTRAKKL_COMMIT"), "unknown"),
    built: or(option_env!("DISTRAKKL_BUILT"), "unknown"),
};

impl Version {
    /// Such as "Build 123 · abc1234 · 2026-12-26 15:55 UTC".
    pub fn words(&self) -> String {
        let commit = self.commit.get(..7).filter(|_| self.commit.len() == 40).unwrap_or(self.commit);
        let built = self.built.get(..16).map_or(self.built.to_string(), |t| format!("{} UTC", t.replace('T', " ")));
        format!("Build {} · {commit} · {built}", self.build)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_well_with_and_without_a_number() {
        let v = Version { build: "123", commit: "0123456789abcdef0123456789abcdef01234567", built: "2026-12-26T15:55:07Z" };
        assert_eq!(v.words(), "Build 123 · 0123456 · 2026-12-26 15:55 UTC");
        let dev = Version { build: or(Some(""), "dev"), commit: "unknown", built: "unknown" };
        assert_eq!(dev.words(), "Build dev · unknown · unknown");
    }
}
