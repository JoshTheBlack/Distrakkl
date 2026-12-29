//! Addresses of posters.
//!
//! Browsers fetch them through wsrv.nl, which makes them the right size and spares the services
//! they come from: Simkl asks for exactly this. When wsrv.nl isn't answering, pages point at TMDB
//! and Simkl directly until it is back. Trakt asks for its pictures never to be fetched directly,
//! so those are left out meanwhile.

use crate::{
    App,
    error::{Fail, Res},
    ids::now,
    net, pictures,
};
use distrakkl_store::{Stmt, vals};
use image::{ImageFormat, Rgba, RgbaImage, imageops};
use serde::Serialize;
use std::{
    io::Cursor,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, Ordering},
    },
    time::Duration,
};

const EVERY: i64 = 10 * 60;

/// Where a logo is kept, and whether it needs something dark behind it.
#[derive(Clone, Debug)]
pub struct Mark {
    pub path: String,
    pub light: bool,
}

#[derive(Clone, Debug, Serialize, utoipa::ToSchema)]
pub struct Logo {
    pub address: String,
    /// Whether it needs something dark behind it to be seen.
    pub light: bool,
}

/// Whether what can be seen of a picture is light on the whole.
fn light(p: &RgbaImage) -> bool {
    let seen = p.pixels().filter(|p| p[3] > 40);
    let (sum, n) = seen
        .fold((0.0, 0.0), |(sum, n), p| (sum + 0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2]), n + 1.0));
    n > 0.0 && sum / n > 150.0
}

/// A logo in the middle of a square with round corners, 128 dots wide.
fn tile(logo: &RgbaImage) -> Res<Vec<u8>> {
    const SIDE: u32 = 128;
    const ROOM: u32 = 100;
    const CORNER: f32 = 26.0;
    // Many logos come with empty space around them, which would make them tiny here.
    let seen = || logo.enumerate_pixels().filter(|p| p.2[3] > 8);
    let (left, right) = (seen().map(|p| p.0).min().unwrap_or(0), seen().map(|p| p.0).max().unwrap_or(0));
    let (top, bottom) = (seen().map(|p| p.1).min().unwrap_or(0), seen().map(|p| p.1).max().unwrap_or(0));
    let logo = imageops::crop_imm(logo, left, top, right - left + 1, bottom - top + 1).to_image();
    let by = (ROOM as f32 / logo.width().max(logo.height()) as f32).min(1.0);
    let (w, h) = (((logo.width() as f32 * by) as u32).max(1), ((logo.height() as f32 * by) as u32).max(1));
    let logo = imageops::resize(&logo, w, h, imageops::FilterType::Lanczos3);
    let back = if light(&logo) { [43, 45, 49] } else { [255, 255, 255] };
    let mut on = RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let beyond = |v: u32| (CORNER - v.min(SIDE - 1 - v) as f32 - 0.5).max(0.0);
        let cover = (CORNER + 0.5 - beyond(x).hypot(beyond(y))).clamp(0.0, 1.0);
        Rgba([back[0], back[1], back[2], (cover * 255.0) as u8])
    });
    imageops::overlay(&mut on, &logo, i64::from((SIDE - w) / 2), i64::from((SIDE - h) / 2));
    let mut out = Cursor::new(vec![]);
    on.write_to(&mut out, ImageFormat::Png).map_err(|e| Fail::new(500, "The picture couldn't be drawn.").detail(e))?;
    Ok(out.into_inner())
}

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

/// Any picture of TMDB's or a poster, cut to a size and in a form that every mail program can show.
fn mailed(picture: &str, (w, h): (u32, u32), proxy: bool) -> Option<String> {
    let rest = picture.strip_prefix("https://")?;
    if proxy {
        return Some(format!("https://wsrv.nl/?url={}&w={w}&h={h}&fit=cover&output=jpg&q=78", crate::auth::encode(rest)));
    }
    (rest.starts_with("image.tmdb.org/") || rest.starts_with("simkl.in/")).then(|| picture.to_string())
}

