//! WoW's color codes in chat text: `|cAARRGGBB` starts a color, `|cnNAME:` starts a
//! named one and `|r` ends the innermost.

pub type Rgb = [u8; 3];

/// A stretch of text in one color; `None` is the color of the line it is in.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Span {
    pub text: String,
    pub color: Option<Rgb>,
}

/// A chat line as the game shows it: `prefix` then `body`, in `color` where the spans
/// name none. The body is the part that gets translated.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChatLine {
    /// The speaker's name as the game shows it; empty for a line nobody said.
    pub speaker: String,
    pub color: Rgb,
    pub prefix: Vec<Span>,
    pub body: Vec<Span>,
    /// The addon's number for a line of the chat, rising with each. The addon sends its
    /// last lines again and again, and this tells the ones already had; it also gives a
    /// line that arrives late its place. None for a line the player asked for.
    #[serde(default)]
    pub number: Option<u64>,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self { text: text.into(), color: None }
    }
}

/// Stands in a chat line for a stretch of text the game keeps from the addon. What goes
/// there is read off the screen, from the addon's text block (see `block`).
pub const HOLE: char = '\u{fffc}';

/// What a hole shows as until what goes there is read: one in a line's text, and one where
/// a name goes. Short, so that a line takes as many rows before as after.
pub const PENDING: &str = "(translation pending)";
pub const UNNAMED: &str = "…";

/// A span's text as it is shown: a hole says `pending`.
pub fn shown<'a>(text: &'a str, pending: &str) -> std::borrow::Cow<'a, str> {
    if text.contains(HOLE) {
        text.replace(HOLE, pending).into()
    } else {
        text.into()
    }
}

impl ChatLine {
    pub fn has_holes(&self) -> bool {
        self.speaker.contains(HOLE) || self.prefix.iter().chain(&self.body).any(|span| span.text.contains(HOLE))
    }

    /// Whether the line is one hole and nothing else: a line a copied chat window shows
    /// that the game keeps from the addon whole. The text block shows it as the window
    /// words it.
    fn kept_whole(&self) -> bool {
        self.speaker.is_empty() && self.prefix.is_empty() && matches!(self.body.as_slice(), [span] if span.text == HOLE.to_string())
    }

    /// Parts a line read whole, "12:30 [Party] [Name-Realm]: text", into the message and
    /// what comes before it, and names its speaker, as the addon does for a line it can
    /// read. The message starts after the first colon that a space follows; or that
    /// Chinese follows, where a row of the text block ended at the colon and the space was
    /// not drawn. The speaker is the last name in brackets before it, without the realm.
    /// A line with no such colon is nobody's message and stays whole.
    fn part(&mut self) {
        let Some(whole) = self.body.first().map(|span| span.text.clone()) else { return };
        let message_follows = |colon: &usize| whole[colon + 1..].starts_with(|next: char| next == ' ' || !next.is_ascii());
        let Some(colon) = whole.match_indices(':').map(|(at, _)| at).find(message_follows) else { return };
        let (before, message) = (&whole[..=colon], whole[colon + 1..].trim_start());
        let name = before.rfind('[').and_then(|open| before[open + 1..].split_once(']')).map(|(name, _)| name);
        self.speaker = name.and_then(|name| name.split('-').next()).unwrap_or_default().to_string();
        self.prefix = vec![Span::plain(format!("{before} "))];
        self.body = vec![Span::plain(message)];
    }

    /// The line with its holes filled from `parts`, in order through prefix and body. A
    /// speaker that is a hole is named by the first part, which the game gives with the
    /// speaker's realm: the name is used without it. A hole with no part stays one, to be
    /// filled later. A line kept back whole is parted once it is filled.
    pub fn filled(&self, parts: &[String]) -> ChatLine {
        let mut line = self.clone();
        let named = self.speaker == HOLE.to_string();
        let name = parts.first().filter(|_| named).map(|name| name.split('-').next().unwrap_or_default());
        let mut parts = name.into_iter().chain(parts.iter().skip(named as usize).map(String::as_str));
        for span in line.prefix.iter_mut().chain(&mut line.body) {
            let mut from = 0;
            while let Some(at) = span.text[from..].find(HOLE).map(|at| at + from) {
                let Some(part) = parts.next() else { break };
                span.text.replace_range(at..at + HOLE.len_utf8(), part);
                from = at + part.len();
            }
        }
        if let Some(name) = name {
            line.speaker = name.to_string();
        }
        if self.kept_whole() && !line.has_holes() {
            line.part();
        }
        line
    }
}

