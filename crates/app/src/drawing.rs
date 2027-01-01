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
use ab_glyph::{Font, FontRef, Glyph, PxScale, ScaleFont, point};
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
    ops::RangeInclusive,
    sync::{Arc, LazyLock, Mutex as SyncMutex},
    time::Duration,
};
use tokio::{task::JoinSet, time::Instant};
use utoipa::IntoParams;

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
        glyph(on, id.with_scale_and_position(size, point(at, y + f.ascent())), colour);
        at += f.h_advance(id);
    }
}

fn glyph(on: &mut RgbImage, g: Glyph, colour: Rgb<u8>) {
    let Some(o) = FONT.outline_glyph(g) else { return };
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
    /// The heading. "Top Shows of 2026" or the like when left out.
    pub title: Option<String>,
    /// Whose ranking it says it is. Your own name when left out.
    pub name: Option<String>,
    /// `yes` to put your profile picture beside the heading.
    pub face: String,
    /// How many, from the best: 25 when left out, and at most 100.
    pub top: Option<usize>,
    /// Posters side by side, 3 to 20. 5 when left out.
    pub columns: Option<u32>,
    /// Only this tier.
    pub tier: Option<i64>,
    /// `half` for half the size.
    pub size: String,
    /// `jpeg` or `png`. WebP when left out.
    pub format: String,
    /// `yes` to write each name under its poster.
    pub names: String,
    /// `yes` to show the best larger: three, five from 8 columns and ten from 13.
    pub podium: String,
    /// `yes` for a small one, to see what it will look like.
    pub preview: String,
}

impl Look {
    pub const MOST: usize = 100;
    /// How many posters can go side by side.
    pub const ACROSS: RangeInclusive<u32> = 3..=20;
    /// The longest heading, and the longest name.
    pub const WORDS: usize = 80;

    /// Its content type, the ending of its name, and how wide or high it can be.
    pub fn kind(&self) -> (&'static str, &'static str, u32) {
        match self.format.as_str() {
            "jpeg" => ("image/jpeg", "jpg", 65_535),
            "png" => ("image/png", "png", u32::MAX),
            _ => ("image/webp", "webp", 16_383),
        }
    }

    pub fn across(&self) -> u32 {
        self.columns.unwrap_or(5)
    }

    /// How many of the best are shown larger: more in a wide picture, where three would be huge.
    pub fn best(&self) -> usize {
        match self.across() {
            0..=7 => 3,
            8..=12 => 5,
            _ => 10,
        }
    }

    /// The columns that make the picture about the shape of a screen. Discord and others show all
    /// of a picture at once, so a tall one ends up too small to read.
    pub fn fitting(&self, b: &Board, list: i64, today: i64) -> Option<u32> {
        let off = |across: u32| {
            let (w, h) = Look { columns: Some(across), ..self.clone() }.plan(b, list, today).ok()?.size();
            Some((f64::from(w) / f64::from(h) / 1.7).ln().abs())
        };
        let all = Self::ACROSS.filter_map(|n| Some((n, off(n)?)));
        all.min_by(|a, b| a.1.total_cmp(&b.1)).map(|a| a.0)
    }

    fn scale(&self) -> f64 {
        match (self.preview.as_str(), self.size.as_str()) {
            // Wide ones need more, or nobody could tell what is on the posters.
            ("yes", _) => f64::from((self.across() * 100).max(600)) / f64::from(self.across() * TILE.0),
            (_, "half") => 0.5,
            _ => 1.0,
        }
    }

    pub fn heading(&self, b: &Board, l: &List, today: i64) -> String {
        if let Some(t) = &self.title {
            return t.trim().chars().take(Self::WORDS).collect();
        }
        let ranked = l.ranked();
        let what = match (ranked.iter().any(|i| i.movie), ranked.iter().any(|i| !i.movie)) {
            (true, false) => "Movies",
            (false, true) => "Shows",
            _ => "Titles",
        };
        // Many boards are about a year, and say so in their name.
        let named = |s: &str| s.split(|c: char| !c.is_ascii_digit()).find_map(|p| p.parse().ok().filter(|y| (1900..2200).contains(y)));
        let year: i64 = named(&l.name).or_else(|| named(&b.name)).unwrap_or(day::month_of(today) / 12);
        format!("Top {what} of {year}")
    }

    pub fn by(&self, u: &User) -> String {
        self.name.as_deref().unwrap_or(&u.name).trim().chars().take(Self::WORDS).collect()
    }

