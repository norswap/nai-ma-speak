//! Reads the addon's pixel strip off the screen. The layout must match
//! addon/NaiMaSpeak/Strip.lua: a frame of 64 x 8 blocks, each one of 64 colors: 3 sync
//! blocks, then [seq][len hi][len lo][text...][fletcher16 hi][fletcher16 lo] packed
//! 3 bytes into 4 blocks. Under the frame, a ninth row shows the 64 colors in order.

use crate::block;
use crate::markup::ChatLine;
use crate::protocol::{self, Handling, Message, TextBlock};
use crate::worker::{Job, UiEvent, UiSender};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};
use xcap::image::RgbaImage;
use xcap::Monitor;

pub const COLS: usize = 64;
/// Rows of the frame; the palette row comes after them.
pub const ROWS: usize = 8;
const SYNC: [u8; 3] = [51, 15, 60];

/// Where the strip sits in an image, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lock {
    pub x: u32,
    pub y: u32,
    pub block: u32,
}

#[derive(Debug, PartialEq)]
pub struct Frame {
    pub seq: u8,
    pub checksum: u16,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub enum Decoded {
    Frame(Frame),
    /// Sync blocks and palette present but the data did not check out: caught while the
    /// game was drawing a new frame, or colors too close together to tell apart.
    Corrupt,
    /// Sync blocks present but no palette under the frame: an addon from before the
    /// palette.
    NoPalette,
    /// No strip at this spot.
    Missing,
}

type Color = [f32; 3];

/// The pixel's channels, or None outside the image.
fn pixel(img: &RgbaImage, x: u32, y: u32) -> Option<Color> {
    if x >= img.width() || y >= img.height() {
        return None;
    }
    let p = img.get_pixel(x, y).0;
    Some([p[0] as f32, p[1] as f32, p[2] as f32])
}

/// A block's color: per channel, the median of the pixels inside it, leaving out a
/// one-pixel border. An edge pixel can be blended with the block beside it (scaling,
/// sharpening, a strip that does not sit on whole pixels) and a single pixel can carry
/// dithering noise; the median of the inside is the block's own color either way. A block
/// of 2 px or less has no inside and is read at its middle pixel.
fn block_color(img: &RgbaImage, x: u32, y: u32, block: u32) -> Option<Color> {
    if block <= 2 {
        return pixel(img, x + block / 2, y + block / 2);
    }
    if x + block > img.width() || y + block > img.height() {
        return None;
    }
    let mut channels: [Vec<f32>; 3] = Default::default();
    for py in y + 1..y + block - 1 {
        for px in x + 1..x + block - 1 {
            let p = img.get_pixel(px, py).0;
            for (channel, values) in channels.iter_mut().enumerate() {
                values.push(p[channel] as f32);
            }
        }
    }
    let median = |values: &mut Vec<f32>| {
        values.sort_unstable_by(f32::total_cmp);
        let mid = values.len() / 2;
        if values.len().is_multiple_of(2) { (values[mid - 1] + values[mid]) / 2.0 } else { values[mid] }
    };
    let [r, g, b] = &mut channels;
    Some([median(r), median(g), median(b)])
}

/// Below this, the brightest channel is taken for black: no sync color.
const DARKEST_SYNC: f32 = 64.0;

/// A color read as one of the sync colors, using only on/off per channel: the strip has
/// to be found before its palette can be read. A channel is on when it is at least half
/// as bright as the brightest one, not above a set level: the addon draws the strip at
/// half brightness, and with the game's HDR output on the capture brightens it again.
fn on_off(color: Color) -> u8 {
    let brightest = color[0].max(color[1]).max(color[2]);
    if brightest < DARKEST_SYNC {
        return 0;
    }
    let on = |v: f32| if v >= brightest / 2.0 { 3 } else { 0 };
    on(color[0]) * 16 + on(color[1]) * 4 + on(color[2])
}

fn sync_symbol(img: &RgbaImage, x: u32, y: u32) -> Option<u8> {
    pixel(img, x, y).map(on_off)
}

fn distance(a: Color, b: Color) -> f32 {
    (0..3).map(|channel| (a[channel] - b[channel]).powi(2)).sum()
}

/// How far a sync block may be from its color in the palette, per channel, before the
/// row under the frame is taken for something other than a palette.
const SAME_COLOR: f32 = 24.0;

/// Whether a row of blocks is the palette: the 64 colors in order, as far as on and off
/// tell, which is all that is known of a color before the palette is read. Scenery that
/// happens to show the three sync colors in a row does not pass for a strip this way.
/// On and off are told against the row's last color, white, which is as bright as the
/// strip gets: half of it, per channel, whatever brightness the strip is drawn at.
fn is_palette(row: &[Color; COLS]) -> bool {
    let white = row[COLS - 1];
    if white.iter().any(|channel| *channel < DARKEST_SYNC) {
        return false;
    }
    row.iter().enumerate().all(|(color, seen)| {
        (0..3).all(|channel| match (color >> (4 - 2 * channel)) & 3 {
            0 => seen[channel] < white[channel] / 2.0,
            3 => seen[channel] >= white[channel] / 2.0,
            _ => true,
        })
    })
}

fn fletcher16(bytes: &[u8]) -> u16 {
    let (mut a, mut b) = (0u16, 0u16);
    for &byte in bytes {
        a = (a + byte as u16) % 255;
        b = (b + a) % 255;
    }
    b * 256 + a
}

/// Reads the frame at `lock`. A screen capture does not return the colors the addon drew:
/// the display's color profile mixes the channels (on a MacBook's own screen magenta,
/// 255 0 255, comes back as 234 51 247) and the game bends the brightness levels. So no
/// color is assumed: each block is the palette color it is nearest to, and the palette
/// went through whatever the frame went through.
pub fn decode(img: &RgbaImage, lock: Lock) -> Decoded {
    match read(img, lock) {
        Ok(reading) => reading.decoded(),
        Err(why) => why,
    }
}

/// The colors of a strip as captured: its palette row and every block of the frame.
struct Reading {
    palette: [Color; COLS],
    blocks: Vec<Color>,
}

/// Reads the palette and the frame's blocks at `lock`, or says why there is no frame to
/// read there: no sync blocks (Missing) or no palette under them (NoPalette).
fn read(img: &RgbaImage, lock: Lock) -> Result<Reading, Decoded> {
    let block = |i: usize| {
        let x = lock.x + (i % COLS) as u32 * lock.block;
        let y = lock.y + (i / COLS) as u32 * lock.block;
        block_color(img, x, y, lock.block)
    };
    for (i, expected) in SYNC.iter().enumerate() {
        if block(i).map(on_off) != Some(*expected) {
            return Err(Decoded::Missing);
        }
    }
    let mut palette = [[0.0; 3]; COLS];
    for (color, seen) in palette.iter_mut().enumerate() {
        *seen = block(COLS * ROWS + color).ok_or(Decoded::Missing)?;
    }
    let blocks = (0..COLS * ROWS).map(block).collect::<Option<Vec<_>>>().ok_or(Decoded::Missing)?;
    let in_palette = |(i, color): (usize, &u8)| {
        let (sync, listed) = (blocks[i], palette[*color as usize]);
        (0..3).all(|channel| (sync[channel] - listed[channel]).abs() <= SAME_COLOR)
    };
    if !is_palette(&palette) || !SYNC.iter().enumerate().all(in_palette) {
        return Err(Decoded::NoPalette);
    }
    Ok(Reading { palette, blocks })
}

impl Reading {
    /// The two palette colors nearest to `color`, nearest first, with their distances.
    fn ranked(&self, color: Color) -> [(usize, f32); 2] {
        let mut best = [(0, f32::MAX), (0, f32::MAX)];
        for (index, listed) in self.palette.iter().enumerate() {
            let d = distance(*listed, color).sqrt();
            if d < best[0].1 {
                best = [(index, d), best[0]];
            } else if d < best[1].1 {
                best[1] = (index, d);
            }
        }
        best
    }