impl App {
    pub fn mail_picture(&self, picture: &str, size: (u32, u32)) -> Option<String> {
        mailed(picture, size, !self.proxy.down.load(Ordering::Relaxed))
    }

    pub fn poster(&self, poster: &str, width: u32) -> Option<String> {
        address(poster, width, !self.proxy.down.load(Ordering::Relaxed))
    }

    /// A network's logo, small enough for a card. Never made larger, and see-through where it is.
    pub fn logo(&self, m: &Mark) -> Option<Logo> {
        Some(Logo { address: self.logo_at(&m.path, 80, "webp")?, light: m.light })
    }

    /// Drawings of the kind that scales are only kept in one size, and wsrv.nl makes dots of them.
    pub fn logo_at(&self, path: &str, size: u32, form: &str) -> Option<String> {
        let clean = path.starts_with('/') && path.bytes().skip(1).all(|b| b.is_ascii_alphanumeric() || b == b'.');
        if !clean {
            return None;
        }
        let kept = if path.ends_with(".svg") { "original" } else { "w300" };
        Some(if self.proxy.down.load(Ordering::Relaxed) {
            format!("https://image.tmdb.org/t/p/{kept}{path}")
        } else {
            format!("https://wsrv.nl/?url=image.tmdb.org/t/p/{kept}{path}&w={size}&h={size}&we&output={form}")
        })
    }

    /// A picture from one of the few places pictures come from.
    pub async fn picture(&self, address: &str) -> Option<Vec<u8>> {
        let r = self.net.trusted().get(address).timeout(Duration::from_secs(10)).send().await.ok()?.error_for_status().ok()?;
        net::read(r, 2 << 20).await.ok()
    }

    /// A network's logo on a square, in the size Discord wants for an emoji, as a PNG.
    pub async fn emoji_picture(&self, network: &str) -> Res<Vec<u8>> {
        let logos = self.logos().await?;
        let address =
            logos.get(network).and_then(|m| self.logo_at(&m.path, 300, "png")).ok_or_else(|| Fail::missing("logo of that network"))?;
        let late = || Fail::new(502, "The logo couldn't be fetched. Try again in a minute.");
        let body = self.picture(&address).await.ok_or_else(late)?;
        tokio::task::spawn_blocking(move || tile(&pictures::read(&body)?.to_rgba8())).await.map_err(|_| late())?
    }

    /// Notes which logos are light, so that those are shown on something dark.
    pub async fn look_at_logos(&self) -> Res<String> {
        let rows = self.db.rows("SELECT network, path FROM logo WHERE light IS NULL ORDER BY network LIMIT 200", &[]).await?;
        if rows.is_empty() {
            return Ok("Nothing to do".into());
        }
        let mut done = 0;
        for r in &rows {
            let (network, path) = (r.text(0), r.text(1));
            let Some(body) = (match self.logo_at(path, 80, "png") {
                Some(address) => self.picture(&address).await,
                None => None,
            }) else {
                continue;
            };
            let light = pictures::read(&body).is_ok_and(|p| light(&p.to_rgba8()));
            let sql = "UPDATE logo SET light = ? WHERE network = ? AND path = ?";
            self.db.run(Stmt::new(sql, vals![light, network, path])).await?;
            done += 1;
        }
        self.logos.lock().unwrap_or_else(|e| e.into_inner()).0 = 0;
        Ok(format!("Looked at {done} of {} logos", rows.len()))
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
    fn an_emoji_is_square_and_can_be_seen() {
        for (ink, back) in [([250, 250, 250, 255], 43), ([10, 10, 60, 255], 255)] {
            let mut logo = RgbaImage::new(300, 90);
            imageops::overlay(&mut logo, &RgbaImage::from_pixel(200, 30, Rgba(ink)), 60, 30);
            let t = pictures::read(&tile(&logo).unwrap()).unwrap().to_rgba8();
            assert_eq!(t.dimensions(), (128, 128));
            assert_eq!((t[(0, 0)][3], t[(64, 20)][0], t[(64, 64)][0]), (0, back, ink[0]));
        }
        assert!(tile(&RgbaImage::new(1, 1)).is_ok());
    }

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