/// Reads "rrggbb".
pub fn rgb(hex: &str) -> Option<Rgb> {
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// Splits markup into spans. `open` holds the colors still open, innermost last, and is
/// carried from one piece of a line to the next. Named colors are not known here, so
/// their text keeps the color around it. A `|` that starts no color code is kept.
pub fn parse(markup: &str, open: &mut Vec<Option<Rgb>>) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let mut push = |text: &str, color: Option<Rgb>| match spans.last_mut() {
        _ if text.is_empty() => {}
        Some(last) if last.color == color => last.text.push_str(text),
        _ => spans.push(Span { text: text.to_string(), color }),
    };
    let mut rest = markup;
    while let Some(bar) = rest.find('|') {
        let current = open.last().copied().flatten();
        push(&rest[..bar], current);
        let code = &rest[bar..];
        let hex = code.get(2..10).filter(|hex| code.starts_with("|c") && hex.bytes().all(|b| b.is_ascii_hexdigit()));
        let named = code.strip_prefix("|cn").and_then(|name| name.find([':', '|'])).filter(|end| code.as_bytes()[3 + end] == b':');
        if let Some(hex) = hex {
            open.push(rgb(&hex[2..]));
            rest = &code[10..];
        } else if let Some(end) = named {
            open.push(current);
            rest = &code[3 + end + 1..];
        } else if let Some(after) = code.strip_prefix("|r") {
            open.pop();
            rest = after;
        } else {
            push("|", current);
            rest = &code[1..];
        }
    }
    push(rest, open.last().copied().flatten());
    spans
}

/// The text of the spans without their colors.
pub fn plain(spans: &[Span]) -> String {
    spans.iter().map(|span| span.text.as_str()).collect()
}

/// Byte ranges of the `[...]` groups in a text, in order. A group may hold others, as in
/// "[[31] Centaur Bounty]", and is then one group.
pub fn bracketed(text: &str) -> Vec<(usize, usize)> {
    let mut groups = Vec::new();
    let (mut start, mut depth) = (0, 0usize);
    for (at, c) in text.char_indices() {
        match c {
            '[' => {
                if depth == 0 {
                    start = at;
                }
                depth += 1;
            }
            ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    groups.push((start, at + 1));
                }
            }
            _ => {}
        }
    }
    groups
}

