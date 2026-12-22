//! Draws a ranking as one picture, to post where a page can't go.

use crate::{
    App,
    auth::User,
    error::{Fail, Res},
    pictures,
    ranker::{List, colour_of},
};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use image::{
    ImageFormat, Rgb, RgbImage,
    imageops::{self, FilterType},
};
use std::{collections::HashMap, io::Cursor, sync::LazyLock, time::Duration};
use tokio::task::JoinSet;

const WIDTH: u32 = 1_400;
const HEAD: u32 = 96;
const LABEL: u32 = 150;
const GAP: u32 = 6;
const BACK: Rgb<u8> = Rgb([10, 12, 16]);
const ROW: Rgb<u8> = Rgb([21, 25, 35]);
const TEXT: Rgb<u8> = Rgb([238, 240, 244]);
const DIM: Rgb<u8> = Rgb([164, 172, 187]);

static FONT: LazyLock<FontRef<'static>> =
    LazyLock::new(|| FontRef::try_from_slice(include_bytes!("../assets/inter-bold.ttf")).expect("the font is part of the program"));

fn width(text: &str, size: f32) -> f32 {
    let f = FONT.as_scaled(PxScale::from(size));
    text.chars().map(|c| f.h_advance(f.glyph_id(c))).sum()
}

/// Writes one line with its top at `y`, cut short where it would be wider than `most`.
fn write(on: &mut RgbImage, text: &str, (x, y): (f32, f32), size: f32, colour: Rgb<u8>, most: f32) {
    let f = FONT.as_scaled(PxScale::from(size));
    let mut text = text.to_string();
    if width(&text, size) > most {
        while !text.is_empty() && width(&text, size) + width("…", size) > most {
            text.pop();
        }
        text.push('…');
    }
    let mut at = x;
    for c in text.chars() {
        let id = f.glyph_id(c);
        if let Some(o) = f.outline_glyph(id.with_scale_and_position(size, point(at, y + f.ascent()))) {
            let b = o.px_bounds();
            o.draw(|gx, gy, cover| {
                let (px, py) = (b.min.x + gx as f32, b.min.y + gy as f32);
                if px >= 0.0 && py >= 0.0 && (px as u32) < on.width() && (py as u32) < on.height() {
                    let p = on.get_pixel_mut(px as u32, py as u32);
                    for n in 0..3 {
                        p[n] = (f32::from(p[n]) * (1.0 - cover) + f32::from(colour[n]) * cover) as u8;
                    }
                }
            });
        }
        at += f.h_advance(id);
    }
}

fn fill(on: &mut RgbImage, (x, y, w, h): (u32, u32, u32, u32), colour: Rgb<u8>) {
    for py in y..(y + h).min(on.height()) {
        for px in x..(x + w).min(on.width()) {
            on.put_pixel(px, py, colour);
        }
    }
}

/// Smaller posters for longer rankings, so the picture stays within what sites accept.
fn poster_size(ranked: usize) -> u32 {
    match ranked {
        0..=60 => 98,
        61..=200 => 72,
        201..=600 => 48,
        _ => 34,
    }
}

fn draw(l: &List, heading: &str, by: &str, face: Option<RgbImage>, posters: &HashMap<String, RgbImage>, w: u32) -> Res<Vec<u8>> {
    let h = w * 3 / 2;
    let per_row = ((WIDTH - LABEL - GAP) / (w + GAP)) as usize;
    let tall = |n: usize| (n.div_ceil(per_row).max(1) as u32) * (h + GAP) + GAP;
    let height = HEAD + l.tiers.iter().map(|t| tall(t.items.len()) + GAP).sum::<u32>() + 34;
    let mut on = RgbImage::from_pixel(WIDTH, height, BACK);
    let mut left = 20;
    if let Some(f) = face {
        imageops::replace(&mut on, &f, 20, 16);
        left = 100;
    }
    write(&mut on, heading, (left as f32, 16.0), 36.0, TEXT, (WIDTH - left - 20) as f32);
    write(&mut on, by, (left as f32, 58.0), 20.0, DIM, (WIDTH - left - 20) as f32);
    let mut y = HEAD;
    for t in &l.tiers {
        let high = tall(t.items.len());
        fill(&mut on, (LABEL, y, WIDTH - LABEL, high), ROW);
        let (r, g, b) = colour_of(&t.colour);
        fill(&mut on, (0, y, LABEL, high), Rgb([r, g, b]));
        let size = if width(&t.name, 34.0) <= (LABEL - 16) as f32 { 34.0 } else { 18.0 };
        let wide = width(&t.name, size).min((LABEL - 16) as f32);
        let ink = if dark(r, g, b) { TEXT } else { Rgb([16, 18, 22]) };
        write(&mut on, &t.name, ((LABEL as f32 - wide) / 2.0, y as f32 + (high as f32 - size) / 2.0), size, ink, (LABEL - 16) as f32);
        for (n, i) in t.items.iter().enumerate() {
            let (x, top) = (LABEL + GAP + (n % per_row) as u32 * (w + GAP), y + GAP + (n / per_row) as u32 * (h + GAP));
            match posters.get(&i.poster) {
                Some(p) => imageops::replace(&mut on, p, i64::from(x), i64::from(top)),
                None => {
                    fill(&mut on, (x, top, w, h), Rgb([38, 45, 61]));
                    let size = (w as f32 / 6.0).max(9.0);
                    for (n, word) in i.name.split_whitespace().take(5).enumerate() {
                        write(&mut on, word, (x as f32 + 3.0, top as f32 + 4.0 + n as f32 * (size + 2.0)), size, DIM, w as f32 - 6.0);
                    }
                }
            }
            // One season of a show looks like any other without its number.
            if i.season > 0 && w >= 48 {
                fill(&mut on, (x, top + h - 18, 30, 18), Rgb([16, 18, 22]));
                write(&mut on, &format!("S{:02}", i.season), (x as f32 + 3.0, (top + h - 17) as f32), 14.0, TEXT, 30.0);
            }
        }
        y += high + GAP;
    }
    write(&mut on, "Made with Distrakkl", (20.0, y as f32 + 6.0), 15.0, DIM, 400.0);
    let mut out = Cursor::new(vec![]);
    on.write_to(&mut out, ImageFormat::Jpeg).map_err(|e| Fail::new(500, "The picture couldn't be drawn.").detail(e))?;
    Ok(out.into_inner())
}

