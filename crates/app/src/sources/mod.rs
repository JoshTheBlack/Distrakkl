//! The services that information comes from. Each turns its own answers into `titles::Found`, and
//! nothing outside its file knows what those answers look like.

pub mod simkl;
pub mod tmdb;
pub mod trakt;

use crate::{
    App,
    error::{Fail, Res},
    ids::now,
};
use serde_json::Value;
use std::{sync::Mutex, time::Duration};
use tokio::time::Instant;

/// Spaces requests out evenly, so that a service's limit is never reached however much there is to do.
pub struct Pace {
    gap: Duration,
    next: Mutex<Option<Instant>>,
}

impl Pace {
    pub fn per_second(n: f64) -> Self {
        Self { gap: Duration::from_secs_f64(1.0 / n), next: Mutex::new(None) }
    }

    pub async fn turn(&self) {
        let at = {
            let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
            let at = next.unwrap_or_else(Instant::now).max(Instant::now());
            *next = Some(at + self.gap);
            at
        };
        tokio::time::sleep_until(at).await;
    }

    /// Everyone waits this long, because the service asked for it.
    fn hold(&self, wait: Duration) {
        let mut next = self.next.lock().unwrap_or_else(|e| e.into_inner());
        *next = Some(next.unwrap_or_else(Instant::now).max(Instant::now() + wait));
    }
}

pub struct Paces {
    pub tmdb: Pace,
    pub simkl: Pace,
    pub trakt: Pace,
}

impl Default for Paces {
    fn default() -> Self {
        // TMDB allows about 40 a second, Trakt 1,000 in five minutes, and Simkl asks for one at a time.
        Self { tmdb: Pace::per_second(30.0), simkl: Pace::per_second(2.0), trakt: Pace::per_second(3.0) }
    }
}

/// Sends a request, waiting and trying again when the service is busy or stumbles.
pub async fn ask(pace: &Pace, name: &str, make: impl Fn() -> reqwest::RequestBuilder) -> Res<reqwest::Response> {
    let trouble = |why: String| Fail::new(502, format!("{name} isn't answering properly. Try again later.")).detail(why);
    let mut last = String::new();
    for attempt in 0..4u32 {
        pace.turn().await;
        let wait = match make().send().await {
            Ok(r) if r.status().is_success() || r.status().is_redirection() || r.status() == 404 => return Ok(r),
            Ok(r) if r.status() == 401 || r.status() == 403 => {
                return Err(Fail::new(424, format!("{name} refused the app's key or your login."))
                    .detail(format!("{name} answered {}", r.status())));
            }
            Ok(r) if r.status() == 429 || r.status().is_server_error() => {
                last = format!("{name} answered {}", r.status());
                let asked = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok());
                let wait = Duration::from_secs(asked.unwrap_or(1 << attempt));
                if r.status() == 429 {
                    // A long wait means the allowance for the day is gone, and waiting here won't help.
                    if wait > Duration::from_secs(60) {
                        return Err(trouble(format!("{last}, and to come back in {}s", wait.as_secs())));
                    }
                    pace.hold(wait);
                }
                wait
            }
            Ok(r) => return Err(trouble(format!("{name} answered {}", r.status()))),
            Err(e) => {
                last = e.without_url().to_string();
                Duration::from_secs(1 << attempt)
            }
        };
        tokio::time::sleep(wait).await;
    }
    Err(trouble(last))
}

pub async fn json(r: reqwest::Response, name: &str) -> Res<Value> {
    r.json().await.map_err(|e| Fail::new(502, format!("{name}'s answer couldn't be read.")).detail(e.without_url()))
}

/// Text from a field, or nothing.
impl App {
    /// Tries each service that is set up.
    pub async fn test_sources(&self) -> Vec<(&'static str, Res<String>)> {
        let mut out = vec![];
        if self.setting("tmdb_api_key").is_some() {
            out.push(("TMDB", self.tmdb("configuration", &[]).await.map(|_| "The key works.".into())));
        }
        if self.setting("trakt_client_id").is_some() {
            out.push(("Trakt", self.trakt("genres/shows", &[], None).await.map(|_| "The client ID works.".into())));
        }
        let month = distrakkl_rules::day::month_of(now().div_euclid(86_400));
        out.push((
            "Simkl's calendar",
            self.simkl_file(month, "tv")
                .await
                .map(|f| if f.is_some() { "It answers." } else { "It answers, without a file for this month." }.into()),
        ));
        out
    }
}

pub fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// A number, whether it came as one or as text.
pub fn n(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str()?.trim().parse().ok())
}

pub fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

pub fn moment(v: &Value) -> Option<i64> {
    v.as_str()?.parse::<jiff::Timestamp>().ok().map(|t| t.as_second())
}