/// Gives a translation the colors of the line it translates, as far as they can be
/// placed: a line in a single color keeps it throughout, item and other links (colored
/// text in square brackets) keep their colors in order, and any other colored text keeps
/// its color where the translation repeats it unchanged.
pub fn carry_colors(translated: &str, original: &[Span]) -> Vec<Span> {
    let has_text = |span: &&Span| !span.text.trim().is_empty();
    let colored: Vec<&Span> = original.iter().filter(|span| span.color.is_some()).filter(has_text).collect();
    let Some(first) = colored.first() else {
        return vec![Span::plain(translated)];
    };
    let all_colored = original.iter().filter(has_text).all(|span| span.color == first.color);
    if all_colored {
        return vec![Span { text: translated.to_string(), color: first.color }];
    }

    let is_link = |span: &&&Span| span.text.trim().starts_with('[') && span.text.trim().ends_with(']');
    let links: Vec<&&Span> = colored.iter().filter(is_link).collect();
    let groups = bracketed(translated);
    let mut marks: Vec<(usize, usize, Option<Rgb>)> = Vec::new();
    let links_placed = !links.is_empty() && links.len() == groups.len();
    if links_placed {
        marks.extend(groups.iter().zip(&links).map(|(&(from, to), link)| (from, to, link.color)));
    }
    for span in colored.iter().filter(|span| !(links_placed && is_link(span))) {
        let wanted = span.text.trim();
        let free = |from: usize| !marks.iter().any(|&(a, b, _)| from < b && a < from + wanted.len());
        let found = translated.match_indices(wanted).map(|(from, _)| from).find(|&from| free(from));
        if let Some(from) = found.filter(|_| wanted.chars().count() >= 2) {
            marks.push((from, from + wanted.len(), span.color));
        }
    }
    marks.sort_by_key(|&(from, _, _)| from);

    let mut spans = Vec::new();
    let mut at = 0;
    for (from, to, color) in marks {
        if from > at {
            spans.push(Span::plain(&translated[at..from]));
        }
        spans.push(Span { text: translated[from..to].to_string(), color });
        at = to;
    }
    if at < translated.len() {
        spans.push(Span::plain(&translated[at..]));
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    const PURPLE: Option<Rgb> = Some([0xa3, 0x35, 0xee]);
    const GREEN: Option<Rgb> = Some([0x33, 0xff, 0x99]);

    fn spans(markup: &str) -> Vec<Span> {
        parse(markup, &mut Vec::new())
    }

    fn span(text: &str, color: Option<Rgb>) -> Span {
        Span { text: text.into(), color }
    }

    #[test]
    fn reads_color_codes() {
        assert_eq!(spans("plain"), [span("plain", None)]);
        assert_eq!(
            spans("wts |cffa335ee[劍]|r 50g"),
            [span("wts ", None), span("[劍]", PURPLE), span(" 50g", None)]
        );
        // The innermost color wins and `|r` goes back to the one around it.
        assert_eq!(
            spans("|cff33ff99a|cffa335eeb|rc|rd"),
            [span("a", GREEN), span("b", PURPLE), span("c", GREEN), span("d", None)]
        );
        // A named color keeps the color around it; stray codes do no harm.
        assert_eq!(spans("|cff33ff99a|cnRED_FONT_COLOR:b|r|r|r c"), [span("ab", GREEN), span(" c", None)]);
        assert_eq!(spans("a|b |cffzz |c"), [span("a|b |cffzz |c", None)]);
        assert_eq!(plain(&spans("|cff33ff99DBM|r: pull")), "DBM: pull");
        assert_eq!(rgb("40ff40"), Some([0x40, 0xff, 0x40]));
        assert_eq!(rgb("40ff4"), None);
        assert_eq!(rgb("繁體"), None);
    }

    #[test]
    fn holes_are_filled_in_order() {
        let line = |prefix: &str, body: &str, speaker: &str| ChatLine {
            speaker: speaker.into(),
            color: [255; 3],
            prefix: spans(prefix),
            body: spans(body),
            number: Some(7),
        };
        let parts = |parts: &[&str]| parts.iter().map(|part| part.to_string()).collect::<Vec<_>>();
        // A line hidden during a fight: its speaker, given with the realm, and its text.
        let hidden = line("[Party] [\u{fffc}]: ", "\u{fffc}", "\u{fffc}");
        assert!(hidden.has_holes());
        let filled = hidden.filled(&parts(&["Nors Darkraven-暗影之月", "副本缺補"]));
        assert_eq!((plain(&filled.prefix).as_str(), plain(&filled.body).as_str()), ("[Party] [Nors Darkraven]: ", "副本缺補"));
        assert_eq!((filled.speaker.as_str(), filled.has_holes()), ("Nors Darkraven", false));
        // Until it is read it keeps its holes, which show as text that says so.
        assert_eq!(hidden.filled(&[]), hidden);
        assert_eq!(shown(&hidden.prefix[0].text, UNNAMED), "[Party] […]: ");
        assert_eq!(shown(&hidden.body[0].text, PENDING), PENDING);
        assert_eq!(shown("hi", PENDING), "hi");
        // A hole typed into what fills one is not filled in its turn.
        let filled = hidden.filled(&parts(&["Nors Darkraven", "a\u{fffc}b"]));
        assert_eq!(plain(&filled.body), "a\u{fffc}b");
        // A community channel's line: only the message is kept back. Parts with a dash
        // are no names there, and parts too many are left over.
        let community = line("[|cff33ff99小明|r]: ", "\u{fffc}", "小明");
        let filled = community.filled(&parts(&["血色-1D", "more"]));
        assert_eq!((plain(&filled.body).as_str(), filled.speaker.as_str()), ("血色-1D", "小明"));
        assert_eq!(filled.prefix, community.prefix);
        let whole = line("[Bob]: ", "hi", "Bob");
        assert_eq!((whole.has_holes(), whole.filled(&parts(&["x"]))), (false, whole.clone()));
    }

    #[test]
    fn a_line_kept_back_whole_is_parted_where_its_message_starts() {
        let kept = ChatLine { speaker: String::new(), color: [255; 3], prefix: vec![], body: spans("\u{fffc}"), number: Some(7) };
        let read = |text: &str| {
            let line = kept.filled(&[text.to_string()]);
            (plain(&line.prefix), plain(&line.body), line.speaker)
        };
        let parted = |prefix: &str, body: &str, speaker: &str| (prefix.to_string(), body.to_string(), speaker.to_string());
        // As a chat window words it: the time, the channel, the speaker with a realm.
        assert_eq!(read("12:30 [Party] [Nors Darkraven-暗影之月]: 副本缺補: 來"), parted("12:30 [Party] [Nors Darkraven-暗影之月]: ", "副本缺補: 來", "Nors Darkraven"));
        assert_eq!(read("12:30:05 To [小明]: hi"), parted("12:30:05 To [小明]: ", "hi", "小明"));
        assert_eq!(read("[小明] whispers: 在嗎"), parted("[小明] whispers: ", "在嗎", "小明"));
        // A row of the text block that ends at the colon: the game draws no space there.
        assert_eq!(read("[8. Global] [小明]:副本缺補"), parted("[8. Global] [小明]: ", "副本缺補", "小明"));
        // Nobody's message: an emote, a system line. One with a colon has no speaker.
        assert_eq!(read("12:30 小明 waves."), parted("", "12:30 小明 waves.", ""));
        assert_eq!(read("You receive loot: [Linen Cloth]"), parted("You receive loot: ", "[Linen Cloth]", ""));
        // Not yet read, it stays a hole; and a line with more than a hole is not parted.
        assert_eq!(kept.filled(&[]), kept);
        let token = ChatLine { prefix: spans("[小明]: "), speaker: "小明".into(), ..kept.clone() };
        assert_eq!(plain(&token.filled(&["a: b".to_string()]).body), "a: b");
    }

    #[test]
    fn colors_carry_from_prefix_to_body() {
        let mut open = Vec::new();
        assert_eq!(parse("[|cff33ff99Bob", &mut open), [span("[", None), span("Bob", GREEN)]);
        assert_eq!(parse(" says|r: hi", &mut open), [span(" says", GREEN), span(": hi", None)]);
    }

    #[test]
    fn translations_keep_the_colors_that_can_be_placed() {
        assert_eq!(carry_colors("need a healer", &spans("缺補")), [span("need a healer", None)]);
        assert_eq!(carry_colors("pull now", &spans("|cff33ff99開怪|r ")), [span("pull now", GREEN)]);
        // Links keep their colors in order, whatever their names became.
        let links = spans("賣 |cffa335ee[劍]|r 和 |cff33ff99[盾]|r");
        assert_eq!(
            carry_colors("Selling [Sword] and [Shield]", &links),
            [span("Selling ", None), span("[Sword]", PURPLE), span(" and ", None), span("[Shield]", GREEN)]
        );
        // A link with brackets inside it, as some addons write quest levels, is one link.
        assert_eq!(
            carry_colors("[[31] Centaur Bounty] ears", &spans("|cffa335ee[[31] Centaur Bounty]|r耳朵")),
            [span("[[31] Centaur Bounty]", PURPLE), span(" ears", None)]
        );
        // A link the translation dropped: nothing is guessed.
        assert_eq!(carry_colors("Selling sword and [Shield]", &links), [span("Selling sword and [Shield]", None)]);
        // Other colored text keeps its color where it comes back unchanged.
        assert_eq!(
            carry_colors("DBM says pull", &spans("|cff33ff99DBM|r 說開怪")),
            [span("DBM", GREEN), span(" says pull", None)]
        );
    }
}
