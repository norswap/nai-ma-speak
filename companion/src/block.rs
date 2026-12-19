//! Reads the addon's text block off the screen: chat the game keeps from addons, which
//! the addon has the game draw beside the pixel strip for a moment (see
//! addon/NaiMaSpeak/Block.lua). It is drawn in the code font (tools/codefont.py), in
//! which a character's glyph spells its code point in blocks as large as the strip's,
//! so it is read exactly. A glyph is 6 by 6 blocks:
//!
//! ```text
//!     B d d d d .     B: the bar, lit in every glyph, by which a glyph is found
//!     B d d d d .     d: the code point's 16 bits, highest first, row by row
//!     B d d d d .     c: two check bits for the high byte, then two for the low byte
//!     B d d d d .     .: always dark, the gap to the next glyph and the next row
//!     . c c c c .
//!     . . . . . .
//! ```
//!
//! The block shows a start character, the number of a chat line in three characters,
//! then, each after a hole character, the stretches of text that go in that line's holes,
//! then an end character. The game wraps it into rows no wider than the block.
//! Around the text the game's own picture shows, right up to the glyphs, and a shape in
//! it may pass for a glyph; only what reads as all of that, from start to end, is taken
//! for the block's text.
//!
//! The game draws an icon that is in the text (a raid marker, say) as a picture among
//! the glyphs. What is no glyph is passed over, and the text read without it; so is a
//! glyph with something drawn over it, the mouse pointer or an icon higher than its row.
//! The reading with the most characters is therefore the best one of a text.

use crate::markup::HOLE;
use crate::text::is_chinese;
use xcap::image::RgbaImage;

/// What the text block shows: what goes in the holes of the chat line `number`, in order.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub number: u64,
    pub parts: Vec<String>,
}

/// Starts and ends what the block shows: U+FFF9 and U+FFFB, which start and end an
/// annotation. Without them the text is cut short, or is not the block's.
const START: char = '\u{fff9}';
const END: char = '\u{fffb}';

/// A pixel with a channel brighter than this is lit. The block is drawn dimmed on black,
/// and text the game colors keeps a bright channel.
const LIT: u8 = 40;

/// The two check bits of a byte: they change with any one of its bits.
fn check(byte: u32) -> [bool; 2] {
    [(byte & 0xAA).count_ones().is_multiple_of(2), (byte & 0x55).count_ones().is_multiple_of(2)]
}

/// A picture of the block, and the side of a glyph's block in its pixels.
#[derive(Clone, Copy)]
struct Picture<'a> {
    img: &'a RgbaImage,
    size: i64,
}