    /// What will be drawn and where. Says so when that can't be done.
    pub fn plan(&self, b: &Board, list: i64, today: i64) -> Res<Plan> {
        if !Self::ACROSS.contains(&self.across()) {
            return Err(Fail::bad(format!("Choose {} to {} columns.", Self::ACROSS.start(), Self::ACROSS.end())));
        }
        let top = self.top.unwrap_or(25);
        if !(1..=Self::MOST).contains(&top) {
            return Err(Fail::bad(format!("Choose a top of 1 to {}.", Self::MOST)));
        }
        let l = match self.tier {
            Some(t) => b.lists.iter().find(|l| l.tiers.iter().any(|x| x.id == t)),
            None => b.list(list),
        };
        let l = l.ok_or_else(|| Fail::missing("list"))?;
        let tiers = l.tiers.iter().filter(|t| self.tier.is_none_or(|x| x == t.id));
        let items: Vec<(Item, Rgb<u8>)> = tiers
            .flat_map(|t| {
                let (r, g, b) = colour_of(&t.colour);
                t.items.iter().map(move |i| (i.clone(), Rgb([r, g, b])))
            })
            .take(top)
            .collect();
        if items.is_empty() {
            return Err(Fail::bad("Nothing is ranked here yet."));
        }
        let parts: Vec<bool> = items.iter().map(|i| i.0.season > 0).collect();
        let grid = Grid::new(&parts, self.across(), self.scale(), self.names == "yes", if self.podium == "yes" { self.best() } else { 0 });
        Ok(Plan { items, grid, heading: self.heading(b, l, today) })
    }
}

/// A place in the picture: from the left, from the top, how wide, how high.
type Place = (u32, u32, u32, u32);

struct Cell {
    tile: Place,
    rank: Place,
    name: Option<Place>,
    season: Option<Place>,
}

/// Where everything goes. Posters touch each other, with the place of each under it.
struct Grid {
    wide: u32,
    high: u32,
    head: u32,
    cells: Vec<Cell>,
}

const TILE: (u32, u32) = (500, 750);

impl Grid {
    /// `parts` says of each title whether it is one season, which gets a line of its own.
    fn new(parts: &[bool], across: u32, scale: f64, names: bool, podium: usize) -> Self {
        // To the even number from halfway, which is how version 1 of the app rounded.
        let round = |v: f64| (v.round_ties_even() as u32).max(1);
        let sized = |v: u32| round(f64::from(v) * scale);
        // A wide picture is shrunk more wherever it's shown, so its words have to start out larger.
        let words = |v: u32| round(f64::from(v) * scale * (1.0 + f64::from(across.saturating_sub(6)) * 0.05).min(1.6));
        let (w, h, rank) = (sized(TILE.0), sized(TILE.1), words(62));
        let head = round(140.0 * scale * f64::from(across.max(8)) / 8.0);
        let name = if names { words(62) } else { 0 };
        let wide = across * w;
        let (mut y, mut cells) = (head, vec![]);
        let mut row = |parts: &[bool], w: u32, h: u32| {
            let season = if names && parts.contains(&true) { words(46) } else { 0 };
            let left = (wide - parts.len() as u32 * w) / 2;
            for n in 0..parts.len() as u32 {
                let x = left + n * w;
                cells.push(Cell {
                    tile: (x, y, w, h),
                    rank: (x, y + h, w, rank),
                    name: names.then_some((x, y + h + rank, w, name)),
                    season: (season > 0).then_some((x, y + h + rank + name, w, season)),
                });
            }
            y += h + rank + name + season;
        };
        let (best, rest) = parts.split_at(parts.len().min(podium));
        if !best.is_empty() {
            // With only a few titles in many columns, a full row of them would be out of all proportion.
            let large = (wide / best.len() as u32).min((w * 5 / 2).max(wide / 3));
            row(best, large, round(f64::from(large * h) / f64::from(w)));
        }
        rest.chunks(across as usize).for_each(|r| row(r, w, h));
        Self { wide, high: y, head, cells }
    }
}

/// A ranking that is ready to be drawn.
pub struct Plan {
    items: Vec<(Item, Rgb<u8>)>,
    grid: Grid,
    heading: String,
}

impl Plan {
    pub fn size(&self) -> (u32, u32) {
        (self.grid.wide, self.grid.high)
    }