    /// Each data block as the palette color it is nearest to.
    fn symbols(&self) -> Vec<u32> {
        self.blocks[SYNC.len()..].iter().map(|color| self.ranked(*color)[0].0 as u32).collect()
    }

    /// How close the two closest palette colors are, in 0-255 units.
    fn closest_colors(&self) -> (usize, usize, f32) {
        let mut closest = (0, 0, f32::MAX);
        for a in 0..COLS {
            for b in a + 1..COLS {
                let d = distance(self.palette[a], self.palette[b]).sqrt();
                if d < closest.2 {
                    closest = (a, b, d);
                }
            }
        }
        closest
    }

    fn decoded(&self) -> Decoded {
        let bytes = bytes_of(&self.symbols());
        let len = (bytes[1] as usize) << 8 | bytes[2] as usize;
        if 3 + len + 2 > bytes.len() {
            return Decoded::Corrupt;
        }
        let checksum = (bytes[3 + len] as u16) << 8 | bytes[4 + len] as u16;
        if fletcher16(&bytes[..3 + len]) != checksum {
            return Decoded::Corrupt;
        }
        match String::from_utf8(bytes[3..3 + len].to_vec()) {
            Ok(text) => Decoded::Frame(Frame { seq: bytes[0], checksum, text }),
            Err(_) => Decoded::Corrupt,
        }
    }
}

/// The frame's bytes from its data symbols, 4 symbols to 3 bytes.
fn bytes_of(symbols: &[u32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(symbols.len() / 4 * 3);
    for chunk in symbols.as_chunks::<4>().0 {
        let v = chunk[0] << 18 | chunk[1] << 12 | chunk[2] << 6 | chunk[3];
        bytes.extend_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8]);
    }
    bytes
}

/// Two palette colors closer than this, in 0-255 units, cannot be told apart reliably.
const TOO_CLOSE: f32 = 20.0;

/// A block whose second-nearest palette color is less than this much farther away than
/// its nearest one could be either.
const AMBIGUOUS_MARGIN: f32 = 8.0;

/// What the strip at `lock` looks like as captured, for finding out why it cannot be read.
/// It names colors and counts, never the text, so it can go into the log: the levels each
/// channel's four steps came back as, the two palette colors closest together, how many
/// blocks could be one color as well as another, and the frame's length and checksum.
pub fn diagnose(img: &RgbaImage, lock: Lock) -> Vec<String> {
    let reading = match read(img, lock) {
        Ok(reading) => reading,
        Err(why) => return vec![format!("no frame to diagnose: {why:?}")],
    };
    let steps = |name: &str, step: usize, channel: usize| {
        let values: Vec<String> = (0..4).map(|n| format!("{:.0}", reading.palette[n * step][channel])).collect();
        format!("{name} levels 0-3 came back as {}", values.join(" / "))
    };
    let mut lines = vec![steps("red", 16, 0), steps("green", 4, 1), steps("blue", 1, 2)];
    let rgb = |c: Color| format!("{:.0},{:.0},{:.0}", c[0], c[1], c[2]);
    let (a, b, apart) = reading.closest_colors();
    lines.push(format!(
        "closest palette colors: {a} ({}) and {b} ({}), {apart:.1} apart{}",
        rgb(reading.palette[a]),
        rgb(reading.palette[b]),
        if apart < TOO_CLOSE { ": too close to tell apart" } else { "" }
    ));
    let data = &reading.blocks[SYNC.len()..];
    let ambiguous = data.iter().filter(|c| {
        let [first, second] = reading.ranked(**c);
        second.1 - first.1 < AMBIGUOUS_MARGIN
    });
    let worst = data.iter().map(|c| reading.ranked(*c)[0].1).fold(0.0, f32::max);
    lines.push(format!(
        "{} of {} data blocks are ambiguous; the farthest block from any palette color is {worst:.1} off",
        ambiguous.count(),
        data.len()
    ));
    let bytes = bytes_of(&reading.symbols());
    let len = (bytes[1] as usize) << 8 | bytes[2] as usize;
    if 3 + len + 2 > bytes.len() {
        lines.push(format!("length field reads {len} bytes, more than a frame holds ({})", bytes.len() - 5));
    } else {
        let read = (bytes[3 + len] as u16) << 8 | bytes[4 + len] as u16;
        let computed = fletcher16(&bytes[..3 + len]);
        lines.push(format!("seq {}, length {len}, checksum read {read:04x}, computed {computed:04x}", bytes[0]));
    }
    lines.push(format!("result: {}", match reading.decoded() {
        Decoded::Frame(_) => "a good frame".to_string(),
        other => format!("{other:?}"),
    }));
    lines
}

/// Why the strip cannot be read, in words for the Status tab, when its colors say so.
fn likely_cause(img: &RgbaImage, lock: Lock) -> Option<&'static str> {
    let reading = read(img, lock).ok()?;
    (reading.closest_colors().2 < TOO_CLOSE).then_some(
        "some of its colors come back too close together to tell apart. Update the addon to the companion's version and /reload; otherwise check that Windows HDR is off and that the game's brightness, contrast and gamma are near their defaults.",
    )
}

