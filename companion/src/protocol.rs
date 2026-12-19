//! What the addon sends through the pixel strip. The text of a frame holds one or more
//! lines separated by "\n", and each line is fields separated by tabs. The first field
//! says what the line is:
//!
//! - `0`, `1`, `2`, `T`, `E` or `N`, then prefix, body, `rrggbb`, the speaker's name and,
//!   for `0`, `1` and `2`, the line's number (see `ChatLine::number`): a chat line. A
//!   number that comes again with other text is the same line worded anew, to take its
//!   place. Prefix and body carry WoW color codes and together make the line as the
//!   game shows it, in that color. With `0` the line is shown as it is; with `1` its
//!   body is to be translated. `T`, `E` and `N` are a line the player clicked a link on,
//!   handled ahead of the others: [T] to translate it again, [?] to explain it word by
//!   word, [?N] to explain the speaker's name (prefix and body are then empty).
//!   Prefix and body may have holes (`markup::HOLE`) where the game keeps text from the
//!   addon; what goes in them comes by the text block (see `block`), under the line's
//!   number. A speaker that is a hole is what goes in the first. A line that is one hole
//!   and nothing else is a chat window's whole line, kept back: the companion parts it
//!   into speaker and message (see `ChatLine::filled`). `2` is such a line, to be
//!   translated like `1`, that may be another chat window's copy of the line numbered
//!   one less, which the addon cannot tell: it is dropped if it reads the same.
//! - `B`, then the left, top, width and height of the text block, in game pixels from
//!   the strip's top-left corner, and the side of a block of its glyphs, in game pixels;
//!   sent when the block first shows a line, when it has moved, and every few seconds
//!   while it is in use.
//! - `L`, then one record per chat window separated by byte 30, each
//!   "name, shown, left, top, width, height, font size, under a panel" separated by
//!   byte 31. An addon before 0.4.1 leaves the last out.
//! - `S`, then a chat window's name and the mouse wheel steps it has had since login,
//!   up counted positive.
//! - `C`, then `reply` or `settings`: a click on one of the addon's buttons.
//! - `R`, then English the player typed after "/tr", to translate and copy.
//! - `V`, then the addon's version as its Lua files say, as the game read it from
//!   the .toc when it started, and the name of the character played.
//!
//! The addon side is in `addon/NaiMaSpeak`: Chat.lua (chat lines), Layout.lua (`L`, `S`),
//! Block.lua (`B`), Buttons.lua (`C`, `R`) and Core.lua (`V`).

use crate::layout::ChatWindow;
use crate::markup::{self, ChatLine};

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// `may_repeat`: the line is dropped if it reads the same as the one numbered before it.
    Chat { line: ChatLine, handling: Handling, may_repeat: bool },
    Windows(Vec<ChatWindow>),
    TextBlock(TextBlock),
    Wheel { name: String, count: i64 },
    Command(Command),
    Version { addon: AddonVersion, character: String },
}

/// The addon's text block: its left, top, width and height in game pixels from the
/// strip's top-left corner, and the side of a block of its glyphs in game pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBlock {
    pub rect: [f32; 4],
    pub pixels: u32,
}

/// The addon the game holds. `running` is what its Lua files say and changes with
/// /reload; `listed` is what the game read from the .toc when it started.
#[derive(Debug, Clone, PartialEq)]
pub struct AddonVersion {
    pub running: String,
    pub listed: String,
}

/// What to do with a chat line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Handling {
    Show,
    Translate,
    /// Asked for by the player: translated before the lines already waiting, and marked.
    TranslateFirst,
    /// Asked for by the player: explained word by word, for learning Chinese.
    Explain,
    /// Asked for by the player: what the speaker's name means and plays on.
    ExplainName,
}

impl Handling {
    /// Whether the player asked for this line and is waiting on it.
    pub fn asked(self) -> bool {
        !matches!(self, Handling::Show | Handling::Translate)
    }
}