/// Whether light words read better on a colour than dark ones.
pub fn dark(r: u8, g: u8, b: u8) -> bool {
    u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 < 110_000
}

impl App {
    /// The ranking as a JPEG.
    pub async fn draw_list(&self, u: &User, board: &str, l: &List) -> Res<Vec<u8>> {
        // Each one takes a good deal of memory for a moment, so they're made one after another.
        let _turn = self.drawing.lock().await;
        let ranked = l.ranked();
        let w = poster_size(ranked.len());
        let mut wanted: Vec<(String, String)> =
            ranked.iter().filter_map(|i| Some((i.poster.clone(), self.poster(&i.poster, w)?))).collect();
        wanted.sort_unstable();
        wanted.dedup();
        let (mut posters, mut running) = (HashMap::new(), JoinSet::new());
        let mut wanted = wanted.into_iter();
        loop {
            while running.len() < 16
                && let Some((name, address)) = wanted.next()
            {
                let get = self.net.trusted().get(address).timeout(Duration::from_secs(10)).send();
                running.spawn(async move {
                    let mut r = get.await.ok()?.error_for_status().ok()?;
                    let mut body = vec![];
                    while let Some(part) = r.chunk().await.ok()? {
                        body.extend_from_slice(&part);
                        if body.len() > 2 << 20 {
                            return None;
                        }
                    }
                    let p = tokio::task::spawn_blocking(move || {
                        pictures::read(&body).ok().map(|i| i.resize_to_fill(w, w * 3 / 2, FilterType::Triangle).to_rgb8())
                    });
                    Some((name, p.await.ok()??))
                });
            }
            let Some(done) = running.join_next().await else { break };
            // One that didn't arrive is drawn as its name.
            posters.extend(done.ok().flatten());
        }
        let face = match &u.picture {
            Some(p) => self
                .files
                .get(p)
                .await?
                .and_then(|b| pictures::read(&b).ok())
                .map(|i| i.resize_to_fill(64, 64, FilterType::Triangle).to_rgb8()),
            None => None,
        };
        let heading = if board == l.name { board.to_string() } else { format!("{board}: {}", l.name) };
        let (l, by) = (l.clone(), format!("Ranked by {}", u.name));
        let drawn = tokio::task::spawn_blocking(move || draw(&l, &heading, &by, face, &posters, w)).await;
        drawn.map_err(|e| Fail::new(500, "The picture couldn't be drawn.").detail(e))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ranker::{Rules, Tier};

    #[test]
    fn a_ranking_is_drawn_whatever_its_names_are() {
        let tier = |name: &str| Tier { id: 1, name: name.into(), colour: "#ff7f7f".into(), items: vec![] };
        let l = List {
            id: 1,
            name: "All".into(),
            rules: Rules::default(),
            tiers: vec![tier("S"), tier("A name far too long to fit in the room there is for it"), tier("最高 🎉")],
        };
        let i = pictures::read(&draw(&l, "Mine", "Ranked by Jo", None, &HashMap::new(), 98).unwrap()).unwrap();
        assert_eq!(i.width(), WIDTH);
        assert!(i.height() > 3 * 150);
    }
}
