//! The overlay's recent lines, kept in `backlog.json` beside the settings, so that
//! restarting the companion does not empty the overlay. How recent is a setting. With
//! them, in `names.json`, what their speakers' names are in English.

use crate::config::Backend;
use crate::markup::{ChatLine, Span};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

/// One overlay line as kept: when it arrived, in seconds since 1970, and its body in
/// English or explained, if that had arrived.
#[derive(Serialize, Deserialize)]
pub struct Kept {
    pub seen: u64,
    /// The character that saw it; empty if not known.
    #[serde(default)]
    pub character: String,
    pub line: ChatLine,
    pub done: Option<Vec<Span>>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

fn path() -> std::path::PathBuf {
    crate::config::path().with_file_name("backlog.json")
}

/// The kept lines of the last `minutes`, oldest first. None if there is no file or it
/// cannot be read, which is not worth a word: the overlay just starts empty.
pub fn load(minutes: u64) -> Vec<Kept> {
    let kept: Vec<Kept> = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
    recent(kept, now(), minutes)
}

fn recent(kept: Vec<Kept>, now: u64, minutes: u64) -> Vec<Kept> {
    kept.into_iter().filter(|line| now.saturating_sub(line.seen) < minutes.saturating_mul(60)).collect()
}

pub fn save(lines: &[Kept]) {
    if let Ok(text) = serde_json::to_string(lines) {
        let _ = std::fs::write(path(), text);
    }
}

/// What players' Chinese names are in English (`None`: nothing to add), so each is asked
/// for once, and the service that said so: another words them differently.
#[derive(Serialize, Deserialize, Default)]
pub struct Names {
    pub by: Backend,
    pub names: HashMap<String, Option<String>>,
}

pub fn load_names() -> Names {
    std::fs::read_to_string(path().with_file_name("names.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Keeps the names of those who speak in the overlay's lines; the others' are of no use
/// until they speak again, and then are asked for again.
pub fn save_names<'a>(by: Backend, names: &HashMap<String, Option<String>>, speakers: impl Iterator<Item = &'a str>) {
    if let Ok(text) = serde_json::to_string(&Names { by, names: of_speakers(names, speakers) }) {
        let _ = std::fs::write(path().with_file_name("names.json"), text);
    }
}

fn of_speakers<'a>(names: &HashMap<String, Option<String>>, speakers: impl Iterator<Item = &'a str>) -> HashMap<String, Option<String>> {
    let speakers: HashSet<&str> = speakers.collect();
    names.iter().filter(|(name, _)| speakers.contains(name.as_str())).map(|(name, english)| (name.clone(), english.clone())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_names_of_the_lines_speakers_are_kept() {
        let names = HashMap::from([("小明".to_string(), Some("Xiao Ming".to_string())), ("黑熊".to_string(), None), ("老王".to_string(), None)]);
        let kept = of_speakers(&names, ["黑熊", "Bob", "小明", "小明"].into_iter());
        assert_eq!(kept, HashMap::from([("小明".to_string(), Some("Xiao Ming".to_string())), ("黑熊".to_string(), None)]));
        // What is written reads back the same.
        let text = serde_json::to_string(&Names { by: Backend::Bing, names: kept.clone() }).unwrap();
        let back: Names = serde_json::from_str(&text).unwrap();
        assert_eq!((back.by, back.names), (Backend::Bing, kept));
    }

    #[test]
    fn only_recent_lines_come_back() {
        let line = |seen| Kept { seen, character: String::new(), line: ChatLine { speaker: String::new(), color: [255; 3], prefix: vec![], body: vec![Span::plain("hi")], number: None }, done: None };
        let kept = recent(vec![line(1000), line(1500), line(1601)], 1000 + 601, 10);
        assert_eq!(kept.iter().map(|line| line.seen).collect::<Vec<_>>(), [1500, 1601]);
        // What is written reads back the same.
        let text = serde_json::to_string(&kept).unwrap();
        let back: Vec<Kept> = serde_json::from_str(&text).unwrap();
        assert_eq!(back[0].line, kept[0].line);
    }
}