/// Scans a whole image for the sync blocks and returns where the strip is.
pub fn find(img: &RgbaImage) -> Option<Lock> {
    let is = |x: u32, y: u32, s: u8| sync_symbol(img, x, y) == Some(s);
    for y in 0..img.height() {
        let mut x = 0;
        while x < img.width() {
            if !is(x, y, SYNC[0]) {
                x += 1;
                continue;
            }
            let start = x;
            while is(x, y, SYNC[0]) {
                x += 1;
            }
            let block = x - start;
            let cyan = (x..).take_while(|&cx| is(cx, y, SYNC[1])).count() as u32;
            let yellow = (x + cyan..).take_while(|&cx| is(cx, y, SYNC[2])).count() as u32;
            if cyan == 0 || yellow == 0 {
                continue;
            }
            // The middle one of the three runs: an edge pixel blended with what is beside
            // the strip shortens the first, and a first data block that passes for yellow
            // lengthens the last.
            let mut runs = [block, cyan, yellow];
            runs.sort_unstable();
            let block = runs[1];
            let mut top = y;
            while top > 0 && is(start, top - 1, SYNC[0]) {
                top -= 1;
            }
            let lock = Lock { x: start, y: top, block: block.max(1) };
            match decode(img, lock) {
                Decoded::Frame(_) | Decoded::Corrupt => return Some(lock),
                // An addon from before the palette, to say so: it drew blocks of 4
                // pixels. Without a palette to tell a strip by, smaller sync colors are
                // taken for scenery, which shows them now and then.
                Decoded::NoPalette if lock.block >= 4 => return Some(lock),
                Decoded::NoPalette | Decoded::Missing => {}
            }
        }
    }
    None
}

/// The strip's width and height in pixels, palette row included.
fn size(lock: Lock) -> (u32, u32) {
    (COLS as u32 * lock.block, (ROWS as u32 + 1) * lock.block)
}

/// A rectangle of a picture, in pixels: left, top, width, height.
type Area = (u32, u32, u32, u32);

/// The text block's rectangle in a picture with the strip at `lock`. The addon gives it
/// in game pixels from the strip's top-left corner, and draws the strip with blocks of 2.
/// What would lie off the picture's top or left is cut.
fn beside(lock: Lock, [left, top, width, height]: [f32; 4]) -> Area {
    let captured = lock.block as f32 / 2.0; // captured pixels per game pixel
    let (x0, y0) = (lock.x as f32 + left * captured, lock.y as f32 + top * captured);
    let (x1, y1) = (x0 + width * captured, y0 + height * captured);
    let (x0, y0) = (x0.floor().max(0.0) as u32, y0.floor().max(0.0) as u32);
    (x0, y0, (x1.ceil().max(0.0) as u32).saturating_sub(x0), (y1.ceil().max(0.0) as u32).saturating_sub(y0))
}

/// The rectangle that holds a strip found at `lock` and the text block beside it, if the
/// addon has said where that is.
fn area(lock: Lock, text_block: Option<TextBlock>) -> Area {
    let (w, h) = size(lock);
    let (mut x0, mut y0, mut x1, mut y1) = (lock.x, lock.y, lock.x + w, lock.y + h);
    if let Some((x, y, w, h)) = text_block.map(|block| beside(lock, block.rect)) {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
    }
    (x0, y0, x1 - x0, y1 - y0)
}

