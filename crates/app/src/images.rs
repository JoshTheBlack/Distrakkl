//! Addresses of posters.
//!
//! Browsers fetch them through wsrv.nl, which makes them the right size and spares the services
//! they come from: Simkl asks for exactly this. When wsrv.nl isn't answering, pages point at TMDB
//! and Simkl directly until it is back. Trakt asks for its pictures never to be fetched directly,
//! so those are left out meanwhile.

use crate::{App, ids::now};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

const EVERY: i64 = 10 * 60;

pub struct Proxy {
    down: AtomicBool,
    checked: AtomicI64,
}

impl Default for Proxy {
    fn default() -> Self {
        Self { down: AtomicBool::new(false), checked: AtomicI64::new(0) }
    }
}

/// Where a poster can be fetched from, at about `width` pixels. None when there isn't a usable one.
fn address(poster: &str, width: u32, proxy: bool) -> Option<String> {
    let rest = poster.strip_prefix("https://")?;
    if proxy {
        let w = crate::auth::encode(rest);
        // Never made larger than it is, and sent in the smallest form.
        return Some(format!("https://wsrv.nl/?url={w}&w={width}&h={}&fit=cover&we&output=webp", width * 3 / 2));
    }
    if let Some(file) = rest.strip_prefix("image.tmdb.org/t/p/w500/") {
        let size = if width <= 185 { "w185" } else { "w342" };
        return Some(format!("https://image.tmdb.org/t/p/{size}/{file}"));
    }
    rest.starts_with("simkl.in/").then(|| poster.to_string())
}

impl App {
    pub fn poster(&self, poster: &str, width: u32) -> Option<String> {
        address(poster, width, !self.proxy.down.load(Ordering::Relaxed))
    }

    /// A network's logo, small enough for a card. Never made larger, and see-through where it is.
    pub fn logo(&self, path: &str) -> Option<String> {
        let clean = path.starts_with('/') && path.bytes().skip(1).all(|b| b.is_ascii_alphanumeric() || b == b'.');
        if !clean {
            return None;
        }
        Some(if self.proxy.down.load(Ordering::Relaxed) {
            format!("https://image.tmdb.org/t/p/w92{path}")
        } else {
            format!("https://wsrv.nl/?url=image.tmdb.org/t/p/w185{path}&w=80&h=32&we&output=webp")
        })
    }

    /// A network's logo in the size Discord wants for an emoji of your own.
    pub fn emoji_picture(&self, path: &str) -> Option<String> {
        self.logo(path)?;
        Some(if self.proxy.down.load(Ordering::Relaxed) {
            format!("https://image.tmdb.org/t/p/w185{path}")
        } else {
            format!("https://wsrv.nl/?url=image.tmdb.org/t/p/w185{path}&w=128&h=128&fit=contain&output=png")
        })
    }

    /// Called as pages are made. Looks at most every ten minutes, and never keeps a page waiting.
    pub fn watch_proxy(self: &Arc<Self>) {
        let last = self.proxy.checked.load(Ordering::Relaxed);
        let due = now() - last > EVERY && self.proxy.checked.compare_exchange(last, now(), Ordering::Relaxed, Ordering::Relaxed).is_ok();
        if !due {
            return;
        }
        let app = self.clone();
        tokio::spawn(async move {
            let r = app
                .net
                .trusted()
                .get("https://wsrv.nl/?url=image.tmdb.org/t/p/w92/wwemzKWzjKYJFfCeiB57q3r4Bcm.png&w=16")
                .timeout(Duration::from_secs(5))
                .send()
                .await;
            // An answer about the picture itself still means the service is there.
            let down = !r.is_ok_and(|r| !r.status().is_server_error() && r.status() != 429);
            if app.proxy.down.swap(down, Ordering::Relaxed) != down {
                tracing::warn!("wsrv.nl {}", if down { "isn't answering; using direct picture addresses" } else { "is back" });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posters_come_through_the_proxy_or_from_those_who_allow_it() {
        let t = "https://image.tmdb.org/t/p/w500/a.jpg";
        assert_eq!(
            address(t, 168, true).unwrap(),
            "https://wsrv.nl/?url=image.tmdb.org%2Ft%2Fp%2Fw500%2Fa.jpg&w=168&h=252&fit=cover&we&output=webp"
        );
        assert_eq!(address(t, 168, false).unwrap(), "https://image.tmdb.org/t/p/w185/a.jpg");
        assert!(address("https://simkl.in/posters/1_m.jpg", 168, false).is_some());
        assert_eq!(address("https://media.trakt.tv/x.jpg", 168, false), None);
        assert_eq!(address("", 168, true), None);
    }
}