impl Picture<'_> {
    fn lit(&self, x: i64, y: i64) -> bool {
        let inside = x >= 0 && y >= 0 && x < self.img.width() as i64 && y < self.img.height() as i64;
        inside && self.img.get_pixel(x as u32, y as u32).0[..3].iter().any(|channel| *channel > LIT)
    }

    /// Whether the block whose corner is here is lit: most of its pixels are.
    fn block(&self, x: i64, y: i64) -> bool {
        let pixels = (0..self.size).flat_map(|dy| (0..self.size).map(move |dx| (dx, dy)));
        2 * pixels.filter(|(dx, dy)| self.lit(x + dx, y + dy)).count() as i64 > self.size * self.size
    }

    /// Whether a glyph's bar may have its corner here: four blocks lit and a dark one
    /// under them. Nothing outside the glyph is asked about: the game's picture may be
    /// right above the text or beside it, lit.
    fn bar(&self, x: i64, y: i64) -> bool {
        let s = self.size;
        (0..4).all(|row| self.block(x, y + row * s)) && !self.block(x, y + 4 * s)
    }

    /// The character whose glyph has its corner here: U+FFFD for one the font does not
    /// have, which it draws with every bit lit and no check bit, and none where the check
    /// bits do not fit, which is no glyph, or one with something drawn over it. Any lit
    /// shape larger than a glyph has every bit lit too, so for U+FFFD the gap beside the
    /// bits has to be dark as well.
    fn glyph(&self, x: i64, y: i64) -> Option<char> {
        let s = self.size;
        let bit = |column: i64, row: i64| self.block(x + (1 + column) * s, y + row * s);
        let bits = (0..4).flat_map(|row| (0..4).map(move |column| (column, row)));
        let code = bits.fold(0, |code, (column, row)| code << 1 | bit(column, row) as u32);
        let checks: Vec<bool> = (0..4).map(|column| bit(column, 4)).collect();
        if code == 0xFFFF && checks.iter().all(|lit| !lit) {
            return (0..4).all(|row| !bit(4, row)).then_some(char::REPLACEMENT_CHARACTER);
        }
        let in_font = matches!(code, 0x20..=0x7E | 0xA0..=0xD7FF | 0xE000..=0xFFFD);
        char::from_u32(code).filter(|_| in_font && checks == [check(code >> 8), check(code & 0xFF)].concat())
    }

    /// The leftmost of these places where a glyph has its corner, and its character.
    fn glyph_among(&self, mut places: impl Iterator<Item = i64>, y: i64) -> Option<(i64, char)> {
        places.find_map(|x| Some((x, self.glyph(x, y).filter(|_| self.bar(x, y))?)))
    }

    /// The first glyph from here on to the right, past what is no glyph: an icon, or
    /// something drawn over the text. Not U+FFFD, which has no check bit to tell it by:
    /// a lit shape that ends at a glyph's bar looks the same.
    fn glyph_past(&self, from: i64, y: i64) -> Option<(i64, char)> {
        let places = (from..self.img.width() as i64).filter(|x| self.glyph(*x, y) != Some(char::REPLACEMENT_CHARACTER));
        self.glyph_among(places, y)
    }

    /// The row of glyphs that starts here or further right, and how many more glyphs it
    /// had room for: the text is as far from the picture's right edge as from its left,
    /// within two blocks. The game sets glyphs a little further apart than the font
    /// asks, so each next one is looked for by its bar; every character has one, a space
    /// too. Where none follows at once, the next one further right does.
    fn row(&self, x: i64, y: i64) -> (String, i64) {
        let s = self.size;
        let (mut text, mut step, mut last) = (String::new(), 0, x);
        let mut found = self.glyph_among(x..=x, y).or_else(|| self.glyph_past(x + 1, y));
        while let Some((at, glyph)) = found {
            text.push(glyph);
            last = at;
            let next = self.glyph_among(at + 6 * s..=at + 7 * s, y);
            step = next.map_or(step, |(next, _)| next - at);
            found = next.or_else(|| self.glyph_past(at + 7 * s + 1, y));
        }
        let step = if step > 0 { step } else { 6 * s + 1 };
        (text, ((self.img.width() as i64 - x - 4 * s - last) / step).max(0))
    }

    /// How many characters a row starts with before the game may part it: it parts a
    /// text at a space and between two Chinese characters.
    fn unit(row: &str) -> i64 {
        let chars: Vec<char> = row.chars().collect();
        let parts = |at: &usize| chars[*at] == ' ' || is_chinese(chars[*at - 1]) && is_chinese(chars[*at]);
        (1..chars.len()).find(parts).unwrap_or(chars.len()) as i64
    }

    /// The text whose first glyph has its corner here, its rows joined. The game wraps a
    /// long text into rows and does not draw a space it wraps at. One is put back where a
    /// row ends and the next starts with Latin letters, digits or punctuation, which the
    /// game only parts at a space; unless the row is full of them, with no space: that is
    /// a word longer than a row, which the game parts where the row ends. Chinese it
    /// parts anywhere, so there a space is only known to be missing where the row had
    /// room for what the next row starts with: without a space the game would not have
    /// wrapped. Where it had none, or an icon of whatever width starts the next row, a
    /// space the text had is lost. The text ends with its end character: under its last
    /// row the game's own picture shows. A next row starts under this one, or further
    /// right where an icon comes first in it.
    fn text(&self, x: i64, mut y: i64) -> String {
        let mut text = String::new();
        let mut word = false; // the row before was one unbroken stretch of a longer word
        let mut room = 0; // how many more glyphs the row before had room for
        loop {
            let (row, left) = self.row(x, y);
            let latin = |a: char, b: char| !word && a.is_ascii_graphic() && b.is_ascii_graphic();
            let glyph_first = self.glyph_among(x..=x, y).is_some();
            let fitted = |a: char| a != ' ' && glyph_first && Self::unit(&row) <= room;
            if text.chars().last().zip(row.chars().next()).is_some_and(|(a, b)| latin(a, b) || fitted(a)) {
                text.push(' ');
            }
            word = left == 0 && row.chars().all(|c| c.is_ascii_graphic());
            room = left;
            text.push_str(&row);
            if row.contains(END) {
                return text;
            }
            let under = y + 5 * self.size + 1..=y + 8 * self.size;
            let below = under.clone().find(|next| self.glyph_among(x..=x, *next).is_some());
            match below.or_else(|| under.clone().find(|next| self.glyph_past(x + 1, *next).is_some())) {
                Some(next) => y = next,
                None => return text,
            }
        }
    }
}

