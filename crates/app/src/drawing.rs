//! Pictures: a ranking, to post where a page can't go, and what other sites show of a shared page.

use crate::{
    App,
    auth::User,
    calendar::{Card, Kind},
    error::{Fail, Res},
    pictures,
    ranker::{Board, Item, List, colour_of},
    shares::{self, Shared},
};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use distrakkl_rules::day;
use image::{
    Rgb, RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};
use serde::Deserialize;
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, LazyLock, Mutex as SyncMutex},
    time::Duration,
};
use tokio::task::JoinSet;
use utoipa::IntoParams;

const HEAD: u32 = 96;
const LABEL: u32 = 150;
const GAP: u32 = 6;
const BACK: Rgb<u8> = Rgb([10, 12, 16]);
const ROW: Rgb<u8> = Rgb([21, 25, 35]);
const TEXT: Rgb<u8> = Rgb([238, 240, 244]);
const GOLD: Rgb<u8> = Rgb([232, 181, 69]);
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

/// A poster, or the name in its place.
fn poster(on: &mut RgbImage, picture: Option<&RgbImage>, name: &str, (x, y, w, h): (u32, u32, u32, u32)) {
    if let Some(p) = picture {
        return imageops::replace(on, p, i64::from(x), i64::from(y));
    }
    fill(on, (x, y, w, h), Rgb([38, 45, 61]));
    let size = (w as f32 / 6.0).max(9.0);
    for (n, word) in name.split_whitespace().take(5).enumerate() {
        write(on, word, (x as f32 + 3.0, y as f32 + 4.0 + n as f32 * (size + 2.0)), size, DIM, w as f32 - 6.0);
    }
}

fn jpeg(i: &RgbImage) -> Res<Vec<u8>> {
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, 82).encode_image(i).map_err(undrawn)?;
    Ok(out)
}

fn undrawn(e: impl std::fmt::Display) -> Fail {
    Fail::new(500, "The picture couldn't be drawn.").detail(e)
}

/// How someone wants the picture of a ranking.
#[derive(Clone, Debug, Default, Deserialize, IntoParams)]
#[serde(default)]
pub struct Look {
    /// The heading. The board's name when left out.
    pub title: String,
    /// `no` leaves out whose ranking it is.
    pub by: String,
    /// Only this many, from the best.
    pub top: Option<usize>,
    /// Posters side by side. As many as suit the length when left out.
    pub columns: Option<u32>,
    /// `all` for every list of the board.
    pub scope: String,
    /// Only this tier.
    pub tier: Option<i64>,
    /// small, large, or neither for in between.
    pub size: String,
    /// `png` for a sharper and much larger file.
    pub format: String,
    /// `yes` to write each name under its poster.
    pub names: String,
    /// `yes` to put the best three on a podium.
    pub podium: String,
}

impl Look {
    fn width(&self) -> u32 {
        match self.size.as_str() {
            "small" => 1_000,
            "large" => 2_000,
            _ => 1_400,
        }
    }

    pub fn kind(&self) -> (&'static str, &'static str) {
        if self.format == "png" { ("image/png", "png") } else { ("image/jpeg", "jpg") }
    }

    /// The lists as they will be drawn. Tiers left with nothing by this choice go too.
    fn pick(&self, b: &Board, list: i64) -> Res<Vec<List>> {
        let mut lists: Vec<List> = match (self.tier, self.scope.as_str()) {
            (Some(t), _) => b.lists.iter().filter(|l| l.tiers.iter().any(|x| x.id == t)).cloned().collect(),
            (None, "all") => b.lists.clone(),
            _ => b.list(list).cloned().into_iter().collect(),
        };
        if let Some(t) = self.tier {
            lists.iter_mut().for_each(|l| l.tiers.retain(|x| x.id == t));
        }
        if let Some(n) = self.top {
            for l in &mut lists {
                let mut left = n;
                for t in &mut l.tiers {
                    t.items.truncate(left);
                    left -= t.items.len();
                }
                l.tiers.retain(|t| !t.items.is_empty());
            }
        }
        if lists.is_empty() { Err(Fail::missing("list")) } else { Ok(lists) }
    }