/// Something the player asked for in the game.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    OpenReply,
    OpenSettings,
    Reply(String),
}

/// Reads one line of a frame. None for a line that is none of the kinds above or is
/// missing fields.
pub fn parse(line: &str) -> Option<Message> {
    let (kind, rest) = line.split_once('\t')?;
    match kind {
        "L" => Some(Message::Windows(rest.split('\u{1e}').filter_map(window).collect())),
        "S" => {
            let (name, count) = rest.split_once('\t')?;
            Some(Message::Wheel { name: name.to_string(), count: count.parse().ok()? })
        }
        "V" => {
            let mut fields = rest.split('\t');
            let addon = AddonVersion { running: fields.next()?.into(), listed: fields.next()?.into() };
            Some(Message::Version { addon, character: fields.next().unwrap_or_default().into() })
        }
        "B" => {
            let mut numbers = rest.split('\t').map(|field| field.parse::<f32>().ok().filter(|n| n.is_finite()));
            let mut number = || numbers.next().flatten();
            let rect = [number()?, number()?, number()?, number()?];
            Some(Message::TextBlock(TextBlock { rect, pixels: number().filter(|pixels| *pixels >= 1.0)? as u32 }))
        }
        "C" if rest == "reply" => Some(Message::Command(Command::OpenReply)),
        "C" if rest == "settings" => Some(Message::Command(Command::OpenSettings)),
        "R" if !rest.trim().is_empty() => Some(Message::Command(Command::Reply(rest.trim().to_string()))),
        "0" | "1" | "2" | "T" | "E" | "N" => {
            let handling = match kind {
                "0" => Handling::Show,
                "1" | "2" => Handling::Translate,
                "T" => Handling::TranslateFirst,
                "E" => Handling::Explain,
                _ => Handling::ExplainName,
            };
            let mut fields = rest.splitn(5, '\t');
            let (prefix, body) = (fields.next()?, fields.next()?);
            let color = fields.next().and_then(markup::rgb).unwrap_or([255; 3]);
            let speaker = fields.next().unwrap_or_default().trim().to_string();
            let mut open = Vec::new();
            let (prefix, body) = (markup::parse(prefix, &mut open), markup::parse(body, &mut open));
            let number = fields.next().and_then(|number| number.parse().ok());
            let line = ChatLine { speaker, color, prefix, body, number };
            Some(Message::Chat { line, handling, may_repeat: kind == "2" })
        }
        _ => None,
    }
}