    /// Everything but the posters.
    fn frame(&self, by: &str, face: Option<&RgbImage>) -> RgbImage {
        let g = &self.grid;
        let mut on = RgbImage::from_pixel(g.wide, g.high, Rgb([17, 19, 21]));
        let gap = (g.head / 3).max(1);
        let mut left = gap;
        if let Some(f) = face {
            round_picture(&mut on, f);
            left += g.head;
        }
        let line = match (by, self.heading.as_str()) {
            ("", one) | (one, "") => one.to_string(),
            (by, title) => format!("{by}'s {title}"),
        };
        let used = line_in(&mut on, &line, (left, 0, g.wide - left, g.head), 0.6, WHITE, true);
        // Only where the heading leaves room for it.
        let ours = (g.wide - g.wide / 5 - gap, 0, g.wide / 5, g.head);
        if left + used + gap < ours.0 {
            line_in(&mut on, "Made with Distrakkl", ours, 0.2, Rgb([110, 116, 124]), false);
        }
        let digits = self.items.len().to_string().len();
        for (n, (c, (i, colour))) in g.cells.iter().zip(&self.items).enumerate() {
            line_in(&mut on, &format!("{:0digits$}", n + 1), c.rank, 0.78, *colour, false);
            if let Some(at) = c.name {
                line_in(&mut on, &i.show, at, 0.58, WHITE, false);
            }
            if let Some(at) = c.season {
                line_in(&mut on, &i.part, at, 0.62, Rgb([170, 176, 184]), false);
            }
        }
        on
    }
}

const WHITE: Rgb<u8> = Rgb([255, 255, 255]);

/// Writes one line in the middle of its place, or from the left of it, by what is really drawn of
/// the letters. `size` is a part of the height. Returns how wide it came out.
fn line_in(on: &mut RgbImage, text: &str, (x, y, w, h): Place, size: f64, colour: Rgb<u8>, left: bool) -> u32 {
    // Sizes of type are the size of its square, and this library counts from ascent to descent.
    let em = FONT.units_per_em().map_or(1.0, |e| FONT.height_unscaled() / e);
    let size = PxScale::from((f64::from(h) * size).round_ties_even().max(1.0) as f32 * em);
    let f = FONT.as_scaled(size);
    let ink = |c: char| f.outline_glyph(f.glyph_id(c).with_scale(size)).map(|o| o.px_bounds());
    let step = |c: char| f.h_advance(f.glyph_id(c)).round();
    // Where the ink of a line starts, ends, and how high it reaches.
    let measure = |s: &str| {
        let (mut at, mut b) = (0.0, None::<(f32, f32, f32, f32)>);
        for c in s.chars() {
            if let Some(i) = ink(c) {
                let (l, r) = (at + i.min.x, at + i.max.x);
                b = Some(b.map_or((l, r, i.min.y, i.max.y), |b| (b.0.min(l), b.1.max(r), b.2.min(i.min.y), b.3.max(i.max.y))));
            }
            at += step(c);
        }
        b.unwrap_or_default()
    };
    // No name needs more than this, and measuring one shouldn't take long.
    let mut text: String = text.chars().take(200).collect();
    let mut b = measure(&text);
    if b.1 - b.0 > w as f32 {
        while !text.is_empty() {
            text.pop();
            let cut = format!("{}…", text.trim_end());
            b = measure(&cut);
            if b.1 - b.0 <= w as f32 {
                text = cut;
                break;
            }
        }
    }
    let from = if left { x as f32 } else { x as f32 + (w as f32 - (b.1 - b.0)) / 2.0 } - b.0;
    let base = y as f32 + (h as f32 - (b.3 - b.2)) / 2.0 - b.2;
    let mut at = from;
    for c in text.chars() {
        glyph(on, f.glyph_id(c).with_scale_and_position(size, point(at, base)), colour);
        at += step(c);
    }
    (b.1 - b.0) as u32
}

/// Puts a square picture in the top left corner as a circle.
fn round_picture(on: &mut RgbImage, f: &RgbImage) {
    let r = f.width() as f32 / 2.0;
    for (x, y, p) in f.enumerate_pixels() {
        let away = (x as f32 + 0.5 - r).hypot(y as f32 + 0.5 - r);
        let (cover, to) = ((r - away + 0.5).clamp(0.0, 1.0), on.get_pixel_mut(x, y));
        for n in 0..3 {
            to[n] = (f32::from(to[n]) * (1.0 - cover) + f32::from(p[n]) * cover) as u8;
        }
    }
}

/// What stands in for a poster nobody has.
fn stand_in(w: u32, h: u32) -> Option<RgbImage> {
    let mut on = image::DynamicImage::from(image::RgbaImage::from_pixel(w, h, image::Rgba([28, 31, 34, 255])));
    let art = pictures::read(include_bytes!("../assets/no-poster.webp")).ok()?.resize_exact(w, h, FilterType::Lanczos3);
    imageops::overlay(&mut on, &art, 0, 0);
    Some(on.to_rgb8())
}