/// What is drawn in the code font in `img`, with blocks of `size` pixels, read from each
/// place where the glyph `first` is, top to bottom and left to right.
fn texts(img: &RgbaImage, size: u32, first: impl Fn(Option<char>) -> bool + 'static) -> impl Iterator<Item = String> + '_ {
    let picture = Picture { img, size: size.max(1) as i64 };
    let (width, height) = (img.width() as i64, img.height() as i64);
    let starts = move |(x, y): &(i64, i64)| picture.lit(*x, *y) && picture.bar(*x, *y) && first(picture.glyph(*x, *y));
    (0..height).flat_map(move |y| (0..width).map(move |x| (x, y))).filter(starts).map(move |(x, y)| picture.text(x, y))
}

/// A line's number as the block shows it, to take little room: three characters, each
/// 15 bits of it counted from U+4E00, the highest first.
fn number(short: &str) -> Option<u64> {
    let digits: Vec<u64> = short.chars().map(|c| (c as u64).checked_sub(0x4E00).filter(|digit| *digit < 0x8000)).collect::<Option<_>>()?;
    (digits.len() == 3).then(|| digits.iter().fold(0, |number, digit| number << 15 | digit))
}

/// What a text says the block shows, if it is the block's whole text.
fn parse(text: &str) -> Option<Shown> {
    let mut parts = text.strip_prefix(START)?.split_once(END)?.0.split(HOLE);
    let number = number(parts.next()?)?;
    let parts: Vec<String> = parts.map(str::to_string).collect();
    (!parts.is_empty()).then_some(Shown { number, parts })
}

/// What the text block in `img` shows, if it is up. `size` is the side of a block of its
/// glyphs in the picture.
pub fn read(img: &RgbaImage, size: u32) -> Option<Shown> {
    texts(img, size, |glyph| glyph == Some(START)).find_map(|text| parse(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use xcap::image::Rgba;

    /// Draws rows of text as the game does: glyphs one pixel further apart than their six
    /// blocks, rows six blocks apart, in the given gray. U+FFFF is drawn as the font draws
    /// a character it does not have.
    fn draw(img: &mut RgbaImage, rows: &[&str], size: u32, at: (u32, u32), gray: u8) {
        let mut block = |x: u32, y: u32| {
            for (dx, dy) in (0..size).flat_map(|dy| (0..size).map(move |dx| (dx, dy))) {
                img.put_pixel(x + dx, y + dy, Rgba([gray, gray, gray, 255]));
            }
        };
        for (line, row) in rows.iter().enumerate() {
            for (place, character) in row.chars().enumerate() {
                let (x, y) = (at.0 + place as u32 * (6 * size + 1), at.1 + line as u32 * 6 * size);
                let code = character as u32;
                (0..4).for_each(|bar| block(x, y + bar * size));
                for bit in (0..16).filter(|bit| code >> (15 - bit) & 1 == 1) {
                    block(x + (1 + bit % 4) * size, y + bit / 4 * size);
                }
                let checks = [check(code >> 8), check(code & 0xFF)].concat();
                for column in (0..4).filter(|column| checks[*column as usize] && code != 0xFFFF) {
                    block(x + (1 + column) * size, y + 4 * size);
                }
            }
        }
    }

    /// The rows drawn on black, in a picture as wide as 20 glyphs and a margin.
    fn paint(rows: &[&str], size: u32, at: (u32, u32), gray: u8) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(at.0 + 20 * (6 * size + 1) + 2, 120, Rgba([0, 0, 0, 255]));
        draw(&mut img, rows, size, at, gray);
        img
    }

    /// A line's number as the block shows it.
    fn short(number: u64) -> String {
        [30, 15, 0].iter().filter_map(|shift| char::from_u32(0x4E00 + (number >> shift & 0x7FFF) as u32)).collect()
    }

    /// What the block shows for a line, cut into rows of at most 20 glyphs.
    fn rows(number: u64, parts: &[&str]) -> Vec<String> {
        let text: Vec<char> = format!("{START}{}{HOLE}{}{END}", short(number), parts.join(&HOLE.to_string())).chars().collect();
        text.chunks(20).map(|row| row.iter().collect()).collect()
    }

    fn read_rows(rows: &[String], size: u32, at: (u32, u32), gray: u8) -> Option<Shown> {
        read(&paint(&rows.iter().map(String::as_str).collect::<Vec<_>>(), size, at, gray), size)
    }

    #[test]
    fn reads_a_line_s_number_and_what_goes_in_its_holes() {
        let shown = Shown { number: 1795811531002, parts: vec!["Nors Darkraven-暗影之月".into(), "副本缺補+1[雷霆之怒]".into()] };
        let drawn = rows(shown.number, &["Nors Darkraven-暗影之月", "副本缺補+1[雷霆之怒]"]);
        // As small as the addon draws it and as large as a dense screen shows it; dimmed
        // as the addon draws it, and as bright as HDR may make it.
        for (size, gray) in [(1, 128), (2, 128), (2, 255), (3, 128), (4, 200)] {
            assert_eq!(read_rows(&drawn, size, (5, 9), gray), Some(shown.clone()), "size {size}, gray {gray}");
        }
        // Nothing drawn, a text cut short at its end and at its start, one for no hole, and
        // one whose number is not three of its characters.
        let number = short(7);
        let others = [String::new(), format!("{START}{number}{HOLE}ab"), format!("{number}{HOLE}ab{END}"), format!("{START}{number}{END}"), format!("{START}17{HOLE}ab{END}")];
        for other in others {
            assert_eq!(read_rows(std::slice::from_ref(&other), 2, (0, 0), 128), None, "{other:?}");
        }
    }

    /// The game does not draw the space it wraps at.
    #[test]
    fn joins_rows_and_puts_back_the_space_the_game_wrapped_at() {
        let start = format!("{START}{}{HOLE}need a tank", short(7));
        let rows = [start.as_str(), "and two dps 今天晚上八点开团", "打副本 pst", "now see", "wowhead.com/item=123", "45/thunderfury now\u{fffb}"];
        let wanted = "need a tank and two dps 今天晚上八点开团打副本 pst now see wowhead.com/item=12345/thunderfury now";
        assert_eq!(read(&paint(&rows, 2, (3, 3), 128), 2).map(|shown| shown.parts), Some(vec![wanted.to_string()]));
    }

    #[test]
    fn marks_a_character_the_font_does_not_have() {
        let drawn = rows(7, &["a\u{ffff}b"]);
        assert_eq!(read_rows(&drawn, 2, (0, 0), 128).map(|shown| shown.parts), Some(vec!["a\u{fffd}b".to_string()]));
    }

    /// Something of the given color drawn over the picture.
    fn cover(img: &mut RgbaImage, x: std::ops::Range<u32>, y: std::ops::Range<u32>, color: [u8; 3]) {
        x.for_each(|x| y.clone().for_each(|y| img.put_pixel(x, y, Rgba([color[0], color[1], color[2], 255]))));
    }

    /// Something drawn over a glyph, the mouse pointer say: the text is read without that
    /// character, and so is shorter than when it is whole.
    #[test]
    fn reads_a_text_without_what_something_is_drawn_over() {
        let drawn = rows(7, &["abc"]);
        let mut img = paint(&drawn.iter().map(String::as_str).collect::<Vec<_>>(), 2, (0, 0), 128);
        assert_eq!(read(&img, 2).map(|shown| shown.parts), Some(vec!["abc".to_string()]));
        // Over the b's bits, its bar left alone.
        cover(&mut img, 6 * 13 + 2..6 * 13 + 12, 0..10, [200, 200, 0]);
        assert_eq!(read(&img, 2).map(|shown| shown.parts), Some(vec!["ac".to_string()]));
    }

    /// The game draws an icon in the text as a picture among the glyphs, as wide as it
    /// likes: the text is read without it, wherever in a row it is.
    #[test]
    fn reads_a_text_around_its_icons() {
        for size in [1, 2, 3] {
            let cell = 6 * size + 1;
            let start = format!("{START}{}{HOLE}inc ", short(7));
            let mut img = RgbaImage::from_pixel(20 * cell + 2, 120, Rgba([0, 0, 0, 255]));
            // An icon after "inc ", 9 blocks wide where a glyph takes 6; then one that
            // starts the second row, and one that ends it.
            let after = start.chars().count() as u32 * cell;
            draw(&mut img, &[&start], size, (0, 0), 128);
            cover(&mut img, after..after + 9 * size, 0..6 * size, [250, 220, 40]);
            draw(&mut img, &["west 集合"], size, (after + 9 * size + 1, 0), 128);
            cover(&mut img, 0..6 * size, 6 * size..12 * size, [200, 30, 30]);
            draw(&mut img, &["打旗 now"], size, (cell, 6 * size), 128);
            cover(&mut img, 8 * cell..8 * cell + 6 * size, 6 * size..12 * size, [200, 30, 30]);
            draw(&mut img, &["gogo\u{fffb}"], size, (0, 12 * size), 128);
            let wanted = "inc west 集合打旗 now gogo";
            assert_eq!(read(&img, size).map(|shown| shown.parts), Some(vec![wanted.to_string()]), "size {size}");
        }
    }

    /// An icon higher than its row lies over the rows above and below it: the glyphs
    /// under it are lost with it, and the rest is read.
    #[test]
    fn reads_what_is_left_around_an_icon_higher_than_its_row() {
        let rows = [format!("{START}{}{HOLE}abcdefgh", short(7)), "ijklmnop rst".to_string(), "uvwxyz 0123\u{fffb}".to_string()];
        let mut img = paint(&rows.iter().map(String::as_str).collect::<Vec<_>>(), 2, (0, 0), 128);
        // In the second row in place of its space, and 8 pixels over each of the others:
        // over the d above and the 1 below.
        cover(&mut img, 8 * 13..9 * 13, 4..32, [40, 200, 90]);
        assert_eq!(read(&img, 2).map(|shown| shown.parts), Some(vec!["abcefgh ijklmnoprst uvwxyz 023".to_string()]));
    }

    /// Under the text's last row the game's own picture shows, and is not read on.
    #[test]
    fn reads_no_further_than_the_end() {
        let drawn = rows(7, &["ab"]);
        let mut img = paint(&drawn.iter().map(String::as_str).collect::<Vec<_>>(), 2, (0, 0), 128);
        draw(&mut img, &["   xyz"], 2, (0, 12), 200);
        assert_eq!(read(&img, 2).map(|shown| shown.parts), Some(vec!["ab".to_string()]));
    }

    /// The block's text is as high as its rows and no higher, with the game's picture
    /// around it, lit right up to the glyphs: shapes there that pass for glyphs are not
    /// taken for its text, before it or after its end, and its first glyphs are found
    /// under whatever is above them.
    #[test]
    fn reads_a_text_in_the_middle_of_the_game_s_picture() {
        let mut img = RgbaImage::from_pixel(700, 120, Rgba([90, 60, 140, 255]));
        (38..300).for_each(|x| (58..74).for_each(|y| img.put_pixel(x, y, Rgba([0, 0, 0, 255]))));
        let drawn = rows(1795811531002, &["副本缺補"]);
        draw(&mut img, &[&drawn[0]], 2, (40, 60), 128);
        (400..500).for_each(|x| (20..50).for_each(|y| img.put_pixel(x, y, Rgba([0, 0, 0, 255]))));
        draw(&mut img, &["\u{fff9}42"], 2, (400, 20), 230);
        (40..60).for_each(|x| (74..90).for_each(|y| img.put_pixel(x, y, Rgba([0, 0, 0, 255]))));
        draw(&mut img, &["?"], 2, (40, 74), 230);
        assert_eq!(read(&img, 2), Some(Shown { number: 1795811531002, parts: vec!["副本缺補".into()] }));
    }

    fn fixture(bytes: &[u8]) -> RgbaImage {
        xcap::image::load_from_memory(bytes).expect("fixture").to_rgba8()
    }

    /// The code font as the game drew it, with blocks of 2 pixels: an item link shows as
    /// its name in brackets, in the item's color.
    #[test]
    fn reads_the_code_font_as_the_game_draws_it() {
        let img = fixture(include_bytes!("../tests/fixtures/code-font-2px.png"));
        assert_eq!(texts(&img, 2, |_| true).next().as_deref(), Some("奶妈 Speak 治疗 123 [雷霆之怒] ok"));
    }

    /// Rows of 20 glyphs at most, as the game would wrap the text: a space it wrapped at
    /// is not drawn, and is only known to have been there where the row had room left.
    #[test]
    fn puts_back_a_space_the_game_wrapped_at_where_the_row_had_room() {
        let first = format!("{START}{}{HOLE}一二三四五六七八九十一二三四", short(7)); // 19: room for one
        let rows = [
            first.as_str(),
            "賊] says: 你在哪裡啊啊啊啊啊啊", // 19; its first two cannot be parted, so no room for them above
            "快來旗子這裡快來旗子這裡快來旗子這裡快來", // 20; its first would have fitted above
            &format!("來吧{END}"), // after a full row
        ];
        let wanted = "一二三四五六七八九十一二三四賊] says: 你在哪裡啊啊啊啊啊啊 快來旗子這裡快來旗子這裡快來旗子這裡快來來吧";
        for size in 1..=3 {
            let shown = read(&paint(&rows, size, (2 * size, 2), 150), size);
            assert_eq!(shown, Some(Shown { number: 7, parts: vec![wanted.to_string()] }), "blocks of {size}");
        }
    }

    /// A text the game wrapped into three rows, with blocks of 3 pixels: at a space, which
    /// it did not draw, and twice within Chinese.
    #[test]
    fn reads_rows_as_the_game_wraps_them() {
        let img = fixture(include_bytes!("../tests/fixtures/code-font-wrapped.png"));
        let wanted = "The quick brown fox jumps over the lazy dog, twice. 今天晚上八点开团打团队副本，需要两个治疗和一个坦克，有兴趣的密我。";
        assert_eq!(texts(&img, 3, |_| true).next().as_deref(), Some(wanted));
    }
}