    /// How wide a poster is: smaller for longer rankings, so the picture stays within what sites
    /// accept.
    fn poster(&self, ranked: usize) -> u32 {
        let room = self.width() - LABEL - GAP;
        let across = self.columns.map(|c| c.clamp(3, 40)).unwrap_or(match ranked {
            0..=60 => 11,
            61..=200 => 15,
            201..=600 => 22,
            _ => 30,
        });
        (room / across - GAP).clamp(24, 300)
    }
}

/// What is drawn above the tiers for the best three: second, first, third.
const STEPS: [(usize, u32); 3] = [(1, 26), (0, 0), (2, 44)];
/// How wide the posters on the podium are.
const ON_PODIUM: u32 = 170;
/// Larger pictures than this aren't accepted anywhere, and take more memory than they're worth.
const TALLEST: u32 = 16_000;

fn draw(
    look: &Look,
    lists: &[List],
    heading: &str,
    by: &str,
    face: Option<RgbImage>,
    posters: &HashMap<String, RgbImage>,
    w: u32,
) -> Res<Vec<u8>> {
    let (wide, h) = (look.width(), w * 3 / 2);
    let words = if look.names == "yes" && w >= 60 { 20 } else { 0 };
    let per_row = ((wide - LABEL - GAP) / (w + GAP)).max(1) as usize;
    let tall = |n: usize| (n.div_ceil(per_row).max(1) as u32) * (h + words + GAP) + GAP;
    let best: Vec<&Item> = if look.podium == "yes" { lists[0].ranked().into_iter().take(3).collect() } else { vec![] };
    let stage = if best.is_empty() { 0 } else { ON_PODIUM * 3 / 2 + 44 + 60 };
    let title = if lists.len() > 1 { 40 } else { 0 };
    let height =
        HEAD + stage + lists.iter().map(|l| title + l.tiers.iter().map(|t| tall(t.items.len()) + GAP).sum::<u32>()).sum::<u32>() + 34;
    if height > TALLEST {
        return Err(Fail::bad("That picture would be too long. Choose more columns, or fewer titles."));
    }
    let mut on = RgbImage::from_pixel(wide, height, BACK);
    let mut left = 20;
    if let Some(f) = face {
        imageops::replace(&mut on, &f, 20, 16);
        left = 100;
    }
    write(&mut on, heading, (left as f32, 16.0), 36.0, TEXT, (wide - left - 20) as f32);
    write(&mut on, by, (left as f32, 58.0), 20.0, DIM, (wide - left - 20) as f32);
    let mut y = HEAD;
    for (place, (rank, lower)) in STEPS.iter().enumerate() {
        let Some(i) = best.get(*rank) else { continue };
        let x = wide / 2 - ON_PODIUM * 3 / 2 - 30 + place as u32 * (ON_PODIUM + 30);
        poster(&mut on, posters.get(&format!("podium {}", i.poster)), &i.name, (x, y + lower, ON_PODIUM, ON_PODIUM * 3 / 2));
        let label = format!("{}. {}", rank + 1, i.name);
        let ink = if *rank == 0 { GOLD } else { TEXT };
        write(&mut on, &label, (x as f32, (y + lower + ON_PODIUM * 3 / 2 + 8) as f32), 19.0, ink, ON_PODIUM as f32);
    }
    y += stage;
    let rows = lists.iter().flat_map(|l| std::iter::once((l, None)).chain(l.tiers.iter().map(move |t| (l, Some(t)))));
    for (l, t) in rows {
        let Some(t) = t else {
            if title > 0 {
                write(&mut on, &l.name, (20.0, y as f32 + 6.0), 24.0, GOLD, (wide - 40) as f32);
                y += title;
            }
            continue;
        };
        let high = tall(t.items.len());
        fill(&mut on, (LABEL, y, wide - LABEL, high), ROW);
        let (r, g, b) = colour_of(&t.colour);
        fill(&mut on, (0, y, LABEL, high), Rgb([r, g, b]));
        let size = if width(&t.name, 34.0) <= (LABEL - 16) as f32 { 34.0 } else { 18.0 };
        let long = width(&t.name, size).min((LABEL - 16) as f32);
        let ink = if dark(r, g, b) { TEXT } else { Rgb([16, 18, 22]) };
        write(&mut on, &t.name, ((LABEL as f32 - long) / 2.0, y as f32 + (high as f32 - size) / 2.0), size, ink, (LABEL - 16) as f32);
        for (n, i) in t.items.iter().enumerate() {
            let (x, top) = (LABEL + GAP + (n % per_row) as u32 * (w + GAP), y + GAP + (n / per_row) as u32 * (h + words + GAP));
            poster(&mut on, posters.get(&i.poster), &i.name, (x, top, w, h));
            if words > 0 {
                write(&mut on, &i.name, (x as f32, (top + h + 3) as f32), 13.0, DIM, w as f32);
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
    if look.kind().1 == "png" {
        let mut out = std::io::Cursor::new(vec![]);
        on.write_to(&mut out, image::ImageFormat::Png).map_err(undrawn)?;
        return Ok(out.into_inner());
    }
    jpeg(&on)
}

const CARD: (u32, u32) = (1_200, 630);
/// Goes up when cards look different, so that sites which kept an old one fetch the new one.
const LOOK: u8 = 1;
/// How many cards are kept in memory. Each is about 200 KB.
const KEPT: usize = 16;

/// What the picture of a shared page shows.
#[derive(Clone, Debug, Hash)]
pub struct Preview {
    kind: &'static str,
    month: String,
    titles: usize,
    owner: String,
    face: Option<String>,
    /// Name, poster, day, and whether it stands out as a new series.
    tiles: Vec<(String, String, String, bool)>,
}

impl Preview {
    /// `chosen` titles come first, then the best known.
    pub fn new(s: &Shared, chosen: &HashSet<i64>) -> Self {
        let mut seen = HashSet::new();
        let mut all: Vec<&Card> = s.cards.iter().filter(|c| seen.insert(c.title)).collect();
        let titles = all.len();
        all.sort_by_key(|c| (!chosen.contains(&c.title), c.poster.is_empty(), Reverse(c.popularity), c.title));
        all.truncate(shares::MOST);
        all.sort_by_key(|c| (c.day, c.title));
        let tile = |c: &&Card| {
            let day = day::date(c.day).strftime("%a %-d %b").to_string();
            (c.name.clone(), c.poster.clone(), day, s.kind != Kind::Series && c.occasion() == Some("New series"))
        };
        Self {
            kind: s.kind.label(),
            month: day::month_label(s.month),
            titles,
            owner: s.owner.name.clone(),
            face: s.owner.picture.clone(),
            tiles: all.iter().map(tile).collect(),
        }
    }

    /// Different whenever the picture would be, for its address.
    pub fn version(&self) -> String {
        let mut h = DefaultHasher::new();
        (LOOK, self).hash(&mut h);
        format!("{:016x}", h.finish())
    }

    pub fn count(&self) -> String {
        match self.titles {
            0 => "Nothing this month".into(),
            1 => "1 title".into(),
            n => format!("{n} titles"),
        }
    }

    /// How many posters go side by side, and how wide each is.
    fn grid(&self) -> (u32, u32) {
        match self.tiles.len() as u32 {
            n @ 0..=3 => (n.max(1), 240),
            4 => (4, 185),
            5 => (5, 148),
            n => (n.div_ceil(2), 148),
        }
    }

    fn draw(&self, face: Option<RgbImage>, posters: &HashMap<String, RgbImage>) -> Res<Vec<u8>> {
        let mut on = RgbImage::from_pixel(CARD.0, CARD.1, Rgb([22, 24, 28]));
        fill(&mut on, (0, 0, 8, CARD.1), GOLD);
        let (left, room) = (44.0, 320.0);
        write(&mut on, self.kind, (left, 60.0), 26.0, DIM, room);
        let (name, year) = self.month.split_once(' ').unwrap_or((&self.month, ""));
        write(&mut on, name, (left, 98.0), 58.0, GOLD, room);
        write(&mut on, year, (left, 160.0), 58.0, GOLD, room);
        write(&mut on, &self.count(), (left, 240.0), 30.0, TEXT, room);
        let mut from = left;
        if let Some(f) = face {
            imageops::replace(&mut on, &f, left as i64, 490);
            from += 80.0;
        }
        write(&mut on, &self.owner, (from, 492.0), 28.0, TEXT, 364.0 - from);
        write(&mut on, "on Distrakkl", (from, 526.0), 20.0, DIM, 364.0 - from);

        let (across, w) = self.grid();
        let (h, gap, words) = (w * 3 / 2, 12, 48);
        let down = (self.tiles.len() as u32).div_ceil(across);
        let (wide, high) = (across * (w + gap) - gap, (down * (h + words + gap)).saturating_sub(gap));
        let (x0, y0) = (384 + (792 - wide) / 2, (CARD.1 - high) / 2);
        for (n, (name, picture, day, new)) in self.tiles.iter().enumerate() {
            let (x, y) = (x0 + n as u32 % across * (w + gap), y0 + n as u32 / across * (h + words + gap));
            if *new {
                fill(&mut on, (x - 3, y - 3, w + 6, h + 6), GOLD);
            }
            poster(&mut on, posters.get(picture), name, (x, y, w, h));
            write(&mut on, name, (x as f32, (y + h + 6) as f32), 18.0, TEXT, w as f32);
            write(&mut on, day, (x as f32, (y + h + 27) as f32), 16.0, if *new { GOLD } else { DIM }, w as f32);
        }
        jpeg(&on)
    }
}

/// The cards drawn last, by version.
pub type Cards = SyncMutex<VecDeque<(String, Arc<Vec<u8>>)>>;

/// Whether light words read better on a colour than dark ones.
pub fn dark(r: u8, g: u8, b: u8) -> bool {
    u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 < 110_000
}

impl App {
    /// The picture other sites show of a shared page, as a JPEG.
    pub async fn draw_card(&self, p: &Preview) -> Res<Arc<Vec<u8>>> {
        let version = p.version();
        let kept = || {
            let all = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            all.iter().find(|c| c.0 == version).map(|c| c.1.clone())
        };
        if let Some(c) = kept() {
            return Ok(c);
        }
        // Anyone can ask for these, so they must not queue up without end.
        let Ok(_turn) = tokio::time::timeout(Duration::from_secs(15), self.drawing.lock()).await else {
            return Err(Fail::new(503, "Too many pictures are being drawn. Try again in a minute."));
        };
        // Whoever was ahead may have drawn the same one.
        if let Some(c) = kept() {
            return Ok(c);
        }
        let wanted: HashSet<&str> = p.tiles.iter().map(|t| t.1.as_str()).filter(|t| !t.is_empty()).collect();
        let posters = self.fetch_posters(wanted.iter().copied(), p.grid().1).await;
        let complete = posters.len() == wanted.len();
        let face = self.face(p.face.as_deref()).await?;
        let copy = p.clone();
        let drawn = tokio::task::spawn_blocking(move || copy.draw(face, &posters)).await.map_err(undrawn)??;
        let drawn = Arc::new(drawn);
        // One with a poster missing is drawn again next time.
        if complete {
            let mut all = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            all.push_front((version, drawn.clone()));
            all.truncate(KEPT);
        }
        Ok(drawn)
    }

    /// Someone's own picture, 64 dots wide.
    async fn face(&self, name: Option<&str>) -> Res<Option<RgbImage>> {
        let Some(name) = name else { return Ok(None) };
        let i = self.files.get(name).await?.and_then(|b| pictures::read(&b).ok());
        Ok(i.map(|i| i.resize_to_fill(64, 64, FilterType::Triangle).to_rgb8()))
    }

    /// Posters by their stored address, `w` dots wide. One that doesn't arrive is left out.
    async fn fetch_posters(&self, posters: impl Iterator<Item = &str>, w: u32) -> HashMap<String, RgbImage> {
        let mut wanted: Vec<(String, String)> = posters.filter_map(|p| Some((p.to_string(), self.poster(p, w)?))).collect();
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
            posters.extend(done.ok().flatten());
        }
        posters
    }

    /// A ranking as a picture. `list` counts when the look doesn't name a tier or all of them.
    pub async fn draw_board(&self, u: &User, b: &Board, list: i64, look: &Look) -> Res<Vec<u8>> {
        let lists = look.pick(b, list)?;
        // Each one takes a good deal of memory for a moment, so they're made one after another.
        let _turn = self.drawing.lock().await;
        let ranked: Vec<&Item> = lists.iter().flat_map(List::ranked).collect();
        let w = look.poster(ranked.len());
        // One that didn't arrive is drawn as its name.
        let mut posters = self.fetch_posters(ranked.iter().map(|i| i.poster.as_str()), w).await;
        if look.podium == "yes" {
            // The same pictures, but larger, so they go under names of their own.
            let best = self.fetch_posters(ranked.iter().take(3).map(|i| i.poster.as_str()), ON_PODIUM).await;
            posters.extend(best.into_iter().map(|(k, v)| (format!("podium {k}"), v)));
        }
        let face = self.face(u.picture.as_deref()).await?;
        let heading = match lists.as_slice() {
            _ if !look.title.trim().is_empty() => look.title.trim().chars().take(100).collect(),
            [l] if l.name != b.name => format!("{}: {}", b.name, l.name),
            _ => b.name.clone(),
        };
        let by = if look.by == "no" { String::new() } else { format!("Ranked by {}", u.name) };
        let (look, face) = (look.clone(), face.filter(|_| look.by != "no"));
        let drawn = tokio::task::spawn_blocking(move || draw(&look, &lists, &heading, &by, face, &posters, w)).await;
        drawn.map_err(undrawn)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ranker::{Rules, Tier};

    fn board(l: List) -> Board {
        Board { id: 1, name: "Mine".into(), version: 1, lists: vec![l], pool: vec![] }
    }

    #[test]
    fn a_ranking_is_drawn_whatever_its_names_are() {
        let tier = |name: &str| Tier { id: 1, name: name.into(), colour: "#ff7f7f".into(), items: vec![] };
        let l = List {
            id: 1,
            name: "All".into(),
            rules: Rules::default(),
            tiers: vec![tier("S"), tier("A name far too long to fit in the room there is for it"), tier("最高 🎉")],
        };
        let item = Item { name: "A show with quite a long name".into(), ..Item::default() };
        let mut full = l.clone();
        full.tiers[0].items = vec![item; 40];
        for (size, format, w) in [("", "", 1_400), ("small", "png", 1_000), ("large", "", 2_000)] {
            let yes = || "yes".to_string();
            let look = Look { size: size.into(), format: format.into(), names: yes(), podium: yes(), ..Look::default() };
            let i = draw(&look, &[full.clone(), l.clone()], "Mine", "Ranked by Jo", None, &HashMap::new(), look.poster(40)).unwrap();
            let i = pictures::read(&i).unwrap();
            assert_eq!(i.width(), w);
            assert!(i.height() > 6 * 100);
        }
        full.tiers[0].items = vec![Item::default(); 2_000];
        let long = Look { columns: Some(3), ..Look::default() };
        assert!(draw(&long, &[full.clone()], "", "", None, &HashMap::new(), long.poster(2_000)).is_err());
        assert_eq!(Look { top: Some(5), ..Look::default() }.pick(&board(full), 1).unwrap()[0].ranked().len(), 5);
    }

    #[test]
    fn a_card_is_the_size_other_sites_expect_however_much_is_on() {
        for n in 0..=10 {
            let tile = |i: usize| (format!("A show with quite a long name {i}"), String::new(), "Mon 5 Oct".to_string(), i == 1);
            let p = Preview {
                kind: "All premieres",
                month: "September 2026".into(),
                titles: n,
                owner: "Jo".into(),
                face: None,
                tiles: (0..n).map(tile).collect(),
            };
            let i = pictures::read(&p.draw(None, &HashMap::new()).unwrap()).unwrap();
            assert_eq!((i.width(), i.height()), CARD);
            assert_eq!(p.version(), p.clone().version());
            assert_ne!(p.version(), Preview { titles: n + 1, ..p.clone() }.version());
        }
    }
}