fn encode(on: &RgbImage, format: &str) -> Res<Vec<u8>> {
    let mut out = std::io::Cursor::new(vec![]);
    match format {
        "jpg" => JpegEncoder::new_with_quality(&mut out, 90).encode_image(on).map_err(undrawn)?,
        "png" => on.write_to(&mut out, image::ImageFormat::Png).map_err(undrawn)?,
        _ => {
            let made = webp::Encoder::from_rgb(on, on.width(), on.height()).encode_simple(false, 88.0);
            return Ok(made.map_err(|e| undrawn(format!("{e:?}")))?.to_vec());
        }
    }
    Ok(out.into_inner())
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
    pub async fn draw_card(self: &Arc<Self>, p: &Preview) -> Res<Arc<Vec<u8>>> {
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
        let face = self.face(p.face.as_deref(), 64).await?;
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

    /// Someone's own picture.
    async fn face(&self, name: Option<&str>, w: u32) -> Res<Option<RgbImage>> {
        let Some(name) = name else { return Ok(None) };
        let i = self.files.get(name).await?.and_then(|b| pictures::read(&b).ok());
        Ok(i.map(|i| i.resize_to_fill(w, w, FilterType::Lanczos3).to_rgb8()))
    }

    /// Posters by their stored address, `w` dots wide. One that doesn't arrive is left out.
    async fn fetch_posters(self: &Arc<Self>, posters: impl Iterator<Item = &str>, w: u32) -> HashMap<String, RgbImage> {
        let mut wanted: Vec<(String, String)> = posters.filter_map(|p| Some((p.to_string(), self.poster(p, w)?))).collect();
        wanted.sort_unstable();
        wanted.dedup();
        let (mut posters, mut running) = (HashMap::new(), JoinSet::new());
        let mut wanted = wanted.into_iter();
        loop {
            while running.len() < 16
                && let Some((name, address)) = wanted.next()
            {
                let app = self.clone();
                running.spawn(async move {
                    let body = app.picture(&address).await?;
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

    /// A ranking as a picture. `list` counts when the look doesn't name a tier.
    pub async fn draw_board(self: &Arc<Self>, u: &User, b: &Board, list: i64, look: &Look) -> Res<Vec<u8>> {
        let plan = look.plan(b, list, u.today())?;
        let ((wide, high), (_, ending, most)) = (plan.size(), look.kind());
        if wide.max(high) > most {
            return Err(Fail::bad(format!(
                "That picture is {wide} by {high} dots, and a {} can't have more than {most} either way. Use more columns, half the size, or another kind of file.",
                ending.to_uppercase()
            )));
        }
        // Each one takes a good deal of memory for a moment, so they're made one after another.
        let _turn = self.drawing.lock().await;
        let face = if look.face == "yes" { self.face(u.picture.as_deref(), plan.grid.head).await? } else { None };
        let by = look.by(u);
        let (plan, mut on) = tokio::task::spawn_blocking(move || {
            let on = plan.frame(&by, face.as_ref());
            (plan, on)
        })
        .await
        .map_err(undrawn)?;

        // Posters go into the picture as they arrive, so only a few are in memory at once.
        let until = Instant::now() + Duration::from_secs(if look.preview == "yes" { 6 } else { 30 });
        let mut missing: HashSet<usize> = (0..plan.items.len()).collect();
        let (mut next, mut running) = (plan.grid.cells.iter().zip(&plan.items).enumerate(), JoinSet::new());
        loop {
            while running.len() < 16
                && let Some((n, (c, (i, _)))) = next.next()
            {
                let (w, h) = (c.tile.2, c.tile.3);
                // Nobody has them larger than this. The best three are drawn up from it.
                let Some(address) = self.poster(&i.poster, w.min(TILE.0)) else { continue };
                let app = self.clone();
                running.spawn(async move {
                    let body = app.picture(&address).await?;
                    let p = tokio::task::spawn_blocking(move || {
                        let p = pictures::read(&body).ok()?.to_rgb8();
                        Some(if p.dimensions() == (w, h) { p } else { imageops::resize(&p, w, h, FilterType::Lanczos3) })
                    });
                    Some((n, p.await.ok()??))
                });
            }
            let Ok(Some(done)) = tokio::time::timeout_at(until, running.join_next()).await else { break };
            if let Some((n, p)) = done.ok().flatten() {
                missing.remove(&n);
                let (x, y, ..) = plan.grid.cells[n].tile;
                imageops::replace(&mut on, &p, x.into(), y.into());
            }
        }
        let made = tokio::task::spawn_blocking(move || {
            let mut art: HashMap<(u32, u32), Option<RgbImage>> = HashMap::new();
            for n in missing {
                let (x, y, w, h) = plan.grid.cells[n].tile;
                if let Some(a) = art.entry((w, h)).or_insert_with(|| stand_in(w, h)) {
                    imageops::replace(&mut on, a, x.into(), y.into());
                }
            }
            encode(&on, ending)
        });
        made.await.map_err(undrawn)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ranker::{Rules, Tier};

    fn board(titles: usize, seasons: bool) -> Board {
        let item = |n: usize| Item {
            show: "A show with quite a long name, 最高 🎉".into(),
            season: i64::from(seasons && n == 4),
            part: "Season 1".into(),
            ..Item::default()
        };
        let tier = |id: i64, items: Vec<Item>| Tier { id, name: "S".into(), colour: "#ff7f7f".into(), items, sorted: vec![] };
        let tiers = vec![tier(1, (0..titles).map(item).collect()), tier(2, vec![Item::default()])];
        let l = List { id: 1, name: "All".into(), rules: Rules::default(), tiers };
        Board { id: 1, name: "Best of 2024".into(), version: 1, lists: vec![l], pool: vec![] }
    }

    fn yes() -> String {
        "yes".into()
    }

    #[test]
    fn a_ranking_is_as_large_as_version_1_made_it() {
        let size = |look: Look, titles, seasons| look.plan(&board(titles, seasons), 1, 0).unwrap().size();
        let top = |n| Look { top: Some(n), ..Look::default() };
        assert_eq!(size(top(25), 30, false), (2_500, 140 + 5 * 812));
        assert_eq!(size(top(100), 100, false), (2_500, 16_380));
        assert_eq!(size(Look { names: yes(), ..top(25) }, 30, true), (2_500, 140 + 5 * 874 + 46));
        assert_eq!(size(Look { podium: yes(), ..top(8) }, 30, false), (2_500, 140 + 1_250 + 62 + 812));
        assert_eq!(size(Look { size: "half".into(), columns: Some(6), ..top(7) }, 30, false), (1_500, 70 + 2 * 406));
        assert_eq!(size(Look { preview: yes(), columns: Some(3), ..top(3) }, 30, false).0, 600);
        assert_eq!(size(Look { tier: Some(2), ..top(9) }, 30, false), (2_500, 952));
        // The more columns, the more of the best are larger.
        let podium = |columns, n| {
            let look = Look { podium: yes(), columns: Some(columns), ..top(n) };
            let cells = look.plan(&board(100, false), 1, 0).unwrap().grid.cells;
            (cells.iter().filter(|c| c.tile.2 > 500).count(), cells[0].tile.2)
        };
        assert_eq!([podium(6, 100), podium(10, 100), podium(20, 100)], [(3, 1_000), (5, 1_000), (10, 1_000)]);
        assert_eq!(podium(20, 1), (1, 3_333));
        let (w, h) = size(Look { columns: top(100).fitting(&board(100, false), 1, 0), ..top(100) }, 100, false);
        assert!(w > h && w < h * 2, "{w} by {h}");
        // A short last row is in the middle.
        assert_eq!(top(6).plan(&board(6, false), 1, 0).unwrap().grid.cells[5].tile, (1_000, 952, 500, 750));
    }

    #[test]
    fn a_ranking_is_drawn_whatever_its_names_are() {
        let look = Look { names: yes(), podium: yes(), size: "half".into(), ..Look::default() };
        let plan = look.plan(&board(12, true), 1, 0).unwrap();
        assert_eq!(plan.heading, "Top Shows of 2024");
        for (by, format) in
            [("Jo", "webp"), ("", "jpg"), ("A name that goes on for much longer than there is room for in here at all", "png")]
        {
            let on = plan.frame(by, Some(&RgbImage::from_pixel(70, 70, WHITE)));
            assert_eq!(on.dimensions(), plan.size());
            assert_eq!(pictures::read(&encode(&on, format).unwrap()).unwrap().width(), 1_250);
        }
        assert_eq!(stand_in(250, 375).unwrap().dimensions(), (250, 375));
        for bad in [
            Look { columns: Some(21), ..Look::default() },
            Look { columns: Some(2), ..Look::default() },
            Look { top: Some(0), ..Look::default() },
        ] {
            assert!(bad.plan(&board(3, false), 1, 0).is_err());
        }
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