/// One chat window of a layout line. Records that do not parse are left out.
fn window(record: &str) -> Option<ChatWindow> {
    let mut fields = record.split('\u{1f}');
    let name = fields.next()?.to_string();
    let shown = fields.next()? == "1";
    let mut number = || fields.next()?.parse::<f32>().ok().filter(|n| n.is_finite());
    let rect = [number()?, number()?, number()?, number()?];
    let font_size = number()?;
    Some(ChatWindow { name, shown, rect, font_size, under_panel: fields.next() == Some("1") })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const LAYOUT: &str =
        "L\tGeneral\u{1f}1\u{1f}33\u{1f}760\u{1f}440\u{1f}180\u{1f}14\u{1e}翻譯\u{1f}0\u{1f}33\u{1f}760\u{1f}440\u{1f}180\u{1f}16.5\u{1f}1\u{1e}bad\u{1f}1\u{1f}x";

    /// The windows of `LAYOUT`.
    pub fn windows() -> Vec<ChatWindow> {
        match parse(LAYOUT) {
            Some(Message::Windows(windows)) => windows,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_chat_lines() {
        let Some(Message::Chat { line, handling: Handling::Translate, may_repeat: false }) = parse("1\t[|cff3fc7ebLili|r]: \t缺 |cffa335ee[劍]|r\t40ff40\tLili\t1700000000007") else {
            panic!("a chat line to translate");
        };
        assert_eq!((line.color, line.speaker.as_str(), line.number), ([0x40, 0xff, 0x40], "Lili", Some(1700000000007)));
        assert_eq!(line.prefix[1], markup::Span { text: "Lili".into(), color: Some([0x3f, 0xc7, 0xeb]) });
        assert_eq!(markup::plain(&line.body), "缺 [劍]");
        // Without a color the line is white, and 0 asks for no translation.
        let Some(Message::Chat { line, handling: Handling::Show, .. }) = parse("0\t[Party] Lili: \t副本缺T 速来") else {
            panic!("a chat line shown as it is");
        };
        assert_eq!((markup::plain(&line.prefix), line.color, line.speaker.as_str()), ("[Party] Lili: ".into(), [255; 3], ""));
        let Some(Message::Chat { line, handling: Handling::ExplainName, .. }) = parse("N\t\t\tffffff\t小明") else {
            panic!("a name to explain");
        };
        assert_eq!((line.speaker.as_str(), line.number), ("小明", None));
        assert!(matches!(parse("T\t\t缺坦\tffffff"), Some(Message::Chat { handling: Handling::TranslateFirst, .. })));
        assert!(matches!(parse("E\t\t缺坦\tffffff"), Some(Message::Chat { handling: Handling::Explain, .. })));
        // A chat window's hidden line that may be another window's copy of the one before.
        assert!(matches!(parse("2\t\t\u{fffc}\tffffff\t\t1700000000008"), Some(Message::Chat { handling: Handling::Translate, may_repeat: true, .. })));
        let addon = AddonVersion { running: "0.4.0".into(), listed: "0.3.0".into() };
        assert_eq!(parse("V\t0.4.0\t0.3.0"), Some(Message::Version { addon: addon.clone(), character: String::new() }));
        assert_eq!(parse("V\t0.4.0\t0.3.0\tNors Darkraven"), Some(Message::Version { addon, character: "Nors Darkraven".into() }));
        assert_eq!(parse("broken"), None);
        assert_eq!(parse("7\t\t缺坦"), None);
        assert_eq!(parse("1\tno body"), None);
        assert_eq!(parse("X\ta\tb"), None);
    }

    #[test]
    fn reads_the_windows_of_a_layout_line() {
        let windows = windows();
        assert_eq!(windows.len(), 2, "the broken record is left out");
        // As an addon before 0.4.1 writes it, without the last field.
        let general = ChatWindow {
            name: "General".into(),
            shown: true,
            rect: [33.0, 760.0, 440.0, 180.0],
            font_size: 14.0,
            under_panel: false,
        };
        assert_eq!(windows[0], general);
        assert_eq!((windows[1].name.as_str(), windows[1].shown, windows[1].font_size), ("翻譯", false, 16.5));
        assert!(windows[1].under_panel);
        assert_eq!(parse("L\t"), Some(Message::Windows(Vec::new())));
    }

    #[test]
    fn reads_wheel_counts_and_commands() {
        assert_eq!(parse("S\t翻譯\t-4"), Some(Message::Wheel { name: "翻譯".into(), count: -4 }));
        assert_eq!(parse("S\t翻譯\tup"), None);
        assert_eq!(parse("C\treply"), Some(Message::Command(Command::OpenReply)));
        assert_eq!(parse("C\tsettings"), Some(Message::Command(Command::OpenSettings)));
        assert_eq!(parse("C\tother"), None);
        assert_eq!(parse("R\t sure, I can heal "), Some(Message::Command(Command::Reply("sure, I can heal".into()))));
        assert_eq!(parse("R\t "), None);
        assert_eq!(parse("B\t-704\t22\t123\t112\t1"), Some(Message::TextBlock(TextBlock { rect: [-704.0, 22.0, 123.0, 112.0], pixels: 1 })));
        assert_eq!(parse("B\t-704\t22\t123\t112"), None);
        assert_eq!(parse("B\t0\t22\t832"), None);
    }
}