/// The capture rectangle, in the monitor's points, that holds a rectangle of
/// a full capture taken in pixels. macOS takes regions in points
/// but captures in pixels, so on a HiDPI display (scale 2) the pixel
/// coordinates must be halved; one point of margin absorbs the rounding.
fn region_in_points((x, y, w, h): Area, scale: f32, max_w: u32, max_h: u32) -> Option<Area> {
    let x0 = (x as f32 / scale).floor() as u32;
    let y0 = (y as f32 / scale).floor() as u32;
    let x1 = (((x + w) as f32 / scale).ceil() as u32 + 1).min(max_w);
    let y1 = (((y + h) as f32 / scale).ceil() as u32 + 1).min(max_h);
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// What one look at a strip found earlier gave.
struct Look {
    decoded: Decoded,
    /// What was captured, and where the strip is in it if it is there, for a picture and
    /// a diagnosis of a strip that cannot be read.
    seen: Option<(RgbaImage, Option<Lock>)>,
    /// What the text block shows, if it is up.
    shown: Option<block::Shown>,
}

/// Reads the strip's own rectangle once it has been found, and with it the text block's,
/// once the addon has said where that is.
fn read_locked(monitor: &Monitor, lock: Lock, text_block: Option<TextBlock>) -> Look {
    let scale = if cfg!(target_os = "macos") {
        monitor.scale_factor().unwrap_or(1.0).max(1.0)
    } else {
        1.0
    };
    let (x, y, w, h) = area(lock, text_block);
    let max_w = monitor.width().unwrap_or(u32::MAX);
    let max_h = monitor.height().unwrap_or(u32::MAX);
    let (region, known) = if scale == 1.0 {
        let region = (x, y, w.min(max_w.saturating_sub(x)), h.min(max_h.saturating_sub(y)));
        (Some(region), Some(Lock { x: lock.x - x, y: lock.y - y, block: lock.block }))
    } else {
        (region_in_points((x, y, w, h), scale, max_w, max_h), None)
    };
    let Some(Ok(img)) = region.map(|(x, y, w, h)| monitor.capture_region(x, y, w, h)) else {
        return Look { decoded: Decoded::Missing, seen: None, shown: None };
    };
    // A capture asked for in points comes back in pixels; finding the strip again
    // inside it is cheap and avoids redoing the rounding.
    let at = known.or_else(|| find(&img));
    let decoded = at.map_or(Decoded::Missing, |at| decode(&img, at));
    let shown = at.zip(text_block).and_then(|(at, block)| {
        let (x, y, w, h) = beside(at, block.rect);
        // The strip's blocks are two game pixels a side.
        block::read(&xcap::image::imageops::crop_imm(&img, x, y, w, h).to_image(), (at.block * block.pixels / 2).max(1))
    });
    Look { decoded, seen: Some((img, at)), shown }
}

/// Puts a chat line in the overlay and, if it is to be translated or explained, in the
/// queue for that. `id` is the next line's number in the overlay, and is counted on.
fn show(id: &mut u64, line: ChatLine, handling: Handling, jobs: &Sender<Job>, asked: &Sender<Job>, ui: &UiSender) {
    let (event, job) = crate::worker::chat_line(*id, line, handling);
    *id += 1;
    ui.send(event);
    // A line the player asked for does not wait behind the chat.
    let queue = if handling.asked() { asked } else { jobs };
    if let Some(job) = job {
        let _ = queue.send(job);
    }
}


/// Polls the screen: a full scan about once a second until the strip turns
/// up, then only the strip's own rectangle several times a second.
///
/// Set NAIMASPEAK_DUMP=1 to save each full scan as nai-ma-speak-capture-<n>.png
/// in the working directory and log what was captured, for `--decode`.
/// `jobs` is the queue for chat lines as they come, `asked` the one for what the player
/// asks for and waits on.
/// How long the strip may go unread before the Status tab says so. A frame caught while
/// the game is drawing the next one fails its check, and the read after it succeeds.
const UNREADABLE_AFTER: Duration = Duration::from_secs(2);

/// How many line numbers are remembered; the addon repeats far fewer lines than this.
const HAD_MOST: usize = 2000;

/// For how many lines what the text block showed is remembered.
const FILLED_MOST: usize = 200;

/// The chat lines had, by their numbers, and what the text block has shown to go in the
/// holes of which line. A line and what goes in its holes come by different ways, either
/// one first.
#[derive(Default)]
struct Chat {
    /// For dropping the addon's repeats: the lines shown before a restart, then each one
    /// as it comes.
    had: BTreeMap<u64, (ChatLine, Handling)>,
    filled: BTreeMap<u64, Vec<String>>,
    /// The lines that may repeat the one numbered before them, until the text block has
    /// shown both and so told.
    untold: BTreeSet<u64>,
}

impl Chat {
    /// Takes a line off the strip and gives it as it is to be shown now, if it is: with
    /// what the text block has shown for it, or with its holes. Not one had already: a
    /// number that comes again with another line is that line worded anew (the game has
    /// since named a link in it) and takes its place, but a line with holes is a line's
    /// first wording, and does not take the place of one had since or shown before a
    /// restart. Nor yet a line that may repeat the one before it.
    fn line(&mut self, line: ChatLine, handling: Handling, may_repeat: bool) -> Option<ChatLine> {
        let Some(number) = line.number else { return Some(line) };
        if self.had.get(&number).is_some_and(|(known, _)| *known == line || line.has_holes()) {
            return None;
        }
        self.had.insert(number, (line.clone(), handling));
        while self.had.len() > HAD_MOST {
            if let Some((oldest, _)) = self.had.pop_first() {
                self.untold.remove(&oldest);
            }
        }
        if may_repeat {
            self.untold.insert(number);
            return self.told(number).map(|(line, _)| line);
        }
        Some(line.filled(self.filled.get(&number).map_or(&[], Vec::as_slice)))
    }

    /// A line that may repeat the one before it, once the text block has shown both: the
    /// line to show, or none if the two read the same. That one is another chat window's
    /// copy of a line had, and is kept as read, never to be shown.
    fn told(&mut self, number: u64) -> Option<(ChatLine, Handling)> {
        let (parts, before) = (self.filled.get(&number)?, self.filled.get(&number.checked_sub(1)?)?);
        let (line, handling) = self.had.get_mut(&number)?;
        self.untold.remove(&number);
        *line = line.filled(parts);
        if parts == before {
            crate::diag::log(format!("text block: line {number} reads as the one before it, another chat window's copy, and is dropped"));
            return None;
        }
        Some((line.clone(), *handling))
    }

    /// Whether a reading of the text block tells more than was read for its line before.
    /// The block shows a line the same each time, and a reading leaves out what something
    /// was drawn over just then: the one with the most characters is the best.
    fn news(&self, shown: &block::Shown) -> bool {
        let length = |parts: &[String]| parts.iter().map(|part| part.chars().count()).sum::<usize>();
        self.filled.get(&shown.number).is_none_or(|had| length(had) < length(&shown.parts))
    }

    /// Whether a line had waits for what the text block shows for it.
    fn misses(&self, number: u64) -> bool {
        self.had.get(&number).is_some_and(|(line, _)| line.has_holes())
    }

    /// Takes what the text block shows for a line and gives the lines that can now be
    /// shown: that line with its holes filled, if it has come, and the next if it waited
    /// to be told from this one.
    fn read(&mut self, shown: block::Shown) -> Vec<(ChatLine, Handling)> {
        let number = shown.number;
        let mut lines = Vec::new();
        if !self.untold.contains(&number) {
            lines.extend(self.had.get(&number).filter(|(line, _)| line.has_holes()).map(|(line, handling)| (line.filled(&shown.parts), *handling)));
        }
        self.filled.insert(number, shown.parts);
        while self.filled.len() > FILLED_MOST {
            self.filled.pop_first();
        }
        for number in [number, number + 1] {
            if self.untold.contains(&number) {
                lines.extend(self.told(number));
            }
        }
        lines
    }
}

/// Sets the Status tab's line about the strip, unless it says that already.
/// What the Status tab says while no strip is on any screen.
pub const LOOKING: &str = "Looking for the pixel block. In game, type /tr /test.";

/// What the Status tab says of the text block until the addon has shown it.
pub const BLOCK_UNUSED: &str = "Not shown by the addon yet";

/// What the Status tab says of the text block, and what the report says: where it is, how
/// many texts were read from it, for which line the last was and whether that filled the
/// line, and how many lines still miss text.
fn block_note([left, top, width, height]: [f32; 4], read: u64, last: Option<(u64, bool)>, waiting: usize) -> (String, String) {
    let status = match (read, waiting) {
        (0, _) => "Shown by the addon, not read yet".to_string(),
        (_, 0) => "Reading the text block".to_string(),
        (_, waiting) => format!("Reading the text block; {waiting} lines wait for their text"),
    };
    let last = match last {
        None => "nothing read from it yet".to_string(),
        Some((number, true)) => format!("{read} texts read, the last for line {number}, which it filled"),
        Some((number, false)) => format!("{read} texts read, the last for line {number}, which has not come or misses no text"),
    };
    (status, format!("{width}x{height} game pixels at {left},{top} from the pixel block; {last}; {waiting} lines miss text"))
}

fn tell(ui: &UiSender, told: &mut String, text: String) {
    if *told != text {
        crate::diag::log(format!("strip: {text}"));
        ui.send(UiEvent::Strip(text.clone()));
        *told = text;
    }
}

/// `restored` is how far back, in minutes, the lines the overlay starts with go.
pub fn spawn(jobs: Sender<Job>, asked: Sender<Job>, ui: UiSender, restored: u64) {
    thread::spawn(move || {
        let mut locked: Option<(usize, Lock)> = None;
        let mut last_seen: Option<(u8, u16)> = None;
        let mut next_line: u64 = 1;
        let restored = crate::backlog::load(restored).into_iter().filter_map(|kept| Some((kept.line.number?, (kept.line, Handling::Show))));
        let mut chat = Chat { had: restored.collect(), ..Chat::default() };
        // Where the addon's text block is, once it has said.
        let mut text_block: Option<TextBlock> = None;
        // The last line of an earlier run: what such lines miss, the game shows no more.
        let restored_last = chat.had.keys().next_back().copied();
        // For the Status tab: how many texts were read, and the last one's line and
        // whether it filled that line.
        let (mut read, mut last_read): (u64, Option<(u64, bool)>) = (0, None);
        let mut block_told = String::new();
        let mut last_good = Instant::now();
        let mut unread_since: Option<Instant> = None;
        let mut told = String::new();
        let mut said_capture_error = false;
        let dump = std::env::var_os("NAIMASPEAK_DUMP").is_some();
        let mut pictured = false;
        // The system's question comes once the companion's window is up, or the window
        // would cover it.
        #[cfg(target_os = "macos")]
        if !crate::permission::granted() {
            thread::sleep(Duration::from_secs(2));
            crate::permission::renew();
        }

        loop {
            let monitors = match Monitor::all() {
                Ok(m) => m,
                Err(e) => {
                    ui.send(UiEvent::Status(format!("Screen capture unavailable: {e}")));
                    thread::sleep(Duration::from_secs(5));
                    continue;
                }
            };

            let Some((index, lock)) = locked else {
                tell(&ui, &mut told, LOOKING.into());
                for (index, monitor) in monitors.iter().enumerate() {
                    let img = match monitor.capture_image() {
                        Ok(img) => img,
                        Err(e) => {
                            // Used to be skipped silently, which looks exactly
                            // like "no strip on screen".
                            if !said_capture_error {
                                tell(&ui, &mut told, format!("Screen {} capture failed: {e}", index + 1));
                                said_capture_error = true;
                            }
                            continue;
                        }
                    };
                    if dump {
                        let path = format!("nai-ma-speak-capture-{}.png", index + 1);
                        eprintln!(
                            "screen {}: {}x{} points, scale {}, captured {}x{} px, saved to {path}",
                            index + 1,
                            monitor.width().unwrap_or(0),
                            monitor.height().unwrap_or(0),
                            monitor.scale_factor().unwrap_or(0.0),
                            img.width(),
                            img.height()
                        );
                        if let Err(e) = img.save(&path) {
                            eprintln!("could not save {path}: {e}");
                        }
                    }
                    if let Some(lock) = find(&img) {
                        crate::diag::log(format!(
                            "strip: found on screen {} at {},{} with {} px blocks; the screen is {}x{} points at scale {}, captured as {}x{} px",
                            index + 1,
                            lock.x,
                            lock.y,
                            lock.block,
                            monitor.width().unwrap_or(0),
                            monitor.height().unwrap_or(0),
                            monitor.scale_factor().unwrap_or(0.0),
                            img.width(),
                            img.height()
                        ));
                        locked = Some((index, lock));
                        last_good = Instant::now();
                        unread_since = None;
                        break;
                    }
                }
                if locked.is_none() {
                    thread::sleep(Duration::from_millis(1000));
                }
                continue;
            };

            let Some(monitor) = monitors.get(index) else {
                locked = None;
                continue;
            };
            let place = format!("on screen {} at {},{}", index + 1, lock.x, lock.y);
            // Finding the strip takes its three sync blocks; reading it takes every block.
            let Look { decoded, seen, shown } = read_locked(monitor, lock, text_block);
            if let Some(shown) = shown.filter(|shown| chat.news(shown)) {
                let missing = chat.misses(shown.number);
                // The log names the line and counts; never the chat.
                crate::diag::log(format!("text block: read {} parts for line {}, which {}", shown.parts.len(), shown.number, if missing { "they fill" } else { "has not come or misses no text" }));
                read += 1;
                last_read = Some((shown.number, missing));
                for (line, handling) in chat.read(shown) {
                    show(&mut next_line, line, handling, &jobs, &asked, &ui);
                }
            }
            // Once the strip has stayed unreadable a while, what was captured at its place
            // is kept for the report and what its colors look like is logged, once. The
            // log lines name colors and counts, never the chat.
            let mut unreadable = |why: &str| {
                let since = *unread_since.get_or_insert_with(Instant::now);
                if since.elapsed() <= UNREADABLE_AFTER {
                    return;
                }
                let found = seen.as_ref().and_then(|(img, at)| Some((img, (*at)?)));
                let cause = found.and_then(|(img, at)| likely_cause(img, at));
                tell(&ui, &mut told, format!("Found the pixel block {place}, but cannot read it: {}", cause.unwrap_or(why)));
                if let (false, Some((img, _))) = (pictured, &seen) {
                    pictured = true;
                    crate::diag::keep_strip(img);
                    for line in found.map(|(img, at)| diagnose(img, at)).unwrap_or_default() {
                        crate::diag::log(format!("strip diagnosis: {line}"));
                    }
                }
            };
            match decoded {
                Decoded::Frame(frame) => {
                    last_good = Instant::now();
                    unread_since = None;
                    tell(&ui, &mut told, format!("Reading the pixel block {place}"));
                    if last_seen != Some((frame.seq, frame.checksum)) {
                        // The first frame after locking may be an old line; it is
                        // still new to the overlay, so it is shown too.
                        let first = last_seen.is_none();
                        last_seen = Some((frame.seq, frame.checksum));
                        for message in frame.text.split('\n').filter_map(protocol::parse) {
                            match message {
                                Message::Windows(windows) => {
                                    let scale = if cfg!(target_os = "macos") {
                                        monitor.scale_factor().unwrap_or(1.0).max(1.0)
                                    } else {
                                        1.0
                                    };
                                    let picture = crate::layout::Picture {
                                        monitor: (monitor.x().unwrap_or(0) as f32, monitor.y().unwrap_or(0) as f32),
                                        scale,
                                        strip: (lock.x as f32, lock.y as f32),
                                        block: lock.block as f32,
                                    };
                                    let windows = windows.iter().map(|window| picture.on_screen(window)).collect();
                                    ui.send(UiEvent::ChatWindows(windows));
                                }
                                // A command still on the strip when the companion starts was
                                // given before it was watching, perhaps long ago.
                                Message::Command(_) if first => {}
                                Message::Command(command) => ui.send(UiEvent::Command(command)),
                                Message::Wheel { name, count } => ui.send(UiEvent::Wheel { name, count }),
                                Message::TextBlock(block) => {
                                    if text_block != Some(block) {
                                        let [left, top, width, height] = block.rect;
                                        crate::diag::log(format!("text block: {width}x{height} game pixels at {left},{top} from the strip, glyphs in blocks of {}", block.pixels));
                                    }
                                    text_block = Some(block);
                                }
                                Message::Version { addon, character } => {
                                    ui.send(UiEvent::AddonVersion(addon));
                                    ui.send(UiEvent::Character(character));
                                }
                                Message::Chat { line, handling, may_repeat } => {
                                    let holes = line.has_holes();
                                    let Some(line) = chat.line(line, handling, may_repeat) else { continue };
                                    if let Some(last) = last_read.as_mut().filter(|last| line.number == Some(last.0)) {
                                        last.1 = holes;
                                    }
                                    show(&mut next_line, line, handling, &jobs, &asked, &ui);
                                }
                            }
                        }
                    }
                }
                Decoded::Corrupt => unreadable("its frames fail their check. Run the companion with --decode on a screenshot to see more."),
                Decoded::NoPalette => unreadable("it has no palette row. Update the addon to the companion's version, then /reload."),
                Decoded::Missing => {
                    // Hidden UI, a loading screen, or the window moved.
                    if last_good.elapsed() > Duration::from_secs(3) {
                        crate::diag::log("strip: lost, no frame read at its place for 3 s");
                        locked = None;
                    }
                }
            }
            if let Some(block) = text_block {
                let came = chat.had.range(restored_last.map_or(0, |last| last + 1)..);
                let waiting = came.filter(|(number, (line, _))| line.has_holes() && !chat.filled.contains_key(number)).count();
                let (status, detail) = block_note(block.rect, read, last_read, waiting);
                if detail != block_told {
                    ui.send(UiEvent::TextBlock { status, detail: detail.clone() });
                    block_told = detail;
                }
            }
            thread::sleep(Duration::from_millis(80));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use xcap::image::Rgba;

    /// A strip line read into `chat`: what is shown for it, as plain text.
    fn strip_line(chat: &mut Chat, text: &str) -> Option<String> {
        let Some(Message::Chat { line, handling, may_repeat }) = protocol::parse(text) else { panic!("{text}") };
        chat.line(line, handling, may_repeat).map(|line| crate::markup::plain(&line.prefix) + &crate::markup::plain(&line.body))
    }

    /// What the text block shows for a line, read into `chat`: the lines shown for it, as plain text.
    fn block_text(chat: &mut Chat, number: u64, text: &str) -> Vec<String> {
        let lines = chat.read(block::Shown { number, parts: vec![text.to_string()] });
        lines.iter().map(|(line, _)| crate::markup::plain(&line.prefix) + &crate::markup::plain(&line.body)).collect()
    }

    /// A chat window's hidden line as the addon sends it: one hole, marked or not as one
    /// that may repeat the line before.
    fn hidden(kind: u8, number: u64) -> String {
        format!("{kind}\t\t\u{fffc}\tffffff\t\t{number}")
    }

    #[test]
    fn a_line_and_what_fills_its_holes_come_in_either_order() {
        let mut chat = Chat::default();
        assert_eq!(strip_line(&mut chat, &hidden(1, 10)).as_deref(), Some("\u{fffc}"), "shown with its hole until the text block is read");
        assert_eq!(strip_line(&mut chat, &hidden(1, 10)), None, "the addon's repeat of it is dropped");
        assert!(chat.misses(10));
        assert_eq!(block_text(&mut chat, 10, "[Party] [Nors Darkraven]: 副本缺補"), ["[Party] [Nors Darkraven]: 副本缺補"]);
        assert_eq!(block_text(&mut chat, 11, "[Guild] [Nors Darkraven]: 來"), [""; 0], "its line has not come");
        assert_eq!(strip_line(&mut chat, &hidden(1, 11)).as_deref(), Some("[Guild] [Nors Darkraven]: 來"));
        // A line read whole takes the place of the one with holes, which does not come back.
        assert_eq!(strip_line(&mut chat, "1\t[Party] [Nors Darkraven]: \t副本缺補\tffffff\tNors Darkraven\t10").as_deref(), Some("[Party] [Nors Darkraven]: 副本缺補"));
        assert_eq!(strip_line(&mut chat, &hidden(1, 10)), None);
        assert_eq!(strip_line(&mut chat, "T\t\t缺坦\tffffff").as_deref(), Some("缺坦"), "a line asked for has no number and is always shown");
        // The mouse pointer over the text block hides some of it from one reading.
        let reading = |text: &str| block::Shown { number: 12, parts: vec![text.to_string()] };
        assert!(chat.news(&reading("[Guild] [Nors Darkraven]: 集打旗")));
        strip_line(&mut chat, &hidden(1, 12));
        block_text(&mut chat, 12, "[Guild] [Nors Darkraven]: 集打旗");
        assert!(!chat.news(&reading("[Guild] [Nors Darkraven]: 集打旗")) && !chat.news(&reading("[Guild] [Nors Darkraven]: 集打")));
        assert!(chat.news(&reading("[Guild] [Nors Darkraven]: 集合打旗")));
        assert_eq!(block_text(&mut chat, 12, "[Guild] [Nors Darkraven]: 集合打旗"), ["[Guild] [Nors Darkraven]: 集合打旗"], "the fuller reading takes its place");
    }

    /// Two chat windows that show the same hidden line each send it; the addon cannot
    /// compare them, and marks the second.
    #[test]
    fn a_hidden_line_that_reads_as_the_one_before_is_another_window_s_copy() {
        let (said, other) = ("[Instance] [Nors Darkraven]: 集合", "[Instance] [Nors Darkraven]: 打旗");
        // Lines first, then their texts in the order the addon shows them.
        let mut chat = Chat::default();
        assert_eq!(strip_line(&mut chat, &hidden(1, 20)).as_deref(), Some("\u{fffc}"));
        assert_eq!(strip_line(&mut chat, &hidden(2, 21)), None, "not shown until it is told from the one before");
        assert_eq!(block_text(&mut chat, 20, said), [said]);
        assert_eq!(block_text(&mut chat, 21, said), [""; 0], "the copy is dropped");
        assert_eq!(strip_line(&mut chat, &hidden(2, 21)), None, "and stays so when the addon repeats it");
        assert_eq!(block_text(&mut chat, 21, other), [""; 0], "whatever is read for it later");
        assert!(!chat.misses(21), "nor does it count as waiting for the text block");
        // The texts first, the newer one before the older, as when both wait for the block.
        let mut chat = Chat::default();
        assert_eq!(block_text(&mut chat, 21, said), [""; 0]);
        assert_eq!(block_text(&mut chat, 20, said), [""; 0]);
        assert_eq!(strip_line(&mut chat, &hidden(1, 20)).as_deref(), Some(said));
        assert_eq!(strip_line(&mut chat, &hidden(2, 21)), None);
        // The copy's text read before the first line's.
        let mut chat = Chat::default();
        strip_line(&mut chat, &hidden(1, 20));
        strip_line(&mut chat, &hidden(2, 21));
        assert_eq!(block_text(&mut chat, 21, said), [""; 0], "waits for the line before");
        assert_eq!(block_text(&mut chat, 20, said), [said]);
        // Another line said in the same instant, which only the second window shows.
        let mut chat = Chat::default();
        strip_line(&mut chat, &hidden(1, 20));
        strip_line(&mut chat, &hidden(2, 21));
        assert_eq!(block_text(&mut chat, 21, other), [""; 0]);
        assert_eq!(block_text(&mut chat, 20, said), [said, other], "both are shown once both are read");
        assert_eq!(strip_line(&mut chat, &hidden(2, 21)), None);
        // Three windows: each copy is compared with the one before it, dropped or not.
        let mut chat = Chat::default();
        (20..23).for_each(|number| drop(strip_line(&mut chat, &hidden(if number == 20 { 1 } else { 2 }, number))));
        assert_eq!((20..23).flat_map(|number| block_text(&mut chat, number, said)).collect::<Vec<_>>(), [said]);
    }

    /// Rust copy of Strip.lua's encoder with the palette row after the frame, for tests only.
    fn encode(seq: u8, text: &str) -> Vec<u8> {
        let mut bytes = vec![seq, (text.len() >> 8) as u8, text.len() as u8];
        bytes.extend_from_slice(text.as_bytes());
        let sum = fletcher16(&bytes);
        bytes.extend_from_slice(&[(sum >> 8) as u8, sum as u8]);
        let mut symbols = SYNC.to_vec();
        for chunk in bytes.chunks(3) {
            let v = (chunk[0] as u32) << 16
                | (*chunk.get(1).unwrap_or(&0) as u32) << 8
                | *chunk.get(2).unwrap_or(&0) as u32;
            symbols.extend_from_slice(&[(v >> 18) as u8 & 63, (v >> 12) as u8 & 63, (v >> 6) as u8 & 63, v as u8 & 63]);
        }
        symbols.resize(COLS * ROWS, 0);
        symbols.extend(0..COLS as u8);
        symbols
    }

    fn paint(symbols: &[u8], at: (u32, u32), block: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(800, 200, Rgba([30, 30, 40, 255]));
        for (i, s) in symbols.iter().enumerate() {
            let (r, g, b) = ((s >> 4) & 3, (s >> 2) & 3, s & 3);
            for dy in 0..block {
                for dx in 0..block {
                    let x = at.0 + (i % COLS) as u32 * block + dx;
                    let y = at.1 + (i / COLS) as u32 * block + dy;
                    // A small color shift, as a display pipeline might add.
                    img.put_pixel(x, y, Rgba([(r * 85).saturating_add(6), (g * 85).saturating_sub(5), b * 85, 255]));
                }
            }
        }
        img
    }

    #[test]
    fn finds_and_decodes() {
        let text = "7\t[Party] Lili\t副本缺T 速来";
        let img = paint(&encode(42, text), (37, 11), 4);
        let lock = find(&img).expect("strip found");
        assert_eq!(lock, Lock { x: 37, y: 11, block: 4 });
        match decode(&img, lock) {
            Decoded::Frame(f) => {
                assert_eq!(f.seq, 42);
                assert_eq!(f.text, text);
            }
            other => panic!("{other:?}"),
        }
    }

    /// What macOS does on a scale-2 display: full and region captures both
    /// come back in pixels, but regions are requested in points.
    #[test]
    fn rereads_the_strip_through_a_hidpi_region() {
        let text = "7\t[Party] Lili\t副本缺補 密我";
        let full = paint(&encode(9, text), (0, 51), 4);
        let lock = find(&full).expect("strip found in the full capture");
        let (x, y, w, h) = region_in_points(area(lock, None), 2.0, 400, 100).expect("region");
        let region = xcap::image::imageops::crop_imm(&full, x * 2, y * 2, w * 2, h * 2).to_image();
        let found = find(&region).expect("strip found in the region capture");
        assert!(matches!(decode(&region, found), Decoded::Frame(f) if f.text == text));
    }

    /// The addon places the text block by the strip's corner, in game pixels, of which a
    /// block of the strip is two.
    #[test]
    fn finds_the_text_block_by_the_strip() {
        let below = [0.0, 22.0, 832.0, 84.0];
        let lock = Lock { x: 100, y: 50, block: 2 };
        assert_eq!(beside(lock, below), (100, 72, 832, 84));
        assert_eq!(area(lock, Some(TextBlock { rect: below, pixels: 2 })), (100, 50, 832, 106));
        assert_eq!(area(lock, None), (100, 50, 128, 18));
        // A strip in the bottom right corner of a picture twice the game's size: the
        // block is above it, its right edge in line with the strip's.
        let lock = Lock { x: 3000, y: 2000, block: 4 };
        let above = [-704.0, -88.0, 832.0, 84.0];
        assert_eq!(beside(lock, above), (1592, 1824, 1664, 168));
        assert_eq!(area(lock, Some(TextBlock { rect: above, pixels: 1 })), (1592, 1824, 1664, 212));
        // What would lie off the picture is cut.
        assert_eq!(beside(Lock { x: 10, y: 10, block: 2 }, above), (0, 0, 138, 6));
    }

    #[test]
    fn region_stays_on_screen() {
        // Bottom-right corner of a 1920x1080-point screen at scale 2.
        let lock = Lock { x: 3584, y: 2128, block: 4 };
        let (x, y, w, h) = region_in_points(area(lock, None), 2.0, 1920, 1080).expect("region");
        assert!(x + w <= 1920 && y + h <= 1080, "{x},{y} {w}x{h}");
    }

    /// What a MacBook's own screen did to the colors, about: the channels mixed into
    /// each other and the middle levels raised (85 and 170 came back near 109 and 187).
    fn through_a_display(img: &RgbaImage) -> RgbaImage {
        let bent = |v: u8| (v as f32 / 255.0).powf(0.78);
        let mut seen = img.clone();
        for pixel in seen.pixels_mut() {
            let [r, g, b] = [bent(pixel[0]), bent(pixel[1]), bent(pixel[2])];
            let mixed = [0.92 * r + 0.06 * g + 0.02 * b, 0.2 * r + 0.78 * g + 0.02 * b, 0.03 * g + 0.97 * b];
            *pixel = Rgba([(mixed[0] * 255.0) as u8, (mixed[1] * 255.0) as u8, (mixed[2] * 255.0) as u8, 255]);
        }
        seen
    }

    /// Every channel scaled by `gain` and clipped at white.
    fn scaled(img: &RgbaImage, gain: f32) -> RgbaImage {
        let mut seen = img.clone();
        for pixel in seen.pixels_mut() {
            for c in 0..3 {
                pixel[c] = (pixel[c] as f32 * gain).min(255.0) as u8;
            }
        }
        seen
    }

    /// The game's HDR output as a capture saw it on Windows: 85 came back as 149, and
    /// 170 and 255 both as 255. Drawn at full brightness the strip cannot be read; drawn
    /// at half, as Strip.lua does, it can, brightened or not.
    #[test]
    fn reads_the_dimmed_strip_through_hdr() {
        let text = "7\t[Party] 奶媽\t副本缺補 密我";
        let full = paint(&encode(5, text), (0, 0), 4);
        let lock = Lock { x: 0, y: 0, block: 4 };
        assert_eq!(decode(&scaled(&full, 1.75), lock), Decoded::Corrupt);
        let dimmed = scaled(&full, 0.5);
        for gain in [1.0, 1.75, 2.0] {
            let seen = scaled(&dimmed, gain);
            assert_eq!(find(&seen), Some(lock), "gain {gain}");
            assert!(matches!(decode(&seen, lock), Decoded::Frame(f) if f.text == text), "gain {gain}");
        }
    }

    /// The strip as the addon draws it: blocks of 2 pixels at half brightness, seen
    /// through a display's color profile and through HDR's brightening.
    #[test]
    fn reads_the_small_dimmed_strip() {
        let text = "7\t[Party] 奶媽\t副本缺補 密我";
        let at = (0, 0);
        let drawn = scaled(&paint(&encode(9, text), at, 2), 0.5);
        for seen in [through_a_display(&drawn), scaled(&drawn, 1.75)] {
            let lock = find(&seen).expect("strip found");
            assert_eq!(lock, Lock { x: at.0, y: at.1, block: 2 });
            assert!(matches!(decode(&seen, lock), Decoded::Frame(f) if f.text == text));
        }
    }

    #[test]
    fn reads_colors_the_display_changed() {
        let text = "7\t[Party] Lili\t副本缺T 速来";
        let img = through_a_display(&paint(&encode(3, text), (0, 56), 4));
        let lock = find(&img).expect("strip found");
        assert!(matches!(decode(&img, lock), Decoded::Frame(f) if f.text == text));
    }

    /// A capture of the strip on a MacBook's own screen, whose color profile turns
    /// magenta (255, 0, 255) into (234, 51, 247).
    #[test]
    fn reads_a_capture_of_a_real_screen() {
        let bytes = include_bytes!("../tests/fixtures/macbook-screen.png");
        let img = xcap::image::load_from_memory(bytes).expect("fixture").to_rgba8();
        let lock = find(&img).expect("strip found");
        match decode(&img, lock) {
            Decoded::Frame(frame) => {
                assert!(frame.text.starts_with("0\t\tChanged Channel: [1. General - Alterac Mountains]"), "{}", frame.text)
            }
            other => panic!("{other:?}"),
        }
    }

    /// The frame's first data block can look like the yellow sync block before it.
    #[test]
    fn measures_blocks_when_the_data_starts_like_a_sync_block() {
        let mut symbols = encode(3, "1\tA\t你好");
        symbols[3] = 60;
        let img = paint(&symbols, (0, 58), 4);
        assert_eq!(find(&img).map(|lock| lock.block), Some(4));
    }

    #[test]
    fn tells_a_strip_without_its_palette() {
        let symbols = encode(3, "1\tA\t你好");
        let img = paint(&symbols[..COLS * ROWS], (0, 0), 4);
        assert_eq!(decode(&img, Lock { x: 0, y: 0, block: 4 }), Decoded::NoPalette);
    }

    /// Three pixels in the sync colors turn up in the game's scenery; they are no strip.
    #[test]
    fn takes_no_scenery_for_a_strip() {
        let symbols = encode(3, "1\tA\t你好");
        // The sync blocks and what follows, but no palette row under them.
        let scenery = paint(&symbols[..COLS * ROWS], (120, 40), 1);
        assert_eq!(find(&scenery), None);
        // A strip from before the palette is still told, to ask for the addon's update.
        let old = paint(&symbols[..COLS * ROWS], (120, 40), 4);
        assert_eq!(find(&old).map(|lock| lock.block), Some(4));
        // A row under the frame that is not the 64 colors in order is no palette.
        let mut wrong = symbols.clone();
        wrong[COLS * ROWS + 20] = 63;
        let img = paint(&wrong, (0, 0), 2);
        assert_eq!((find(&img), decode(&img, Lock { x: 0, y: 0, block: 2 })), (None, Decoded::NoPalette));
    }

    /// Sharpening or scaling blends a block's edge pixels with what is beside it, and
    /// dithering or noise can change any single pixel: each block's border is mixed with
    /// gray, and the pixel at its center, the one a block used to be read at, is wrong.
    #[test]
    fn reads_blocks_with_blended_edges_and_a_noisy_pixel() {
        let text = "7\t[Party] Lili\t副本缺T 速来";
        let (at, block) = ((0, 40), 4);
        let mut img = paint(&encode(5, text), at, block);
        for i in 0..COLS * (ROWS + 1) {
            let (x0, y0) = (at.0 + (i % COLS) as u32 * block, at.1 + (i / COLS) as u32 * block);
            for dy in 0..block {
                for dx in 0..block {
                    let p = img.get_pixel_mut(x0 + dx, y0 + dy);
                    if dx == 0 || dy == 0 || dx == block - 1 || dy == block - 1 {
                        for c in 0..3 {
                            p[c] = ((p[c] as u16 + 128) / 2) as u8;
                        }
                    }
                }
            }
            let noisy = img.get_pixel_mut(x0 + block / 2, y0 + block / 2);
            noisy.0 = [noisy[0] ^ 0x60, noisy[1] ^ 0x60, noisy[2] ^ 0x60, 255];
        }
        let lock = Lock { x: at.0, y: at.1, block };
        assert!(matches!(decode(&img, lock), Decoded::Frame(f) if f.text == text));
    }

    /// Two of the four levels squashed into one, as HDR or extreme brightness can do: the
    /// strip cannot be read, and the diagnosis and the Status line say why.
    #[test]
    fn names_levels_that_collapsed() {
        let mut img = paint(&encode(5, "1\tA\t你好嗎"), (0, 0), 4);
        for pixel in img.pixels_mut() {
            for c in 0..3 {
                if (150..=200).contains(&pixel[c]) {
                    pixel[c] = 250;
                }
            }
        }
        let lock = Lock { x: 0, y: 0, block: 4 };
        assert_eq!(decode(&img, lock), Decoded::Corrupt);
        assert!(likely_cause(&img, lock).is_some());
        let lines = diagnose(&img, lock);
        assert!(lines.iter().any(|l| l.contains("too close to tell apart")), "{lines:?}");
    }

    #[test]
    fn diagnoses_a_good_strip_without_complaint() {
        let img = paint(&encode(5, "1\tA\t你好嗎"), (0, 0), 4);
        let lock = Lock { x: 0, y: 0, block: 4 };
        assert_eq!(likely_cause(&img, lock), None);
        let lines = diagnose(&img, lock);
        assert!(lines.last().is_some_and(|l| l.contains("a good frame")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("0 of ")), "{lines:?}");
    }

    #[test]
    fn rejects_damaged_frame() {
        let mut symbols = encode(1, "1\tA\t你好");
        symbols[10] ^= 1;
        let img = paint(&symbols, (0, 0), 3);
        assert_eq!(decode(&img, Lock { x: 0, y: 0, block: 3 }), Decoded::Corrupt);
    }
}
