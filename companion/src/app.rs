use crate::backends::claude::key_problem;
use crate::config::{self, Backend, Config, Reading, Region, CLAUDE_MODELS, CUSTOM_LABEL, ENDPOINT_PRESETS};
use crate::translate::WOW_CHAT_BYTES;
use crate::focus::WowView;
use crate::layout::{self, ChatWindow};
use crate::protocol::Command;
use crate::backlog;
use crate::markup::{self, ChatLine, Span};
use crate::theme;
use crate::update::{self, Addon, Advice, Version};
use crate::worker::{Awaiting, Job, UiEvent, UiSender};
use eframe::egui::scroll_area::ScrollBarVisibility;
use eframe::egui::text::LayoutJob;
use eframe::egui::{self, Color32, RichText, TextFormat, ViewportBuilder, ViewportCommand, ViewportId};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
const HIDE_LABEL: &str = "Hide when WoW is hidden or covered";
#[cfg(not(target_os = "macos"))]
const HIDE_LABEL: &str = "Hide when WoW is in the background";

/// How often the whole font texture is re-sent even without new text.
const FONT_TEXTURE_REFRESH: Duration = Duration::from_secs(5);

/// More wheel steps than this between two counts is the addon counting anew, not scrolling.
const MOST_WHEEL_STEPS: i64 = 100;
/// How far the overlay text's shadow is offset, in points.
const SHADOW: f32 = 1.0;
/// How wide the overlay's scroll bar is drawn, how wide a stretch of the overlay's right
/// edge it can be grabbed in, and the least its handle is long, in points.
const BAR_WIDTH: f32 = 5.0;
const BAR_REACH: f32 = 16.0;
const BAR_LEAST: f32 = 24.0;

/// The overlay's scroll bar: shown while the overlay is scrolled back through earlier
/// lines, to drag down to the latest. The overlay does not take the mouse, so the drag
/// is heard from the system (see `mouse`) and worked out here.
#[derive(Clone, Copy)]
struct Bar {
    /// Where the bar's track starts down the screen and how long it is, in points.
    top: f32,
    length: f32,
    /// How high the lines are all together, and how much of that the overlay shows.
    content: f32,
    view: f32,
    /// How far down the lines the overlay shows from.
    offset: f32,
    /// The height of a row of text, which the overlay scrolls by.
    row: f32,
}

impl Bar {
    fn handle(&self) -> f32 {
        (self.view / self.content * self.length).max(BAR_LEAST).min(self.length)
    }

    /// The furthest the lines scroll.
    fn most(&self) -> f32 {
        self.content - self.view
    }

    /// Where the handle starts down the screen.
    fn handle_top(&self) -> f32 {
        self.top + self.offset / self.most() * (self.length - self.handle())
    }

    /// How far below its top the handle is held by a press at `y`: where the press lands
    /// on it, or its middle, which a press beside the handle brings under the pointer.
    fn grab(&self, y: f32) -> f32 {
        let within = y - self.handle_top();
        if (0.0..=self.handle()).contains(&within) { within } else { self.handle() / 2.0 }
    }

    /// Where the lines scroll to with the handle's top at `y`: a whole number of rows
    /// from the end, and past the end with the handle at the bottom, which is what makes
    /// the overlay follow new lines again.
    fn offset_at(&self, y: f32) -> f32 {
        let travel = self.length - self.handle();
        let part = if travel > 0.0 { ((y - self.top) / travel).clamp(0.0, 1.0) } else { 1.0 };
        let rows_back = ((1.0 - part) * self.most() / self.row).round();
        if rows_back == 0.0 { self.most() + self.row } else { (self.most() - rows_back * self.row).max(0.0) }
    }
}

/// How much of its brightness a Chinese line keeps while it waits for its translation.
const PENDING_DIM: f32 = 0.6;

type LineKey = (Option<u64>, u64, u64);

struct OverlayLine {
    /// The number `UiEvent::Translated` refers to; 0 for a line brought back from the
    /// last run, which nothing refers to any more.
    id: u64,
    /// When the line arrived, in seconds since 1970.
    seen: u64,
    /// The character that saw it; empty if not known.
    character: String,
    line: ChatLine,
    translation: Translation,
}

/// Where the translation or explanation of a line's body stands.
enum Translation {
    /// The body is shown as it is.
    NotNeeded,
    Pending(Awaiting),
    /// Given up on; the body stays in Chinese.
    Failed(Awaiting),
    Done(Vec<Span>),
}

impl OverlayLine {
    /// What tells the line from the others in the overlay, also once it is worded anew
    /// under its number.
    fn key(&self) -> LineKey {
        (self.line.number, if self.line.number.is_some() { 0 } else { self.id }, self.seen)
    }

    /// A line as it is written to the backlog file. One still waiting is kept without
    /// its translation.
    fn kept(&self) -> backlog::Kept {
        let done = match &self.translation {
            Translation::Done(spans) => Some(spans.clone()),
            _ => None,
        };
        backlog::Kept { seen: self.seen, character: self.character.clone(), line: self.line.clone(), done }
    }

    /// A line of the last run, back in the overlay. What it was still waiting for then
    /// will not come now, so it is shown as it is; its [T] link asks again.
    fn restored(kept: backlog::Kept) -> Self {
        let translation = kept.done.map_or(Translation::NotNeeded, Translation::Done);
        Self { id: 0, seen: kept.seen, character: kept.character, line: kept.line, translation }
    }

    /// The line as the game words and colors it, with the body in English when there is
    /// one. With `names`, the speaker's name is followed by what it is in English, once
    /// that is known.
    fn job(&self, font: &egui::FontId, row: f32, width: f32, names: Option<&HashMap<String, Option<String>>>) -> LayoutJob {
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        let (body, dim, note) = match &self.translation {
            Translation::NotNeeded => (&self.line.body, 1.0, String::new()),
            Translation::Pending(awaiting) => (&self.line.body, PENDING_DIM, format!(" ({} pending)", awaiting.noun())),
            Translation::Failed(awaiting) => (&self.line.body, 1.0, format!(" ({} failed)", awaiting.noun())),
            Translation::Done(english) => (english, 1.0, String::new()),
        };
        let aside = Color32::from_gray(150);
        let speaker = self.line.speaker.as_str();
        let mut english = names.and_then(|names| names.get(speaker)).and_then(|english| english.as_deref());
        let prefix = self.line.prefix.iter().map(|span| (span, 1.0, markup::UNNAMED));
        for (span, brightness, pending) in prefix.chain(body.iter().map(|span| (span, dim, markup::PENDING))) {
            let [r, g, b] = span.color.unwrap_or(self.line.color);
            let color = Color32::from_rgb(r, g, b).gamma_multiply(brightness);
            // What the game keeps from the addon says so until it is read off the screen.
            let text = markup::shown(&span.text, pending);
            // The first time the speaker's name comes up, its English goes right after it.
            let name_ends = english.and_then(|_| text.find(speaker)).map(|at| at + speaker.len());
            let (before, after) = text.split_at(name_ends.unwrap_or(text.len()));
            job.append(before, 0.0, row_format(font.clone(), row, color));
            if let Some(english) = english.filter(|_| name_ends.is_some()) {
                job.append(&format!(" ({english})"), 0.0, row_format(font.clone(), row, aside));
            }
            if name_ends.is_some() {
                english = None;
            }
            job.append(after, 0.0, row_format(font.clone(), row, color));
        }
        job.append(&note, 0.0, row_format(font.clone(), row, aside));
        job
    }
}

pub struct CompanionApp {
    config: Arc<Mutex<Config>>,
    draft: Config,
    events: Receiver<UiEvent>,
    interactive: Sender<Job>,
    lines: VecDeque<OverlayLine>,
    /// The character played, as the addon last named it; empty until it does.
    character: String,
    /// The character whose lines the Chat history tab shows, if not the one played.
    history_of: Option<String>,
    status: String,
    notice: String,
    /// What became of the last reply, said on the Translate tab.
    reply_note: String,
    reply: String,
    locked: bool,
    overlay_start: egui::Pos2,
    overlay_rect: Option<egui::Rect>,
    test_result: String,
    /// The report on the Status tab was copied.
    report_copied: bool,
    strip_status: String,
    /// What the text block's reader is doing, for the Status tab, and in full for the report.
    block_status: String,
    block_detail: String,
    passes: crate::diag::Passes,
    /// The overlay's lines changed since the backlog file was written, and when it was.
    backlog_changed: bool,
    backlog_written: Instant,
    /// Chinese player names and what they are in English, `None` when there was nothing
    /// to add: kept from one run to the next. Then the service that said so, and the
    /// names asked for in this run.
    names: HashMap<String, Option<String>>,
    names_by: Backend,
    asked: HashSet<String>,
    /// The tab the overlay was anchored to before anchoring was turned off.
    last_anchor: Option<String>,
    /// The settings as last written to the file, and as they were when the companion
    /// started, which Undo goes back to.
    saved: Config,
    opened: Config,
    /// When the settings last differed from the file's.
    changed_at: Option<Instant>,
    undo_asked: bool,
    /// The tab being pictured and since when; see `shots`.
    shot: Option<(usize, Instant)>,
    wow_view: WowView,
    /// When the whole font texture was last sent; see `refresh_font_texture`.
    font_texture_sent: Instant,
    /// New overlay text arrived, so the font texture is re-sent after this frame.
    font_texture_stale: bool,
    chat_windows: Vec<ChatWindow>,
    /// The version of the addon the game holds, once the addon has told it.
    addon_version: Option<crate::protocol::AddonVersion>,
    /// Whether the overlay was on a chat tab last frame, and where it was last sent.
    overlay_anchored: bool,
    overlay_sent: Option<egui::Pos2>,
    /// The size last wanted of the overlay's window, and the other size it was last seen
    /// to have without a change of the wanted one.
    overlay_wanted: Option<egui::Vec2>,
    overlay_off: Option<egui::Vec2>,
    overlay_hidden: bool,
    /// The settings show the fields for typing an endpoint, or a Claude model, by hand.
    custom_endpoint: bool,
    custom_claude_model: bool,
    /// The last mouse wheel count the addon reported for each chat window, and the steps
    /// over the overlay's tab that the overlay has not scrolled by yet.
    wheel_counts: HashMap<String, i64>,
    wheel_steps: f32,
    /// The companion hears the system's scroll events itself (see `mouse`), so the
    /// addon's counts are not used.
    own_wheel: bool,
    /// The overlay's scroll bar as last laid out, if the lines do not all fit; how far
    /// below its top the handle is held; and how far a drag has yet to scroll the
    /// overlay, in points up.
    bar: Option<Bar>,
    bar_grab: f32,
    bar_scroll: Option<f32>,
    /// While earlier lines are in view, the line at the top of the view: how far down
    /// the text it began, and how far the overlay was scrolled. The view stays on it
    /// when lines above it are dropped, added or worded anew.
    held: Option<(LineKey, f32, f32)>,
    /// How far down its text the overlay's view was put to end at the last line.
    bottom: f32,
    /// Where the overlay is on screen while it is shown and lets the pointer through,
    /// and where its scroll bar can be grabbed, for `mouse`; and whether the pointer is
    /// over the overlay, which `mouse` tells.
    places: crate::mouse::Shared,
    hovered: bool,
    tab: Tab,
    /// Where the last reply stands; shown as a pill on the overlay.
    reply_state: ReplyState,
    /// The reply box is open, and whether it still has to take the keyboard.
    reply_box: bool,
    reply_box_focus: bool,
    /// How tall the reply box's contents were when last drawn; the box is made that tall.
    reply_box_height: f32,
    /// The game's App button asked for this window to come forward.
    show_window: bool,
    /// A pop-up wants the window in front: shown and focused, at its usual level.
    raise_window: bool,
    /// This window was hidden with its Hide button.
    window_hidden: bool,
    /// The window has been on screen, so having no rectangle now means it is minimized.
    window_placed: bool,
    /// The game's App button brought this window over the game, where it still is.
    window_summoned: bool,
    /// Whether the companion was the app in front at the last look.
    was_active: bool,
    updates: Updates,
    /// An update put a new companion in place of this one, which is to start it and quit.
    restart: bool,
    prompt: Option<Prompt>,
    /// Each is said once: that the addon is missing, that the game shows no strip.
    install_offered: bool,
    no_strip_said: bool,
    /// Since when the game has been in front without its strip.
    without_strip: Option<Instant>,
    opened_at: Instant,
}

/// How often GitHub is asked for the releases while the companion runs.
const RELEASES_EVERY: Duration = Duration::from_secs(30 * 60);
/// How often the addon's folder is looked at.
const ADDON_EVERY: Duration = Duration::from_secs(3);
/// How long the addon may talk without saying its version before it is taken for one
/// from before it did. It says it every 5 seconds.
const SILENT_AFTER: Duration = Duration::from_secs(15);

/// What the Update tab knows.
struct Updates {
    ui: UiSender,
    /// The releases that can be installed, newest first, and when they were asked for.
    releases: Vec<update::Release>,
    asked: Option<Instant>,
    /// Why the releases are not known, or why an update failed.
    problem: String,
    /// What an update under way is doing.
    step: Option<String>,
    /// The AddOns folders of the games found on this computer.
    found: Vec<PathBuf>,
    /// The AddOns folder looked after, what it holds of the addon, and when that was read.
    folder: Option<PathBuf>,
    addon: Addon,
    read: Option<Instant>,
    /// Since when the addon in the game has been heard from.
    heard: Option<Instant>,
    advice: Advice,
    /// The releases have arrived once, so updating without asking has had its turn.
    started: bool,
    /// Since when the player has been waiting for the releases they asked for.
    checking: Option<Instant>,
}

/// How long the player's "Check for updates" may go unanswered before a box says it is
/// under way, and before it says the server cannot be reached.
const CHECK_SHOWN_AFTER: Duration = Duration::from_secs(1);
const CHECK_GIVEN_UP: Duration = Duration::from_secs(5);

/// Something to tell the player in a box over the companion's window.
#[derive(Clone, Copy, PartialEq)]
enum Prompt {
    /// The addon's files are not in the game: offers to put them there.
    Install,
    /// The addon was just put in place.
    Installed,
    /// The companion started again as a new version, the addon replaced before it.
    Updated,
    /// The game is in front but shows no pixel strip.
    NoStrip,
    /// The player asked for the releases: they are awaited, or what they say.
    Checked,
}

/// How long the game may be in front without its strip before the companion says so.
/// The login and character screens, loading screens and cutscenes show none either.
const NO_STRIP_AFTER: Duration = Duration::from_secs(25);
/// How long after starting the companion looks for the strip before it asks about an
/// addon whose files are missing.
const INSTALL_ASKED_AFTER: Duration = Duration::from_secs(3);

/// Why the game may show no strip, and what to do about it.
const NO_STRIP_HELP: &[&str] = &[
    "In the game's AddOns list (on the character screen, or Esc > AddOns), tick Nai Ma Speak. If it is greyed out, tick \"Load out of date AddOns\" too.",
    "Type /reload in the game's chat.",
    "Keep the pixel block visible: nothing may cover it.",
    #[cfg(target_os = "macos")]
    "Give the companion the Screen Recording permission, in System Settings > Privacy & Security.",
];

/// Where a reply typed in English stands.
enum ReplyState {
    Idle,
    Translating,
    /// Copied for pasting; goes back to idle a little later.
    Copied(Instant),
    /// Not translated, and why.
    Failed(String),
    /// Translated into this, but it is longer than one chat message, so it was not copied.
    TooLong(String),
}

/// How tall the companion window's own title bar is: its buttons and the space around them.
const TITLE_BAR_HEIGHT: f32 = 46.0;
/// Where a new line goes among the overlay's lines, given their numbers: at the end,
/// or, for a line of the chat that arrives late (the addon sends its last lines again
/// for a companion that missed them), before the lines that came after it in the game.
fn place(lines: impl ExactSizeIterator<Item = Option<u64>>, new: Option<u64>) -> usize {
    let count = lines.len();
    let Some(new) = new else { return count };
    lines.into_iter().position(|number| number.is_some_and(|number| number > new)).unwrap_or(count)
}

/// How far back the lines brought back at the start may go, in minutes, as offered.
const RESTORED: [(u64, &str); 7] = [
    (0, "None"),
    (10, "Those of the last 10 minutes"),
    (60, "Those of the last hour"),
    (6 * 60, "Those of the last 6 hours"),
    (24 * 60, "Those of the last day"),
    (7 * 24 * 60, "Those of the last week"),
    (u64::MAX, "All that are kept"),
];

/// The backlog file is written at most this often.
const BACKLOG_EVERY: Duration = Duration::from_secs(2);
/// How long settings are left alone before they are written to the file.
const SAVE_AFTER: Duration = Duration::from_millis(500);
/// How long the overlay says a reply was copied.
const COPIED_SHOWN: Duration = Duration::from_secs(6);
/// How far above the chat window the reply box opens, past the tab row.
const REPLY_BOX_TITLE: &str = "Nai Ma Speak reply";
/// The overlay's window is found among the windows on screen by this.
pub const OVERLAY_TITLE: &str = "Nai Ma Speak overlay";
const REPLY_BOX_GAP: f32 = 34.0;

/// Draws a window of its own, as `show_viewport_immediate` does, and says whether it did.
/// eframe (0.36 and 0.37) cannot open a new window in a pass it starts from a timer while
/// the main window is hidden: it skips the window without a word, and egui panics because
/// the window's contents were never drawn. That one panic is caught here and the window
/// opens in the next pass, which is asked for in a way that can open windows. The fix is
/// on egui's main branch (`new_events` in eframe's run.rs); this can go once it is released.
fn show_window(ctx: &egui::Context, id: ViewportId, builder: ViewportBuilder, ui: impl FnMut(&mut egui::Ui, egui::ViewportClass)) -> bool {
    let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ctx.show_viewport_immediate(id, builder, ui)));
    match drawn {
        Ok(()) => true,
        Err(panic) if crate::diag::is_unopened_window(panic_message(&*panic)) => {
            ctx.request_repaint();
            false
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// What a caught panic said, if it said it in words.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> &str {
    let message = panic.downcast_ref::<String>().map(String::as_str);
    message.or(panic.downcast_ref::<&str>().copied()).unwrap_or("")
}

fn reply_id() -> ViewportId {
    ViewportId::from_hash_of("reply")
}

/// The sections of the companion window.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Backend,
    Overlay,
    Status,
    Update,
    History,
    /// Typing a reply in the companion, for use outside the game.
    Translate,
}

impl Tab {
    /// Typing a reply here comes last: in the game its own Translate button does that.
    const ALL: [(Tab, &'static str); 6] = [
        (Tab::Backend, "Backend"),
        (Tab::Overlay, "Overlay"),
        (Tab::Status, "Status"),
        (Tab::Update, "Update"),
        (Tab::History, "Chat history"),
        (Tab::Translate, "Translate"),
    ];
}

/// Smallest companion window that shows every control with Settings closed.
pub const MIN_WIDTH: f32 = 560.0;
pub const MIN_HEIGHT: f32 = 320.0;
/// The size the companion window opens at: room for the tallest tab.
pub const START_SIZE: [f32; 2] = [620.0, 560.0];

const OFF_SCREEN: f32 = -32000.0;
/// Whether a hidden overlay is moved off screen; see `overlay`.
const PARK_HIDDEN_OVERLAY: bool = !cfg!(target_os = "macos");

/// A drop-down of ready-made choices and, last, "Custom". Returns what was clicked, if
/// anything: the index of a ready-made choice, or `None` for Custom.
fn preset_combo(ui: &mut egui::Ui, id: &str, labels: &[&str], chosen: Option<usize>) -> Option<Option<usize>> {
    let mut picked = None;
    let shown = chosen.map_or(CUSTOM_LABEL, |index| labels[index]);
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(shown).show_ui(ui, |ui| {
        for (index, label) in labels.iter().enumerate() {
            if ui.selectable_label(chosen == Some(index), *label).clicked() {
                picked = Some(Some(index));
            }
        }
        if ui.selectable_label(chosen.is_none(), CUSTOM_LABEL).clicked() {
            picked = Some(None);
        }
    });
    picked
}

/// A setting that is a number: its name, then a slider.
/// Text in rows of one height, `row`, whatever the fonts its characters come from: the
/// overlay scrolls by whole rows.
fn row_format(font: egui::FontId, row: f32, color: Color32) -> TextFormat {
    TextFormat { line_height: Some(row), ..TextFormat::simple(font, color) }
}

/// One tab of a row: its name in a shape open at the bottom. The chosen one has its
/// page's color, to be joined to it; the others are a little lower and of another color.
fn tab_shape(ui: &mut egui::Ui, name: &str, selected: bool, page: Color32, other: Color32) -> egui::Response {
    let color = if selected { Color32::WHITE } else { theme::GOLD };
    let text = ui.painter().layout_no_wrap(name.to_string(), theme::heading_font(15.0), color);
    let (rect, response) = ui.allocate_exact_size(text.size() + egui::vec2(28.0, 14.0), egui::Sense::click());
    let shape = if selected { rect } else { rect.with_min_y(rect.top() + 3.0) };
    let (fill, edge) = match (selected, response.hovered()) {
        (true, _) => (page, theme::BORDER),
        (false, true) => (page, theme::BORDER_FIELD),
        (false, false) => (other, theme::BORDER_DIM),
    };
    let corners = egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 };
    ui.painter().rect(shape, corners, fill, egui::Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    ui.painter().galley(shape.center() - text.size() / 2.0, text, color);
    response
}

fn slider<N: egui::emath::Numeric>(ui: &mut egui::Ui, name: &str, value: &mut N, range: std::ops::RangeInclusive<N>) {
    ui.label(theme::label(name));
    ui.add(egui::Slider::new(value, range));
}

/// Settles the release to use. Updating automatically follows the newest release;
/// otherwise it is a named one: the one installed, until another is picked.
fn name_release(settings: &mut Config) {
    if settings.auto_update {
        settings.version.clear();
    } else if settings.version.is_empty() {
        settings.version = Version::own().to_string();
    }
}

/// The release to move to, if it is not the one installed: the one picked, or else the
/// newest once it is newer. Updating automatically never goes back to an earlier one.
/// What an update of the companion does, said beside its button.
fn update_note() -> String {
    let mut note = "It replaces the addon, then the companion, which starts again.".to_string();
    if cfg!(target_os = "macos") {
        note += " macOS will then ask again for the Screen Recording permission.";
    }
    note
}

fn wanted(releases: &[update::Release], settings: &Config) -> Option<Version> {
    let own = Version::own();
    let picked = Version::parse(&settings.version).filter(|picked| *picked != own && !settings.auto_update);
    match picked {
        Some(picked) => releases.iter().map(|release| release.version).find(|version| *version == picked),
        None => releases.first().map(|release| release.version).filter(|newest| *newest > own),
    }
}

fn overlay_id() -> ViewportId {
    ViewportId::from_hash_of("overlay")
}

impl CompanionApp {
    pub fn new(
        config: Arc<Mutex<Config>>,
        events: Receiver<UiEvent>,
        interactive: Sender<Job>,
        ui: UiSender,
        own_wheel: bool,
        places: crate::mouse::Shared,
    ) -> Self {
        let mut draft = config.lock().unwrap().clone();
        // Before the settings are remembered for Undo, which this is no change for.
        name_release(&mut draft);
        let overlay_start = egui::pos2(draft.overlay_x, draft.overlay_y);
        let lines: VecDeque<OverlayLine> = backlog::load(draft.restore_minutes).into_iter().map(OverlayLine::restored).collect();
        let named = backlog::load_names();
        Self {
            config,
            events,
            interactive,
            character: lines.back().map(|line| line.character.clone()).unwrap_or_default(),
            history_of: None,
            lines,
            status: "Ready".into(),
            notice: String::new(),
            reply_note: String::new(),
            reply: String::new(),
            locked: true,
            overlay_start,
            overlay_rect: None,
            passes: crate::diag::Passes::new(),
            backlog_changed: false,
            backlog_written: Instant::now(),
            names: named.names,
            names_by: named.by,
            asked: HashSet::new(),
            last_anchor: None,
            saved: draft.clone(),
            opened: draft.clone(),
            changed_at: None,
            undo_asked: false,
            shot: None,
            wow_view: WowView::Unknown,
            font_texture_sent: Instant::now(),
            font_texture_stale: false,
            chat_windows: Vec::new(),
            addon_version: None,
            overlay_anchored: false,
            overlay_sent: None,
            overlay_wanted: None,
            overlay_off: None,
            overlay_hidden: false,
            custom_endpoint: draft.endpoint_preset().is_none(),
            custom_claude_model: draft.claude_preset().is_none(),
            wheel_counts: HashMap::new(),
            wheel_steps: 0.0,
            own_wheel,
            bar: None,
            bar_grab: 0.0,
            bar_scroll: None,
            held: None,
            bottom: 0.0,
            places,
            hovered: false,
            tab: Tab::Backend,
            reply_state: ReplyState::Idle,
            reply_box: false,
            reply_box_focus: false,
            reply_box_height: 56.0,
            show_window: false,
            raise_window: false,
            window_hidden: false,
            window_placed: false,
            window_summoned: false,
            was_active: true,
            test_result: String::new(),
            report_copied: false,
            strip_status: "Starting the pixel block reader".into(),
            block_status: crate::strip::BLOCK_UNUSED.into(),
            block_detail: crate::strip::BLOCK_UNUSED.into(),
            updates: Updates {
                ui,
                releases: Vec::new(),
                asked: None,
                problem: String::new(),
                step: None,
                found: update::addon_folders(),
                folder: None,
                addon: Addon::Unknown,
                read: None,
                heard: None,
                advice: Advice::Nothing,
                started: false,
                checking: None,
            },
            restart: false,
            // Started again by an update: says so, and that the game has to load the addon.
            prompt: std::env::var_os(config::JUST_UPDATED).map(|_| Prompt::Updated),
            install_offered: false,
            no_strip_said: false,
            without_strip: None,
            opened_at: Instant::now(),
            draft,
        }
    }

    /// Takes note of the character the addon names. Lines that arrived before any was
    /// named are that character's.
    fn play(&mut self, character: String) {
        if character.is_empty() || character == self.character {
            return;
        }
        for line in self.lines.iter_mut().filter(|line| line.character.is_empty()) {
            line.character = character.clone();
        }
        self.character = character;
        self.history_of = None;
        self.font_texture_stale = true;
        self.backlog_changed = true;
    }

    /// The lines to show for `character`: its own, or with chat not kept apart the last
    /// of all characters, as many as one character may have.
    fn lines_of<'a>(&'a self, character: &'a str) -> impl Iterator<Item = &'a OverlayLine> {
        let apart = self.draft.chat_per_character;
        let hidden = if apart { 0 } else { self.lines.len().saturating_sub(self.draft.max_lines.max(1)) };
        self.lines.iter().skip(hidden).filter(move |line| !apart || line.character == character)
    }

    fn push_line(&mut self, mut line: OverlayLine) {
        let number = line.line.number;
        // The same number again is the line worded anew, with a link now named in
        // English: it takes the earlier one's place, and keeps showing its translation
        // until its own arrives.
        // Numbers are a character's own: each login counts anew.
        let own = |other: &OverlayLine| other.character == line.character;
        if let Some(earlier) = self.lines.iter_mut().find(|other| own(other) && number.is_some() && other.line.number == number) {
            if let (Translation::Pending(_), Translation::Done(_)) = (&line.translation, &earlier.translation) {
                line.translation = std::mem::replace(&mut earlier.translation, Translation::NotNeeded);
            }
            line.seen = earlier.seen;
            *earlier = line;
        } else {
            let place = place(self.lines.iter().map(|other| other.line.number.filter(|_| own(other))), number);
            let character = line.character.clone();
            self.lines.insert(place, line);
            // Each character has as many lines as are kept, whether or not they are shown
            // apart, so that telling them apart again finds them all.
            let counted = |line: &OverlayLine| line.character == character;
            while self.lines.iter().filter(|line| counted(line)).count() > self.draft.max_lines.max(1) {
                let oldest = self.lines.iter().position(counted).expect("counted above");
                self.lines.remove(oldest);
            }
        }
        self.font_texture_stale = true;
        self.backlog_changed = true;
    }

    /// Writes the overlay's lines to the backlog file a little after they change, so a
    /// burst of chat is one write.
    fn keep_backlog(&mut self, ctx: &egui::Context) {
        if !self.backlog_changed {
            return;
        }
        match BACKLOG_EVERY.checked_sub(self.backlog_written.elapsed()) {
            Some(left) => ctx.request_repaint_after(left),
            None => self.write_backlog(),
        }
    }

    fn write_backlog(&mut self) {
        let kept: Vec<backlog::Kept> = self.lines.iter().map(OverlayLine::kept).collect();
        backlog::save(&kept);
        backlog::save_names(self.names_by, &self.names, self.lines.iter().map(|line| line.line.speaker.as_str()));
        self.backlog_changed = false;
        self.backlog_written = Instant::now();
    }

    /// Sends the whole font atlas to the GPU again, after new overlay text and
    /// every few seconds anyway.
    ///
    /// egui normally uploads only the glyphs added since the last frame. On
    /// macOS that stopped working once after some hours: every glyph
    /// rasterized from then on drew as fragments of other glyphs in both
    /// windows until the app was restarted. Atlas growth, light/dark theme
    /// switches, window resizes and overlay hiding did not reproduce it, so
    /// rather than guess at the trigger the companion re-sends the complete
    /// atlas, which repairs the texture whatever went wrong. The copy is a few
    /// megabytes, so it is cheap at this rate.
    fn refresh_font_texture(&mut self, ctx: &egui::Context) {
        let due = self.font_texture_stale || self.font_texture_sent.elapsed() >= FONT_TEXTURE_REFRESH;
        if !due {
            return;
        }
        let image = ctx.fonts(|fonts| fonts.image());
        let delta = egui::epaint::ImageDelta::full(image, egui::epaint::TextureAtlas::texture_options());
        ctx.tex_manager().write().set(egui::TextureId::default(), delta);
        if self.font_texture_stale {
            // The overlay was painted before this upload; show it again with the repaired texture.
            ctx.request_repaint();
        }
        self.font_texture_sent = Instant::now();
        self.font_texture_stale = false;
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                UiEvent::Line { id, line, awaiting } => {
                    let translation = awaiting.map_or(Translation::NotNeeded, Translation::Pending);
                    self.push_line(OverlayLine { id, seen: backlog::now(), character: self.character.clone(), line, translation });
                }
                UiEvent::Translated { id, english } => {
                    if let Some(line) = self.lines.iter_mut().rev().find(|line| line.id == id) {
                        line.translation = Translation::Done(markup::carry_colors(&english, &line.line.body));
                        self.font_texture_stale = true;
                        self.backlog_changed = true;
                    }
                }
                UiEvent::Explained { id, explanation } => {
                    if let Some(line) = self.lines.iter_mut().rev().find(|line| line.id == id) {
                        line.translation = Translation::Done(explanation);
                        self.font_texture_stale = true;
                        self.backlog_changed = true;
                    }
                }
                UiEvent::Named { name, english } => {
                    // A name that came back as it went has nothing to add.
                    let english = Some(english).filter(|english| !english.is_empty() && *english != name);
                    self.names.insert(name, english);
                    self.font_texture_stale = true;
                    self.backlog_changed = true;
                }
                UiEvent::Failed { id } => {
                    if let Some(line) = self.lines.iter_mut().rev().find(|line| line.id == id) {
                        if let Translation::Pending(awaiting) = line.translation {
                            line.translation = Translation::Failed(awaiting);
                        }
                    }
                }
                UiEvent::ReplyReady { english, chinese, copied } => {
                    self.reply_note = if copied {
                        format!("Copied \"{chinese}\" for \"{english}\". Paste it into WoW chat.")
                    } else {
                        format!("Not copied: \"{chinese}\" is too long for WoW chat. Say it in fewer words.")
                    };
                    self.reply_state = if copied { ReplyState::Copied(Instant::now()) } else { ReplyState::TooLong(chinese) };
                }
                UiEvent::ReplyFailed { english, reason } => {
                    // The English goes back into the box, for another try when it is next opened.
                    self.reply = english;
                    self.reply_state = ReplyState::Failed(reason);
                }
                UiEvent::Command(Command::OpenReply) => {
                    // The game's button opens the box, and closes it when it is open.
                    self.reply_box = !self.reply_box;
                    self.reply_box_focus = self.reply_box;
                }
                UiEvent::Command(Command::OpenSettings) => self.show_window = true,
                UiEvent::Command(Command::Reply(english)) => self.send_reply(english),
                UiEvent::TestResult { result, seconds } => {
                    let backend = self.config.lock().unwrap().backend.label();
                    self.test_result = match result {
                        Ok(english) if crate::text::has_chinese(&english) => {
                            format!("{backend} answered but did not translate ({seconds:.1} s): {english}")
                        }
                        Ok(english) => {
                            format!("{backend} works ({seconds:.1} s): {} -> {english}", crate::worker::TEST_LINE)
                        }
                        Err(e) => format!("{backend} test failed: {e}"),
                    };
                }
                UiEvent::Releases(Ok(releases)) => {
                    let versions: Vec<String> = releases.iter().map(|release| release.version.to_string()).collect();
                    crate::diag::log(format!("releases: {}", versions.join(", ")));
                    self.updates.releases = releases;
                    self.updates.problem.clear();
                    self.update_unasked();
                    self.checked();
                }
                UiEvent::Releases(Err(problem)) => {
                    crate::diag::log(format!("releases: {problem}"));
                    self.updates.problem = problem;
                    self.checked();
                }
                UiEvent::UpdateStep(step) => self.updates.step = Some(step),
                UiEvent::Updated { version, companion, result } => {
                    self.updates.step = None;
                    self.updates.read = None;
                    match result {
                        Ok(()) => {
                            crate::diag::log(format!("updated to {version}{}", if companion { "" } else { ": the addon only" }));
                            self.restart = companion;
                            if !companion {
                                self.prompt = Some(Prompt::Installed);
                                self.raise_window = true;
                            }
                        }
                        Err(problem) => self.updates.problem = format!("The update to v{version} failed: {problem}"),
                    }
                }
                UiEvent::Strip(text) => self.strip_status = text,
                UiEvent::TextBlock { status, detail } => (self.block_status, self.block_detail) = (status, detail),
                UiEvent::AddonVersion(version) => {
                    if self.addon_version.as_ref() != Some(&version) {
                        crate::diag::log(format!("addon in the game: {version:?}"));
                    }
                    self.addon_version = Some(version);
                }
                UiEvent::Character(character) => self.play(character),
                UiEvent::WowView(view) => self.wow_view = view,
                UiEvent::ChatWindows(windows) => {
                    // Once, and when tabs come or go: not each time one is selected or moved.
                    let names = |windows: &[layout::ChatWindow]| windows.iter().map(|window| window.name.clone()).collect::<Vec<_>>();
                    if names(&windows) != names(&self.chat_windows) {
                        crate::diag::log(format!("chat windows: {windows:?}"));
                    }
                    self.chat_windows = windows;
                    self.updates.heard.get_or_insert_with(Instant::now);
                }
                UiEvent::Scrolled(steps) => self.wheel_steps += steps,
                UiEvent::Hovered(hovered) => self.hovered = hovered,
                UiEvent::BarDragged { y, grabbed } => {
                    if let Some(bar) = self.bar {
                        if grabbed {
                            self.bar_grab = bar.grab(y);
                        }
                        self.bar_scroll = Some(bar.offset - bar.offset_at(y - self.bar_grab));
                    }
                }
                UiEvent::Wheel { name, count } => {
                    // The first count only sets the starting point: its steps were made
                    // before the companion was watching. So does a count far from the
                    // last: the addon started counting anew.
                    let before = self.wheel_counts.insert(name.clone(), count);
                    let anchored = layout::anchor(&self.chat_windows, &self.draft.anchor_tab);
                    if let (Some(before), Some(window), false) = (before, anchored, self.own_wheel) {
                        let steps = count - before;
                        if window.name == name && steps != 0 && steps.abs() <= MOST_WHEEL_STEPS {
                            self.wheel_steps += steps as f32;
                        }
                    }
                }
                UiEvent::Status(text) => {
                    if text != self.status {
                        crate::diag::log(format!("status: {text}"));
                    }
                    self.status = text;
                }
            }
        }
    }

    /// For looking at the window without sitting at the screen: with NAIMASPEAK_SHOTS set
    /// to a folder, saves a picture of this window on each tab and of the reply box there, then quits.
    fn shots(&mut self, ctx: &egui::Context) {
        let Some(folder) = std::env::var_os("NAIMASPEAK_SHOTS") else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(100));
        if self.shot.is_none() {
            // Above other windows, or a covered window is not drawn and pictures go stale.
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            // On the sharpest display there is, for pictures worth showing.
            let sharpest = xcap::Monitor::all().unwrap_or_default().into_iter().max_by(|a, b| {
                a.scale_factor().unwrap_or(1.0).total_cmp(&b.scale_factor().unwrap_or(1.0))
            });
            if let Some((Ok(x), Ok(y))) = sharpest.map(|monitor| (monitor.x(), monitor.y())) {
                let corner = egui::pos2(x as f32 + 120.0, y as f32 + 120.0);
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::OuterPosition(corner));
            }
        }
        let (step, since) = self.shot.get_or_insert((0, Instant::now()));
        // The first picture waits for what the addon says every few seconds: its
        // version and where the chat windows are.
        let wait = if *step == 0 { 7000 } else { 900 };
        if since.elapsed() < Duration::from_millis(wait) {
            return;
        }
        // The tabs of the main window one by one, then the reply box.
        let (title, name) = match Tab::ALL.get(*step) {
            Some(_) => ("Speak", format!("tab-{step}")),
            None => (REPLY_BOX_TITLE, "reply-box".to_string()),
        };
        let own = xcap::Window::all().unwrap_or_default().into_iter().find(|window| {
            window.pid().ok() == Some(std::process::id()) && window.title().is_ok_and(|found| found.contains(title))
        });
        match own.map(|window| window.capture_image()) {
            Some(Ok(image)) => {
                let _ = image.save(std::path::Path::new(&folder).join(format!("{name}.png")));
            }
            Some(Err(e)) => crate::diag::log(format!("no picture of {name}: {e}")),
            None => crate::diag::log(format!("no picture of {name}: window not found")),
        }
        *step += 1;
        *since = Instant::now();
        match Tab::ALL.get(*step) {
            Some((tab, _)) => self.tab = *tab,
            None if !self.reply_box => self.reply_box = true,
            None => {
                // The report of the Status tab's button too, to read without clicking it.
                let report = crate::diag::report(&self.state_for_report());
                let _ = std::fs::write(std::path::Path::new(&folder).join("report.txt"), report);
                std::process::exit(0)
            }
        }
    }

    /// With names translated, asks for each Chinese speaker's name once, and again of
    /// another service once that is the one in use.
    fn ask_for_names(&mut self) {
        if !self.draft.translate_names {
            return;
        }
        if self.names_by != self.saved.backend {
            self.names_by = self.saved.backend;
            self.names.clear();
            self.asked.clear();
        }
        for line in &self.lines {
            let name = &line.line.speaker;
            if crate::text::has_chinese(name) && !self.names.contains_key(name) && self.asked.insert(name.clone()) {
                let _ = self.interactive.send(Job::Name { name: name.clone() });
            }
        }
    }

    fn send_reply(&mut self, english: String) {
        let _ = self.interactive.send(Job::Reply { text: english });
        self.reply_state = ReplyState::Translating;
    }

    /// What went wrong with the last reply, if something did, and the color to say it in.
    /// WoW's chat box holds 255 bytes, and a Chinese character takes 3 of them.
    fn reply_problem(&self) -> Option<(String, Color32)> {
        match &self.reply_state {
            ReplyState::Failed(reason) => Some((format!("Not translated: {reason} Enter tries again."), theme::BAD)),
            ReplyState::TooLong(chinese) => {
                let bytes = chinese.len();
                Some((format!("Not copied: {bytes} of {WOW_CHAT_BYTES} bytes. Say it in fewer words."), theme::GOLD))
            }
            _ => None,
        }
    }

    /// Copies a reply that is too long for one chat message all the same.
    fn copy_anyway(&mut self, ctx: &egui::Context) {
        if let ReplyState::TooLong(chinese) = &self.reply_state {
            ctx.copy_text(chinese.clone());
            self.reply_state = ReplyState::Copied(Instant::now());
            self.reply_note = "Copied the long reply. WoW will cut it at 255 bytes.".into();
        }
    }

    /// The small window for typing a reply, opened by the game's Translate button above the
    /// chat window. Enter sends the text off and closes it at once, so it never sits over
    /// the game while the translation is on its way; the overlay's pill shows that.
    fn reply_box(&mut self, ctx: &egui::Context) {
        if !self.reply_box {
            return;
        }
        let window = layout::anchor(&self.chat_windows, &self.draft.anchor_tab).map(|window| window.rect);
        let area = window.or(self.overlay_rect.map(|r| [r.min.x, r.min.y, r.width(), r.height()]));
        let width = area.map_or(520.0, |area| area[2].clamp(380.0, 720.0));
        let mut builder = ViewportBuilder::default()
            .with_title(REPLY_BOX_TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_active(true)
            .with_inner_size([width, self.reply_box_height]);
        if let Some(area) = area {
            builder = builder.with_position([area[0], area[1] - self.reply_box_height - REPLY_BOX_GAP]);
        }
        let problem = self.reply_problem();
        let edge = problem.as_ref().map_or(theme::BORDER, |(_, color)| *color);
        let too_long = matches!(self.reply_state, ReplyState::TooLong(_));
        let take_focus = std::mem::take(&mut self.reply_box_focus);
        let (mut submit, mut close, mut copy_anyway) = (false, false, false);
        let mut height = self.reply_box_height;
        let reply = &mut self.reply;
        let shown = show_window(ctx, reply_id(), builder, |root, _class| {
            let ctx = root.ctx().clone();
            if take_focus {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            let frame = theme::popup(edge).inner_margin(egui::Margin::symmetric(12, 10));
            egui::CentralPanel::default().frame(frame).show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.label(theme::heading("Translate", 16.0));
                    let edit = ui.add(theme::field(reply));
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submit = !reply.trim().is_empty();
                    } else {
                        // The box is only ever open to be typed in.
                        edit.request_focus();
                    }
                });
                if let Some((note, color)) = &problem {
                    ui.horizontal(|ui| {
                        if too_long {
                            copy_anyway = ui.add(theme::button("Copy anyway").small()).clicked();
                        }
                        ui.add(egui::Label::new(RichText::new(note).size(11.5).color(*color)).truncate());
                    });
                }
                // A border's width and the frame's margin below the last row. A box shorter
                // than its contents would lose its bottom border.
                height = ui.cursor().top() - ui.spacing().item_spacing.y + 12.0;
                close = ui.input(|i| i.key_pressed(egui::Key::Escape) || i.viewport().close_requested());
            });
        });
        self.reply_box_height = height;
        // A box that did not open this pass still has to take the keyboard when it does.
        self.reply_box_focus = take_focus && !shown;
        if copy_anyway {
            self.copy_anyway(ctx);
        }
        if submit {
            let english = std::mem::take(&mut self.reply).trim().to_string();
            self.send_reply(english);
        }
        if submit || close || copy_anyway {
            self.reply_box = false;
            crate::focus::activate_wow();
        }
    }

    /// What the overlay's pill says about the last reply: its text, color and whether it
    /// is still under way. Nothing while there is nothing to say.
    fn reply_pill(&mut self, ctx: &egui::Context) -> Option<(String, Color32, bool)> {
        if let ReplyState::Copied(since) = self.reply_state {
            match COPIED_SHOWN.checked_sub(since.elapsed()) {
                Some(left) => ctx.request_repaint_after(left),
                None => self.reply_state = ReplyState::Idle,
            }
        }
        match &self.reply_state {
            ReplyState::Idle => None,
            ReplyState::Translating => Some(("Translating".into(), theme::TEXT, true)),
            ReplyState::Copied(_) => Some(("Copied, paste it".into(), theme::GOOD, false)),
            ReplyState::Failed(_) => Some(("Not translated: press Translate".into(), theme::BAD, false)),
            ReplyState::TooLong(_) => Some(("Too long: press Translate".into(), theme::GOLD, false)),
        }
    }

    /// Hides this window and gives the keyboard back to the game. The overlay stays.
    fn hide_window(&mut self, ctx: &egui::Context) {
        let root = ViewportId::ROOT;
        self.window_hidden = true;
        self.window_summoned = false;
        ctx.send_viewport_cmd_to(root, ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        ctx.send_viewport_cmd_to(root, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(root, ViewportCommand::Visible(false));
        crate::focus::activate_wow();
    }

    /// Shows, hides and brings back this window: over the game, next to the chat window,
    /// when the game's App button asks for it, and away again on a second click.
    fn window_visibility(&mut self, ctx: &egui::Context) {
        let root = ViewportId::ROOT;
        // A minimized window (Cmd+M, or the Window menu) does not come back on a click
        // on the app's icon as long as the companion is the app in front. Hiding it
        // instead behaves the same as the Hide button, which does. egui does not say
        // "minimized" on macOS while running, but a minimized window has no rectangle.
        let has_rect = ctx.input(|i| i.viewport().inner_rect.is_some());
        self.window_placed |= has_rect;
        if self.window_placed && !has_rect && !self.window_hidden {
            self.hide_window(ctx);
        }
        // A click on the app's icon makes the companion the app in front, but macOS
        // leaves its window hidden, because the overlay counts as a window already
        // showing. So the window is brought back here. Opening the reply box also puts
        // the companion in front, and must not bring it back.
        let active = crate::focus::app_is_active().unwrap_or(false);
        let activated = active && !self.was_active && !self.reply_box;
        self.was_active = active;
        if self.window_hidden {
            // Nothing else may ask for a pass while the app waits to be clicked.
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        let raised = std::mem::take(&mut self.raise_window);
        let asked = std::mem::take(&mut self.show_window) && !raised;
        if asked && !self.window_hidden && (self.window_summoned || active) {
            self.hide_window(ctx);
            return;
        }
        if !asked && !raised && !(self.window_hidden && activated) {
            return;
        }
        self.window_hidden = false;
        ctx.send_viewport_cmd_to(root, ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(root, ViewportCommand::Minimized(false));
        if asked {
            // From the game: stay above it, next to the chat window.
            self.window_summoned = true;
            ctx.send_viewport_cmd_to(root, ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            if let Some(window) = layout::anchor(&self.chat_windows, &self.draft.anchor_tab) {
                let [x, y, width, height] = window.rect;
                let own = ctx.input(|i| i.viewport().outer_rect).map_or(START_SIZE[1], |r| r.height());
                let top = (y + height - own).max(y - 300.0);
                ctx.send_viewport_cmd_to(root, ViewportCommand::OuterPosition(egui::pos2(x + width + 24.0, top)));
            }
        }
        ctx.send_viewport_cmd_to(root, ViewportCommand::Focus);
    }

    /// Settings take effect as they are changed, and are written to the file once they
    /// have been left alone for a moment, so dragging a slider does not write it at
    /// every step.
    fn keep_settings(&mut self, ctx: &egui::Context) {
        if self.draft == self.saved {
            return;
        }
        // The translators read this copy, so a new backend or key is used at once.
        *self.config.lock().unwrap() = self.draft.clone();
        let since = *self.changed_at.get_or_insert_with(Instant::now);
        match SAVE_AFTER.checked_sub(since.elapsed()) {
            Some(left) => ctx.request_repaint_after(left),
            None => self.save(),
        }
    }

    /// Starts another copy of the companion and quits this one.
    fn start_again(&mut self, ctx: &egui::Context, just_updated: bool) {
        self.save();
        self.write_backlog();
        match config::start_again(just_updated) {
            Ok(()) => ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close),
            Err(e) => self.notice = format!("Could not restart: {e}"),
        }
    }

    /// Whether the addon's files are known to be missing: from the game's AddOns folder,
    /// or from each of several games' folders. With no folder known, nothing is.
    fn addon_missing(&self) -> bool {
        let updates = &self.updates;
        updates.addon == Addon::Missing || (updates.addon == Addon::Unknown && updates.found.len() > 1)
    }

    /// Raises what the player should be told without having asked: that the addon is
    /// not installed, soon after the companion starts, and that the game shows no pixel
    /// strip, once it has been in front without one for a while. Each once.
    fn raise_prompts(&mut self, ctx: &egui::Context) {
        if std::env::var_os("NAIMASPEAK_SHOTS").is_some() {
            return;
        }
        let looking = self.strip_status == crate::strip::LOOKING;
        let missing = self.addon_missing();
        let mut raise = None;
        if missing && looking && !self.install_offered && self.opened_at.elapsed() > INSTALL_ASKED_AFTER {
            raise = Some(Prompt::Install);
        }
        // In front: on screen with no ordinary window before it.
        let in_front = matches!(&self.wow_view, WowView::Shown { covers, .. } if covers.is_empty());
        // Without the permission macOS is asking for it, and must not be covered.
        if in_front && looking && crate::permission::granted() {
            let since = *self.without_strip.get_or_insert_with(Instant::now);
            if !self.no_strip_said && since.elapsed() > NO_STRIP_AFTER {
                self.no_strip_said = true;
                raise = Some(if missing { Prompt::Install } else { Prompt::NoStrip });
            } else if !self.no_strip_said {
                ctx.request_repaint_after(Duration::from_secs(1));
            }
        } else {
            self.without_strip = None;
        }
        if let Some(prompt) = raise.filter(|_| self.prompt.is_none()) {
            self.install_offered |= prompt == Prompt::Install;
            self.prompt = Some(prompt);
            self.raise_window = true;
        }
    }

    /// The box for `prompt`, over the companion's window.
    fn prompt_box(&mut self, ctx: &egui::Context) {
        let Some(prompt) = self.prompt else {
            return;
        };
        let frame = theme::popup(theme::BORDER).inner_margin(18);
        let mut close = false;
        let shown = egui::Modal::new(egui::Id::new("prompt")).frame(frame).show(ctx, |ui| {
            ui.set_width(400.0);
            let title = match prompt {
                Prompt::Install => "The addon is not installed".to_string(),
                Prompt::Installed => "The addon is installed".to_string(),
                Prompt::Updated => format!("Updated to v{}", Version::own()),
                Prompt::NoStrip => "The game shows no pixel block".to_string(),
                Prompt::Checked => match self.newer() {
                    _ if self.updates.checking.is_some() => "Checking for updates".to_string(),
                    _ if !self.updates.problem.is_empty() => "The releases could not be checked".to_string(),
                    Some(newer) => format!("v{newer} is available"),
                    None => "The companion is up to date".to_string(),
                },
            };
            ui.label(theme::heading(&title, 18.0));
            match prompt {
                Prompt::Install => {
                    ui.label("The companion reads the game's chat through its addon, which is not in the game's AddOns folder.");
                    self.addons_folder_choice(ui);
                }
                Prompt::Installed | Prompt::Updated => {
                    if prompt == Prompt::Updated {
                        ui.label("The companion and its addon were replaced. Your settings are kept.");
                        if cfg!(target_os = "macos") {
                            ui.label("macOS asks for the Screen Recording permission again: allow it, then quit and reopen the companion.");
                        }
                    }
                    ui.label(match self.wow_view {
                        WowView::Shown { .. } => "Type /reload in the game's chat to load the addon.",
                        WowView::Hidden => "The game loads the addon the next time it starts.",
                        WowView::Unknown => "If the game is running, type /reload in its chat to load the addon.",
                    });
                }
                Prompt::NoStrip => {
                    ui.label("The companion reads the game's chat from a small block of colored squares that the addon draws, in the top-left corner of the game unless it was moved. It is nowhere on screen.");
                    for help in NO_STRIP_HELP {
                        ui.label(format!("• {help}"));
                    }
                }
                Prompt::Checked if self.updates.checking.is_some() => {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().color(theme::GOLD));
                        ui.label("Asking GitHub for the releases.");
                    });
                }
                Prompt::Checked if !self.updates.problem.is_empty() => {
                    ui.label(self.updates.problem.clone());
                }
                Prompt::Checked => match self.newer() {
                    Some(_) => {
                        ui.label(format!("This companion is v{}. {}", Version::own(), update_note()));
                        if matches!(self.updates.addon, Addon::Linked(_)) {
                            ui.label(RichText::new("The addon is symlinked, updating will remove the link.").color(theme::GOLD));
                        }
                    }
                    None => {
                        ui.label(format!("v{} is the latest version.", Version::own()));
                    }
                },
            }
            // Why it cannot be installed yet: no folder to put it in, or no release to take it from.
            let plan = self.update_plan(true);
            if let (Prompt::Install, Err(problem)) = (prompt, &plan) {
                ui.label(RichText::new(problem).color(theme::MUTED));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if prompt == Prompt::Install {
                    if ui.add_enabled(plan.is_ok(), theme::button("Install the addon")).clicked() {
                        self.start_update(true);
                        // Where the installing is told, and what went wrong if something does.
                        self.tab = Tab::Status;
                        close = true;
                    }
                    close |= ui.add(theme::button("Not now")).clicked();
                } else if let (Prompt::Checked, Some(newer), true) = (prompt, self.newer(), self.updates.problem.is_empty() && self.updates.checking.is_none()) {
                    if ui.add(theme::button(&format!("Update to v{newer}"))).clicked() {
                        self.update_to(newer);
                        close = true;
                    }
                    close |= ui.add(theme::button("Not now")).clicked();
                } else {
                    close |= ui.add(theme::button("OK")).clicked();
                }
            });
        });
        if close || shown.should_close() {
            // Closing the box gives up waiting for the releases.
            self.updates.checking = None;
            self.prompt = None;
        }
    }

    /// Asks before putting the settings back as they were when the companion started.
    fn undo_question(&mut self, ctx: &egui::Context) {
        if !self.undo_asked {
            return;
        }
        let frame = theme::popup(theme::BORDER).inner_margin(18);
        let asked = egui::Modal::new(egui::Id::new("undo")).frame(frame).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(theme::heading("Undo changes", 18.0));
            ui.label("This will reset the settings to what they were when the companion was opened. Proceed?");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(theme::button("Reset settings")).clicked() {
                    self.draft = self.opened.clone();
                    self.custom_endpoint = self.draft.endpoint_preset().is_none();
                    self.custom_claude_model = self.draft.claude_preset().is_none();
                    self.last_anchor = None;
                    self.undo_asked = false;
                }
                if ui.add(theme::button("Cancel")).clicked() {
                    self.undo_asked = false;
                }
            });
        });
        if asked.should_close() {
            self.undo_asked = false;
        }
    }

    fn save(&mut self) {
        // While the overlay sits on a chat tab, overlay_rect keeps the hand-placed spot.
        if let Some(rect) = self.overlay_rect {
            self.draft.overlay_x = rect.min.x;
            self.draft.overlay_y = rect.min.y;
        }
        *self.config.lock().unwrap() = self.draft.clone();
        self.saved = self.draft.clone();
        self.changed_at = None;
        if let Err(e) = config::save(&self.draft) {
            self.notice = format!("Could not save settings: {e}");
        }
    }

    /// The window keeps the size it has, whichever tab is open: resizing it to each
    /// tab's contents showed for a moment at the old size. A tab taller than the window
    /// scrolls.
    fn control_panel(&mut self, root: &mut egui::Ui) {
        let frame = egui::Frame::NONE.fill(theme::BACKGROUND);
        egui::CentralPanel::default().frame(frame).show(root, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.control_contents(ui));
        });
    }

    fn control_contents(&mut self, ui: &mut egui::Ui) {
        // The title bar, the tabs and the page touch, with no gap showing between them.
        let spacing = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.title_bar(ui);
        self.tab_bar(ui);
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = spacing;
            // Text takes the window's width and wraps; nothing is cut off at the edge.
            ui.set_width(ui.available_width());
            if !self.notice.is_empty() {
                ui.label(RichText::new(&self.notice).color(theme::MUTED));
                ui.add_space(4.0);
            }
            match self.tab {
                Tab::Translate => self.translate_tab(ui),
                Tab::Backend => self.backend_tab(ui),
                Tab::Overlay => self.overlay_tab(ui),
                Tab::Status => self.status_tab(ui),
                Tab::Update => self.update_tab(ui),
                Tab::History => self.history_tab(ui),
            }
        });
    }

    /// The name, whether translation is working and with what, and the window's own buttons.
    fn title_bar(&mut self, ui: &mut egui::Ui) {
        // Dragging the bar moves the window, as a title bar does. Asked for before the
        // bar's contents are added, so its buttons still get their clicks.
        let whole = egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), TITLE_BAR_HEIGHT));
        if ui.interact(whole, ui.id().with("move window"), egui::Sense::drag()).drag_started() {
            ui.ctx().send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::StartDrag);
        }
        let bar = egui::Frame::NONE.fill(theme::BAR).inner_margin(egui::Margin::symmetric(14, 8));
        bar.show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::title(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(theme::button("X")).on_hover_text("Quit the companion. The overlay goes too.").clicked() {
                        self.save();
                        self.write_backlog();
                        ui.ctx().send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                    }
                    let hint = "Hide this window; the overlay stays. The game's App button or the app's icon brings it back.";
                    if ui.add(theme::button("Hide")).on_hover_text(hint).clicked() {
                        self.hide_window(ui.ctx());
                    }
                    if ui.add(theme::button("Restart")).on_hover_text("Quit and start the companion again.").clicked() {
                        self.start_again(ui.ctx(), false);
                    }
                    let changed = self.draft != self.opened;
                    let undo = ui.add_enabled(changed, theme::button("Undo"));
                    if undo.on_hover_text("Put the settings back as they were when the companion was opened.").clicked() {
                        self.undo_asked = true;
                    }
                    // What is left of the row, so a long status is shortened, not pushed out.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let working = !self.status.starts_with("Translation failed");
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 4.0, if working { theme::GOOD } else { theme::BAD });
                        // Chat lines leave this computer for the service named here, unless it runs locally.
                        let status = format!("{} · {}", self.status, self.draft.backend.short_label());
                        ui.add(egui::Label::new(status).truncate());
                    });
                });
            });
        });
    }

    /// The tabs stand on a line; the chosen one is open at the bottom, joined to its page.
    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let bar = egui::Frame::NONE.fill(theme::BAR).inner_margin(egui::Margin { left: 14, right: 14, top: 4, bottom: 0 });
        let mut chosen = egui::Rect::NOTHING;
        let row = bar.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (tab, name) in Tab::ALL {
                    let selected = self.tab == tab;
                    // A dot on the Update tab while there is something to do there.
                    let dot = if tab == Tab::Update && self.updates.advice != Advice::Nothing { " •" } else { "" };
                    let response = tab_shape(ui, &format!("{name}{dot}"), selected, theme::BACKGROUND, theme::FIELD);
                    if selected {
                        chosen = response.rect;
                    }
                    if response.clicked() {
                        self.tab = tab;
                    }
                }
                ui.add_space(ui.available_width());
            });
        });
        let bottom = row.response.rect.bottom();
        let painter = ui.painter();
        painter.hline(row.response.rect.x_range(), bottom - 0.5, egui::Stroke::new(1.0, theme::BORDER));
        // Rub the line out under the chosen tab, between its side edges.
        let gap = (chosen.left() + 1.0)..=(chosen.right() - 1.0);
        painter.hline(gap, bottom - 0.5, egui::Stroke::new(1.0, theme::BACKGROUND));
    }

    fn translate_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::label("Translate into Chinese"));
        let edit = ui.add(
            theme::field(&mut self.reply).hint_text("Type in English, press Enter, then paste into WoW chat"),
        );
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !self.reply.trim().is_empty() {
            let english = std::mem::take(&mut self.reply).trim().to_string();
            self.send_reply(english);
            self.reply_note = "Translating your reply".into();
            edit.request_focus();
        }
        if let Some((problem, color)) = self.reply_problem() {
            ui.label(RichText::new(problem).color(color));
        } else if !self.reply_note.is_empty() {
            ui.label(RichText::new(&self.reply_note).color(theme::MUTED));
        }
        if matches!(self.reply_state, ReplyState::TooLong(_)) && ui.add(theme::button("Copy anyway")).clicked() {
            self.copy_anyway(ui.ctx());
        }
    }

    fn backend_tab(&mut self, ui: &mut egui::Ui) {
        let wide = ui.available_width();
        ui.label(theme::label("Translate with"));
        egui::ComboBox::from_id_salt("backend").width(wide).selected_text(self.draft.backend.label()).show_ui(ui, |ui| {
            for backend in Backend::ALL {
                ui.selectable_value(&mut self.draft.backend, backend, backend.label());
            }
        });
        match self.draft.backend {
            Backend::Free => {
                ui.label(RichText::new("Bing Translator, and Google Translate whenever Bing refuses or is slow. No account, no slang hints. Either may limit its use or stop working.").color(theme::MUTED));
            }
            Backend::Bing | Backend::GoogleFree => {
                ui.label(RichText::new("No slang hints. Rate-limited and service might be disrupted.").color(theme::MUTED));
            }
            Backend::Claude => {
                ui.label(theme::label("Claude API key"));
                ui.add(theme::field(&mut self.draft.claude_api_key).password(true));
                if let Some(problem) = key_problem(&self.draft.claude_api_key) {
                    ui.label(RichText::new(problem).color(theme::BAD));
                }
                ui.label(theme::label("Claude model"));
                let chosen = self.draft.claude_preset().filter(|_| !self.custom_claude_model);
                let labels: Vec<&str> = CLAUDE_MODELS.iter().map(|(label, _)| *label).collect();
                if let Some(picked) = preset_combo(ui, "claude_model", &labels, chosen) {
                    self.custom_claude_model = picked.is_none();
                    if let Some(index) = picked {
                        self.draft.claude_model = CLAUDE_MODELS[index].1.to_string();
                    }
                }
                if chosen.is_none() {
                    ui.label(theme::label("Model ID"));
                    ui.add(theme::field(&mut self.draft.claude_model));
                }
            }
            Backend::OpenAiCompatible => {
                ui.label(theme::label("Service and model"));
                let chosen = self.draft.endpoint_preset().filter(|_| !self.custom_endpoint);
                let labels: Vec<&str> = ENDPOINT_PRESETS.iter().map(|preset| preset.label).collect();
                if let Some(picked) = preset_combo(ui, "endpoint", &labels, chosen) {
                    self.custom_endpoint = picked.is_none();
                    if let Some(index) = picked {
                        self.draft.api_base = ENDPOINT_PRESETS[index].api_base.to_string();
                        self.draft.model = ENDPOINT_PRESETS[index].model.to_string();
                    }
                }
                if chosen.is_none() {
                    ui.label(theme::label("API base URL"));
                    ui.add(theme::field(&mut self.draft.api_base));
                    ui.label(theme::label("Model"));
                    ui.add(theme::field(&mut self.draft.model));
                }
                ui.label(theme::label("API key"));
                ui.add(theme::field(&mut self.draft.api_key).password(true).hint_text("empty for Ollama"));
            }
        }
        ui.label(theme::label("Server"));
        egui::ComboBox::from_id_salt("server").width(wide).selected_text(self.draft.server.server_label()).show_ui(ui, |ui| {
            for region in Region::ALL {
                ui.selectable_value(&mut self.draft.server, region, region.server_label());
            }
        });
        ui.label(theme::label("Reply in"));
        egui::ComboBox::from_id_salt("reply_variant")
            .width(wide)
            .selected_text(self.draft.reply_variant.reply_label())
            .show_ui(ui, |ui| {
                for region in Region::ALL {
                    ui.selectable_value(&mut self.draft.reply_variant, region, region.reply_label());
                }
            });
        // For the [?] link in the game, which explains a Chinese line word by word.
        ui.label(theme::label("Explain words with"));
        egui::ComboBox::from_id_salt("reading").width(wide).selected_text(self.draft.reading.label()).show_ui(ui, |ui| {
            for reading in Reading::ALL {
                ui.selectable_value(&mut self.draft.reading, reading, reading.label());
            }
        });

        ui.add_space(6.0);
        theme::boxed().show(ui, |ui| {
            ui.set_width(ui.available_width());
            if ui.add(theme::button("Test translation")).clicked() {
                *self.config.lock().unwrap() = self.draft.clone();
                let _ = self.interactive.send(Job::Test);
                self.test_result = format!("Testing {}", self.draft.backend.label());
            }
            if !self.test_result.is_empty() {
                ui.label(&self.test_result);
            }
        });
    }

    fn overlay_tab(&mut self, ui: &mut egui::Ui) {
        if ui.add(theme::button("Clear overlay")).clicked() {
            let (apart, character) = (self.draft.chat_per_character, self.character.clone());
            self.lines.retain(|line| apart && line.character != character);
            self.backlog_changed = true;
        }
        ui.checkbox(&mut self.draft.show_original, "Show Chinese too");
        ui.checkbox(&mut self.draft.translate_names, "Translate player names")
            .on_hover_text("After a Chinese name, show what it means, or how it sounds if it means nothing. The free services translate it word for word, less well than a chat model.");
        ui.checkbox(&mut self.draft.hide_when_unfocused, HIDE_LABEL);
        // Only of a chat tab does the addon say what lies over it.
        if !self.draft.anchor_tab.trim().is_empty() {
            ui.checkbox(&mut self.draft.hide_under_panels, "Hide under the map and other game panels")
                .on_hover_text("The game draws its map, store and other panels over the chat. Without this the overlay stays on top of them.");
        }
        ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(120.0);
        // Without the system's scroll events, the wheel only reaches an overlay on a chat
        // tab, through the addon.
        if self.own_wheel || !self.draft.anchor_tab.trim().is_empty() {
            slider(ui, "Lines scrolled by a mouse wheel step", &mut self.draft.wheel_lines, 1..=10);
        }

        // On a chat tab the overlay takes the tab's place, size, text size and
        // background. Placed by hand, it has its own, and can be unlocked to drag it.
        let mut anchoring = !self.draft.anchor_tab.trim().is_empty();
        if ui.checkbox(&mut anchoring, "Anchor to chat tab").changed() {
            if anchoring {
                // Back on the tab used last, or failing that the game's first.
                let first = self.chat_windows.first().map(|window| window.name.clone());
                self.draft.anchor_tab = std::mem::take(&mut self.last_anchor).or(first).unwrap_or_default();
                self.locked = true;
                if self.draft.anchor_tab.is_empty() {
                    self.notice = "The addon has not reported the game's chat tabs yet, so there is none to anchor to.".into();
                }
            } else {
                self.last_anchor = Some(std::mem::take(&mut self.draft.anchor_tab));
            }
        }
        if !self.draft.anchor_tab.trim().is_empty() {
            ui.label(theme::label("Chat tab"));
            let chosen = self.draft.anchor_tab.clone();
            let known = self.chat_windows.iter().any(|window| window.name == chosen);
            egui::ComboBox::from_id_salt("anchor_tab").width(ui.available_width()).selected_text(&chosen).show_ui(ui, |ui| {
                for window in &self.chat_windows {
                    ui.selectable_value(&mut self.draft.anchor_tab, window.name.clone(), &window.name);
                }
                if !known {
                    // A tab saved earlier that the game does not have now stays listed.
                    ui.selectable_value(&mut self.draft.anchor_tab, chosen.clone(), format!("{chosen} (not in the game now)"));
                }
            });
            // Only said when the overlay is not simply showing on the chosen tab.
            if let Some(problem) = self.anchor_status() {
                ui.label(RichText::new(problem).color(theme::MUTED));
            }
        } else {
            let label = if self.locked { "Unlock overlay to move it" } else { "Lock overlay" };
            if ui.add(theme::button(label)).clicked() {
                self.locked = !self.locked;
                if self.locked {
                    self.save();
                }
            }
            slider(ui, "Overlay width", &mut self.draft.overlay_width, 200.0..=1600.0);
            slider(ui, "Overlay height", &mut self.draft.overlay_height, 80.0..=1000.0);
            slider(ui, "Background opacity", &mut self.draft.overlay_opacity, 0.0..=1.0);
            slider(ui, "Text size", &mut self.draft.font_size, 10.0..=32.0);
        }
    }

    /// The lines the overlay holds, to scroll through and select text from.
    fn history_tab(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.draft.chat_per_character, "Keep each character's chat apart")
            .on_hover_text("The overlay shows the lines of the character you are playing, and this tab has a list for each. Unticked, all characters share one list of the same length; each character's lines are still remembered, so ticking this again loses none.");
        ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(120.0);
        slider(ui, "Lines kept, for each character (scrollback)", &mut self.draft.max_lines, 1..=2000);
        ui.label(theme::label("Lines brought back when the companion starts"));
        let lasting = |minutes: u64| RESTORED.iter().find(|(length, _)| *length == minutes).map_or(format!("Those of the last {minutes} minutes"), |(_, name)| name.to_string());
        egui::ComboBox::from_id_salt("restored").width(ui.available_width()).selected_text(lasting(self.draft.restore_minutes)).show_ui(ui, |ui| {
            for (minutes, name) in RESTORED {
                ui.selectable_value(&mut self.draft.restore_minutes, minutes, name);
            }
        });
        ui.add_space(6.0);
        let of = self.history_character(ui);
        theme::boxed().show(ui, |ui| {
            let room = (ui.available_height() - 60.0).max(160.0);
            let scroll = egui::ScrollArea::vertical().id_salt("history").max_height(room).stick_to_bottom(true);
            scroll.auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                let font = egui::FontId::new(14.0, egui::FontFamily::Name(crate::fonts::OVERLAY_FAMILY.into()));
                let width = ui.available_width();
                let row = ui.fonts_mut(|fonts| fonts.row_height(&font)).ceil();
                let names = self.draft.translate_names.then_some(&self.names);
                let mut lines = self.lines_of(&of).peekable();
                if lines.peek().is_none() {
                    ui.label(RichText::new("No chat lines yet.").color(theme::MUTED));
                }
                for line in lines {
                    ui.add(egui::Label::new(line.job(&font, row, width, names)).selectable(true));
                }
            });
        });
    }

    /// With chat kept apart, a row of tabs to pick whose lines the Chat history tab shows:
    /// the characters that have lines, and the one played. Gives the one picked.
    fn history_character(&mut self, ui: &mut egui::Ui) -> String {
        let mut characters: Vec<&str> = Vec::new();
        for character in self.lines.iter().map(|line| line.character.as_str()).chain([self.character.as_str()]) {
            if !characters.contains(&character) {
                characters.push(character);
            }
        }
        let mut of = self.history_of.clone().filter(|of| characters.contains(&of.as_str())).unwrap_or_else(|| self.character.clone());
        // Not for a lone character nobody has named: before the addon is heard from.
        if self.draft.chat_per_character && characters != [""] {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(8.0);
                for character in characters {
                    let label = if character.is_empty() { "Not known" } else { character };
                    if tab_shape(ui, label, character == of, theme::FIELD, theme::BACKGROUND).clicked() {
                        of = character.to_string();
                    }
                }
            });
            // The tabs stand on the list, their bottom edge on its border.
            ui.add_space(-ui.spacing().item_spacing.y - 1.0);
        }
        self.history_of = (of != self.character).then(|| of.clone());
        of
    }

    /// How things stand, for a report of a problem: what the Status tab shows and the
    /// settings that bear on it. No keys and no chat.
    fn state_for_report(&self) -> String {
        let draft = &self.draft;
        let model = match draft.backend {
            Backend::Free | Backend::Bing | Backend::GoogleFree => String::new(),
            Backend::Claude => format!(", model {}", draft.claude_model),
            Backend::OpenAiCompatible => format!(", model {} at {}", draft.model, draft.api_base),
        };
        format!(
            "System: {} {}\nCompanion: {}\nAddon in the game: {:?}\nAddon in {:?}: {:?}\nBackend: {}{model}\nTranslation: {}\nPixel block: {}\nText block: {}\nChat windows: {:?}\nOverlay: on tab {:?}, hidden {}, game in view {:?}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            env!("CARGO_PKG_VERSION"),
            self.addon_version,
            self.updates.folder,
            self.updates.addon,
            draft.backend.short_label(),
            self.status,
            self.strip_status,
            self.block_detail,
            self.chat_windows,
            draft.anchor_tab,
            self.overlay_hidden,
            self.wow_view,
        )
    }

    fn status_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(theme::label("Translation"));
        ui.label(format!("{} · translating with {}", self.status, self.draft.backend.short_label()));
        ui.label(theme::label("Pixel block"));
        ui.label(&self.strip_status);
        if self.no_strip_said && self.strip_status == crate::strip::LOOKING {
            for help in NO_STRIP_HELP {
                ui.label(RichText::new(format!("• {help}")).color(theme::GOLD));
            }
        }
        ui.label(theme::label("Text block"));
        ui.label(&self.block_status);
        ui.label(theme::label("AddOn"));
        ui.label(self.addon_files());
        self.addon_update(ui);
        self.update_progress(ui);
        ui.label(theme::label("Chat windows"));
        if self.chat_windows.is_empty() {
            ui.label("Waiting for the addon to report the chat windows.");
        } else {
            let names: Vec<&str> = self.chat_windows.iter().map(|window| window.name.as_str()).collect();
            ui.label(names.join(", "));
        }
        ui.label(theme::label("Settings file"));
        ui.label(config::path().display().to_string());
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add(theme::button("Copy report")).clicked() {
                ui.ctx().copy_text(crate::diag::report(&self.state_for_report()));
                self.report_copied = true;
            }
            let note = if self.report_copied {
                "Copied. Paste it where you report the problem."
            } else {
                "The lines above and the end of the log. No keys, no chat."
            };
            ui.label(RichText::new(note).color(theme::MUTED));
        });
    }

    /// Keeps what the Update tab shows current: asks for the releases when the
    /// companion starts and a few times a day, looks at the addon's folder, and works
    /// out what there is to do.
    fn keep_updated(&mut self, ctx: &egui::Context) {
        if self.restart {
            self.restart = false;
            self.start_again(ctx, true);
        }
        name_release(&mut self.draft);
        let updates = &mut self.updates;
        if updates.asked.is_none_or(|asked| asked.elapsed() > RELEASES_EVERY) {
            updates.asked = Some(Instant::now());
            update::check(updates.ui.clone());
        }
        let folder = update::addons_folder(&self.draft.addons_folder, &updates.found);
        if folder != updates.folder || updates.read.is_none_or(|read| read.elapsed() > ADDON_EVERY) {
            updates.addon = folder.as_deref().map_or(Addon::Unknown, update::addon_in);
            updates.folder = folder;
            updates.read = Some(Instant::now());
        }
        let target = wanted(&updates.releases, &self.draft);
        let silent = self.addon_version.is_none() && updates.heard.is_some_and(|heard| heard.elapsed() > SILENT_AFTER);
        updates.advice = update::advice(Version::own(), target, &updates.addon, self.addon_version.as_ref(), silent);
        self.await_check(ctx);
    }

    /// What to put in place for the advice given, or why nothing can be. `asked` is
    /// whether the player asked for it: an update that starts by itself leaves a linked
    /// addon, a developer's, as it is.
    fn update_plan(&self, asked: bool) -> Result<update::Plan, String> {
        let updates = &self.updates;
        // With no folder known there is no addon to replace.
        let addons = updates.folder.clone().filter(|_| asked || !matches!(updates.addon, Addon::Linked(_)));
        match updates.advice {
            Advice::Update(version) => {
                let release = updates.releases.iter().find(|release| release.version == version).cloned();
                Ok(update::Plan { release: release.ok_or("That release is no longer listed.")?, addons, companion: true })
            }
            Advice::InstallAddon => {
                let own = Version::own();
                let release = updates.releases.iter().find(|release| release.version == own).cloned();
                let unlisted = if updates.releases.is_empty() {
                    "The releases are not known yet, so there is no addon to fetch.".to_string()
                } else {
                    format!("This companion is v{own}, which is no release, so there is no addon to go with it.")
                };
                let release = release.ok_or(unlisted)?;
                let addons = addons.ok_or("Say where the game's AddOns folder is first.")?;
                Ok(update::Plan { release, addons: Some(addons), companion: false })
            }
            _ => Err("There is nothing to update.".into()),
        }
    }

    /// Answers the player's "Check for updates", unless an update has started by itself.
    fn checked(&mut self) {
        if self.updates.checking.take().is_some() && self.updates.step.is_none() {
            self.prompt = Some(Prompt::Checked);
        }
    }

    /// The newest release, if it is newer than this companion.
    fn newer(&self) -> Option<Version> {
        self.updates.releases.first().map(|newest| newest.version).filter(|newest| *newest > Version::own())
    }

    /// Moves to `version`, the addon first, then the companion.
    fn update_to(&mut self, version: Version) {
        // The release to use from now on, or the companion would be asked back.
        if !self.draft.auto_update {
            self.draft.version = version.to_string();
        }
        self.updates.advice = Advice::Update(version);
        self.start_update(true);
    }

    /// Asks GitHub for the releases, which `checked` answers in a box. Not during an update.
    fn check_button(&mut self, ui: &mut egui::Ui) {
        let updating = self.updates.step.is_some();
        ui.horizontal(|ui| {
            if ui.add_enabled(!updating && self.updates.checking.is_none(), theme::button("Check for updates")).clicked() {
                self.updates.asked = None;
                self.updates.checking = Some(Instant::now());
            }
            if updating {
                ui.label(RichText::new("Update in progress.").color(theme::MUTED));
            }
        });
    }

    /// While the player waits for the releases: a box that says so once the wait shows,
    /// and after `CHECK_GIVEN_UP` that the server cannot be reached.
    fn await_check(&mut self, ctx: &egui::Context) {
        let Some(waited) = self.updates.checking.map(|since| since.elapsed()) else {
            return;
        };
        if waited > CHECK_GIVEN_UP {
            self.updates.checking = None;
            self.updates.problem = "GitHub could not be reached.".into();
        }
        if waited > CHECK_SHOWN_AFTER {
            self.prompt = Some(Prompt::Checked);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn start_update(&mut self, asked: bool) {
        match self.update_plan(asked) {
            Ok(plan) => {
                self.updates.problem.clear();
                self.updates.step = Some("Starting".into());
                update::install(plan, self.updates.ui.clone());
            }
            Err(problem) => self.updates.problem = problem,
        }
    }

    /// Each time the releases arrive, which is when the companion starts and every half
    /// hour after: updates without asking, if the settings say so. Only to a newer
    /// release, and an addon that is not installed at all is only offered. Not with the
    /// first releases after an update, so that one that did not take is not tried over
    /// and over.
    fn update_unasked(&mut self) {
        let first = !std::mem::replace(&mut self.updates.started, true);
        let just_updated = first && std::env::var_os(config::JUST_UPDATED).is_some();
        let pictured = std::env::var_os("NAIMASPEAK_SHOTS").is_some();
        if !self.draft.auto_update || just_updated || pictured || self.updates.step.is_some() {
            return;
        }
        // The advice was worked out before these releases arrived.
        let target = wanted(&self.updates.releases, &self.draft);
        self.updates.advice = update::advice(Version::own(), target, &self.updates.addon, None, false);
        let outdated_addon = self.updates.advice == Advice::InstallAddon && matches!(self.updates.addon, Addon::Installed(_));
        if matches!(self.updates.advice, Advice::Update(_)) || outdated_addon {
            self.start_update(false);
        }
    }

    /// What the game's AddOns folder holds of the addon.
    fn addon_files(&self) -> String {
        match &self.updates.addon {
            Addon::Unknown => "The game's AddOns folder was not found.".to_string(),
            Addon::Missing => "Not installed".into(),
            Addon::Linked(version) | Addon::Installed(version) => match version {
                Some(version) => format!("Installed version: v{version}"),
                None => "Installed, but its files name no version".into(),
            },
        }
    }

    /// The field for the game's AddOns folder and the folders found to pick from, for
    /// when none is settled on: the game is not in its usual place, or several kinds of
    /// it are installed and none holds the addon yet.
    fn addons_folder_choice(&mut self, ui: &mut egui::Ui) {
        let found = self.updates.folder.as_ref().map(|folder| folder.display().to_string()).unwrap_or_default();
        let hint = if found.is_empty() { "The game's Interface/AddOns folder".to_string() } else { found };
        ui.add(theme::field(&mut self.draft.addons_folder).hint_text(hint).desired_width(f32::INFINITY))
            .on_hover_text("Where the addon is installed: the Interface/AddOns folder of the game you play. Empty to use the one found.");
        if self.updates.folder.is_none() {
            for folder in &self.updates.found {
                if ui.link(folder.display().to_string()).clicked() {
                    self.draft.addons_folder = folder.display().to_string();
                }
            }
        }
    }

    /// The newest release, as the tab says it.
    fn latest(&self) -> String {
        match self.updates.releases.first() {
            Some(newest) => format!("Latest version: v{}", newest.version),
            None if self.updates.problem.is_empty() => "Latest version: asking GitHub".into(),
            None => "Latest version: not known".into(),
        }
    }

    /// In a word, how the companion and the addon stand against the releases.
    fn update_status(&self) -> (String, Color32) {
        let own = Version::own();
        let updates = &self.updates;
        let companion = updates.releases.first().is_some_and(|newest| newest.version > own);
        let addon = match &updates.addon {
            Addon::Unknown => false,
            Addon::Missing => true,
            Addon::Linked(version) | Addon::Installed(version) => companion || *version != Some(own),
        };
        let gold = |text: &str| (text.to_string(), theme::GOLD);
        match (companion, addon, updates.advice) {
            (true, true, _) => ("Companion & AddOn out of date.".into(), theme::BAD),
            (true, false, _) => ("Companion out of date.".into(), theme::BAD),
            (false, true, _) if updates.addon == Addon::Missing => ("AddOn not installed.".into(), theme::BAD),
            (false, true, _) => ("AddOn out of date.".into(), theme::BAD),
            (_, _, Advice::Nothing) => ("Everything is up to date.".into(), theme::GOOD),
            (_, _, Advice::Update(version)) => (format!("v{version} is picked as the release to use."), theme::GOLD),
            (_, _, Advice::InstallAddon) => gold("The game's AddOns folder was not found."),
            (_, _, Advice::Reload) => gold("The game runs an older AddOn: type /reload in its chat."),
            (_, _, Advice::RestartGame) => gold("The game has to be started again to load the AddOn."),
        }
    }

    /// The button that moves to the release wanted, the addon first, then the companion.
    fn companion_update(&mut self, ui: &mut egui::Ui) {
        let Advice::Update(version) = self.updates.advice else {
            return;
        };
        let action = if version > Version::own() { format!("Update to v{version}") } else { format!("Go back to v{version}") };
        if ui.add_enabled(self.updates.step.is_none(), theme::button(&action)).clicked() {
            self.update_to(version);
        }
        ui.label(RichText::new(update_note()).color(theme::MUTED));
    }

    /// The button that brings the addon's files to the companion's version, and for a
    /// linked addon what any update does to it.
    fn addon_update(&mut self, ui: &mut egui::Ui) {
        if !matches!(self.updates.advice, Advice::Update(_) | Advice::InstallAddon) {
            return;
        }
        if matches!(self.updates.addon, Addon::Linked(_)) {
            ui.label(RichText::new("The addon is symlinked, updating will remove the link.").color(theme::GOLD));
        }
        if self.updates.advice == Advice::InstallAddon && self.updates.addon != Addon::Unknown {
            let action = if self.updates.addon == Addon::Missing { "Install the addon" } else { "Update the addon" };
            if ui.add_enabled(self.updates.step.is_none(), theme::button(action)).clicked() {
                self.start_update(true);
            }
        }
    }

    /// How an update under way is going, and what went wrong with the last.
    fn update_progress(&self, ui: &mut egui::Ui) {
        if let Some(step) = &self.updates.step {
            ui.label(RichText::new(format!("{step}…")).color(theme::MUTED));
        }
        if !self.updates.problem.is_empty() {
            ui.label(RichText::new(&self.updates.problem).color(theme::BAD));
        }
    }

    fn update_tab(&mut self, ui: &mut egui::Ui) {
        let own = Version::own();
        let (status, color) = self.update_status();
        ui.label(RichText::new(status).color(color));
        self.update_progress(ui);
        ui.add_space(6.0);

        if !self.draft.auto_update {
            ui.label(theme::label("Release to use"));
            let named = |version: Version| format!("v{version}{}", if version == own { " (currently installed)" } else { "" });
            let shown = Version::parse(&self.draft.version).map_or(named(own), named);
            egui::ComboBox::from_id_salt("release").width(ui.available_width()).selected_text(shown).show_ui(ui, |ui| {
                ui.selectable_value(&mut self.draft.version, own.to_string(), named(own));
                let offered = |release: &&update::Release| release.version >= update::OLDEST_OFFERED && release.version != own;
                for release in self.updates.releases.iter().filter(offered) {
                    ui.selectable_value(&mut self.draft.version, release.version.to_string(), named(release.version));
                }
            })
            .response
            .on_hover_text(format!("Pick a newer release to update to it, or an earlier one if a newer one misbehaves. Releases before v{} cannot update themselves and are not offered.", update::OLDEST_OFFERED));
        }
        if ui
            .checkbox(&mut self.draft.auto_update, "Update automatically")
            .on_hover_text("Looks for a new release when the companion starts and every half hour, and puts it in place without asking: the addon first, then the companion, which starts again and says to type /reload. Settings are kept.")
            .changed()
            && self.draft.auto_update
        {
            // Looks for a new release at once.
            self.updates.asked = None;
        }
        ui.add_space(10.0);

        ui.label(theme::label("Companion"));
        ui.label(format!("Installed version: v{own}"));
        ui.label(self.latest());
        self.check_button(ui);
        self.companion_update(ui);
        ui.add_space(10.0);

        ui.label(theme::label("AddOn"));
        ui.label(self.addon_files());
        if self.updates.addon == Addon::Unknown {
            self.addons_folder_choice(ui);
        }
        // What the game has loaded, where that is not what its folder holds.
        let files = self.updates.addon.version().map(|version| version.to_string());
        let silent = self.updates.heard.is_some_and(|heard| heard.elapsed() > SILENT_AFTER);
        let reload = "type /reload in the game's chat to load the one installed.";
        let loaded = match &self.addon_version {
            Some(game) if game.running != game.listed => {
                Some(format!("The game runs v{} but started with v{}: quit the game and start it again.", game.running, game.listed))
            }
            Some(game) if files.as_ref().is_some_and(|files| *files != game.running) => Some(format!("The game runs v{}: {reload}", game.running)),
            None if silent && files.is_some() => Some(format!("The game runs an older version: {reload}")),
            _ => None,
        };
        if let Some(loaded) = loaded {
            ui.label(RichText::new(loaded).color(theme::GOLD));
        }
        ui.label(self.latest());
        self.addon_update(ui);
    }

    /// Why the overlay is not showing on the chosen tab, if it is not.
    fn anchor_status(&self) -> Option<String> {
        match layout::anchor(&self.chat_windows, &self.draft.anchor_tab) {
            Some(window) if !window.shown => {
                Some(format!("Hidden until the \"{}\" tab is selected in the game.", window.name))
            }
            Some(window) if window.under_panel && self.draft.hide_under_panels => {
                Some(format!("Hidden while a game panel lies over the \"{}\" tab.", window.name))
            }
            Some(_) => None,
            None if self.chat_windows.is_empty() => Some("Waiting for the addon to report the chat tabs.".into()),
            None => Some("The game has no such tab now, so the overlay is placed by hand.".into()),
        }
    }

    /// Whether the overlay goes under this window: while this one has the keyboard, so
    /// that it lies over the overlay and not the other way round. Unlocked, the overlay
    /// stays in reach.
    fn overlay_under_window(&self, ctx: &egui::Context) -> bool {
        self.locked && ctx.input(|i| i.viewport().focused) == Some(true)
    }

    fn overlay(&mut self, ctx: &egui::Context) {
        // On a chat tab the overlay takes that window's place, size and font size.
        let anchor = layout::anchor(&self.chat_windows, &self.draft.anchor_tab).cloned();
        let size = match &anchor {
            Some(window) => [window.rect[2].max(40.0), window.rect[3].max(20.0)],
            None => [self.draft.overlay_width, self.draft.overlay_height],
        };
        let locked = self.locked;
        // A hidden overlay is not closed or hidden: showing a window again can take
        // focus from WoW. On macOS it stays where it is and draws nothing. It must stay
        // on screen there: the app only runs while one of its windows can be seen, so
        // with the overlay parked and this window behind the game, nothing would run
        // and the overlay would never come back. Elsewhere it is parked off screen,
        // because Windows draws a border around an empty transparent window.
        let area = match &anchor {
            Some(window) => Some(window.rect),
            None => self.overlay_rect.map(|r| [r.min.x, r.min.y, r.width(), r.height()]),
        };
        // Under this window (see `logic`) the overlay needs no hiding from it; only the
        // game still has to be on screen.
        let under_window = self.overlay_under_window(ctx);
        let seen = self.wow_view.shows_overlay(area.filter(|_| !under_window));
        let covered = locked && self.draft.hide_when_unfocused && !seen;
        // Until the addon has reported the chat windows, which takes a few seconds after
        // the companion starts, an overlay meant for a chat tab has no place yet; it is
        // not shown where it was last put by hand meanwhile.
        let waiting = !self.draft.anchor_tab.trim().is_empty() && self.chat_windows.is_empty();
        let tab = anchor.as_ref();
        let why_hidden = if covered {
            Some("the game is out of sight, or a window lies over the overlay")
        } else if waiting {
            Some("the addon has not said where the chat windows are")
        } else if tab.is_some_and(|window| !window.shown) {
            Some("its chat tab is not shown")
        } else if tab.is_some_and(|window| window.under_panel && self.draft.hide_under_panels) {
            Some("a panel of the game lies over its chat tab")
        } else {
            None
        };
        let hidden = why_hidden.is_some();
        if hidden != self.overlay_hidden {
            crate::diag::log(format!("overlay: {}", why_hidden.map_or("shown".into(), |why| format!("hidden, {why}"))));
        }
        let on_screen = area.filter(|_| locked && !hidden);
        let builder = ViewportBuilder::default()
            .with_title(OVERLAY_TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_taskbar(false)
            .with_mouse_passthrough(self.locked || hidden)
            .with_position(self.overlay_start)
            .with_inner_size(size);

        let pos = match &anchor {
            _ if hidden && PARK_HIDDEN_OVERLAY => egui::pos2(OFF_SCREEN, OFF_SCREEN),
            Some(window) => egui::pos2(window.rect[0], window.rect[1]),
            None => self.overlay_rect.map_or(self.overlay_start, |r| r.min),
        };
        // Placed by hand, the window is only moved to park and unpark it, so dragging it
        // is not fought. On a chat tab it follows the tab.
        let changed_mode = hidden != self.overlay_hidden || anchor.is_some() != self.overlay_anchored;
        if changed_mode || (anchor.is_some() && self.overlay_sent != Some(pos)) {
            ctx.send_viewport_cmd_to(overlay_id(), ViewportCommand::OuterPosition(pos));
            self.overlay_sent = Some(pos);
            self.overlay_hidden = hidden;
            self.overlay_anchored = anchor.is_some();
        }
        let mut draft = self.draft.clone();
        if let Some(window) = &anchor {
            draft.font_size = window.font_size.clamp(6.0, 48.0);
            // The chat window behind the overlay already draws its own background.
            draft.overlay_opacity = 0.0;
        }
        let anchored = anchor.is_some();
        let mut rect = self.overlay_rect;
        let wheel_steps = std::mem::take(&mut self.wheel_steps);
        let bar_scroll = self.bar_scroll.take();
        let hovered = self.hovered;
        let held = self.held;
        let mut bottom = self.bottom;
        let (mut bar, mut bar_zone, mut hold, mut scale, mut real_size) = (None, None, None, 1.0, None);
        let pill = self.reply_pill(ctx);
        let lines: Vec<&OverlayLine> = self.lines_of(&self.character).collect();
        let names = self.draft.translate_names.then_some(&self.names);

        show_window(ctx, overlay_id(), builder, |root, _class| {
            let ctx = root.ctx().clone();
            real_size = ctx.input(|i| i.viewport().inner_rect).map(|r| r.size());
            if hidden {
                return;
            }
            scale = ctx.pixels_per_point();
            // Skip the parked position, which can linger for a frame after showing.
            if !anchored {
                rect = ctx.input(|i| i.viewport().outer_rect).filter(|r| r.min.x > OFF_SCREEN / 2.0).or(rect);
            }
            let alpha = (draft.overlay_opacity * 255.0) as u8;
            let fill = if locked {
                Color32::from_black_alpha(alpha)
            } else {
                Color32::from_rgba_unmultiplied(20, 60, 110, alpha.max(140))
            };
            let frame = egui::Frame::NONE.fill(fill).inner_margin(8.0);
            egui::CentralPanel::default().frame(frame).show(root, |ui| {
                if !locked && anchored {
                    ui.label(RichText::new("Following the chat tab. Lock it from the companion window.").color(Color32::WHITE));
                } else if !locked {
                    let drag = ui.interact(ui.max_rect(), ui.id().with("drag"), egui::Sense::drag());
                    if drag.drag_started() {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    ui.label(RichText::new("Drag to move. Lock it from the companion window.").color(Color32::WHITE));
                }
                let room = ui.available_height();
                let font = egui::FontId::new(draft.font_size, egui::FontFamily::Name(crate::fonts::OVERLAY_FAMILY.into()));
                let small = egui::FontId::new(draft.font_size * 0.85, font.family.clone());
                let width = ui.available_width() - SHADOW;
                // Every row as high as the main font's, so a wheel step is a whole number of rows.
                let row = ui.fonts_mut(|fonts| fonts.row_height(&font)).ceil();
                // Each line: how far down the text it begins, and what is drawn of it.
                let mut laid = Vec::new();
                let mut height = 0.0;
                for line in &lines {
                    let mut galleys = vec![ui.painter().layout_job(line.job(&font, row, width, names))];
                    let original = markup::plain(&line.line.body);
                    // Not under a line that had no body of its own, such as a name explained.
                    if draft.show_original && matches!(line.translation, Translation::Done(_)) && !original.trim().is_empty() {
                        let format = row_format(small.clone(), row, Color32::from_gray(170));
                        let mut job = LayoutJob::single_section(original, format);
                        job.wrap.max_width = width;
                        galleys.push(ui.painter().layout_job(job));
                    }
                    laid.push((line.key(), height, galleys));
                    height += laid.last().map_or(0.0, |(_, _, galleys)| galleys.iter().map(|galley| galley.size().y).sum());
                }
                // The overlay draws a scroll bar of its own, which it can tell the place of.
                let bars = if locked { ScrollBarVisibility::AlwaysHidden } else { ScrollBarVisibility::VisibleWhenNeeded };
                let mut area = egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink(false).scroll_bar_visibility(bars);
                // The line at the top of the view stays where it is, whatever became of
                // the lines above it.
                let began = |key: LineKey| laid.iter().find(|(other, ..)| *other == key).map(|(_, top, _)| *top);
                if let Some((now, (_, was, offset))) = held.and_then(|held| Some((began(held.0)?, held))) {
                    if (now - was).abs() > 0.5 {
                        area = area.vertical_scroll_offset(offset + now - was);
                    }
                }
                // A view at the last line stays there, but egui moves it only once the
                // frame is drawn: where a line above the view grew, as when its translation
                // came, that frame showed all the lines a row too low. So the view is put
                // at the end here, when the end has moved.
                let space = (room - height - SHADOW).max(0.0);
                let end = (height - room).max(0.0);
                if held.is_none() && wheel_steps == 0.0 && bar_scroll.is_none() && end != bottom {
                    area = area.vertical_scroll_offset(end);
                }
                bottom = end;
                let scrolled = area.show(ui, |ui| {
                    // Chat lines sit tight together and fill the window from the bottom up.
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if wheel_steps != 0.0 {
                        // Wheel up moves the lines down, bringing earlier ones into view.
                        ui.scroll_with_delta(egui::vec2(0.0, wheel_steps * draft.wheel_lines as f32 * row));
                    }
                    if let Some(up) = bar_scroll {
                        ui.scroll_with_delta(egui::vec2(0.0, up));
                    }
                    ui.add_space(space);
                    for galley in laid.iter().flat_map(|(_, _, galleys)| galleys) {
                        let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
                        // The game draws chat with a dark shadow one step down and right.
                        let shadow = rect.min + egui::vec2(SHADOW, SHADOW);
                        ui.painter().galley_with_override_text_color(shadow, galley.clone(), Color32::BLACK);
                        ui.painter().galley(rect.min, galley.clone(), Color32::WHITE);
                    }
                });
                let (view, content, offset) = (scrolled.inner_rect.height(), scrolled.content_size.y, scrolled.state.offset.y);
                if content - view - offset > 0.5 {
                    hold = laid.iter().rev().find(|(_, top, _)| *top <= offset + 0.5).map(|(key, top, _)| (*key, *top, offset));
                }
                if let (Some([left, top, width, _]), true) = (on_screen, content - view > 0.5) {
                    let laid = Bar {
                        top: top + scrolled.inner_rect.top(),
                        length: view,
                        content,
                        view,
                        offset,
                        row,
                    };
                    bar = Some(laid);
                    // Shown while earlier lines are in view, and under the pointer.
                    if hovered || laid.most() - laid.offset > 0.5 {
                        // In the margin right of the text, over nothing.
                        let corner = egui::pos2(scrolled.inner_rect.right() + 1.5, laid.handle_top() - top);
                        let handle = egui::Rect::from_min_size(corner, egui::vec2(BAR_WIDTH, laid.handle()));
                        let edge = egui::Stroke::new(1.0, Color32::from_black_alpha(160));
                        let painter = ui.painter().with_clip_rect(egui::Rect::EVERYTHING);
                        painter.rect(handle, 2, Color32::from_white_alpha(170), edge, egui::StrokeKind::Outside);
                        bar_zone = Some([left + width - BAR_REACH, laid.top, BAR_REACH, laid.length]);
                    }
                }
                if let Some((text, color, busy)) = &pill {
                    // In the top right corner, over the oldest lines.
                    let galley = ui.painter().layout_no_wrap(text.clone(), egui::FontId::proportional(12.0), *color);
                    let (pad, spinner) = (egui::vec2(8.0, 5.0), if *busy { 17.0 } else { 0.0 });
                    let size = galley.size() + 2.0 * pad + egui::vec2(spinner, 0.0);
                    let corner = ui.max_rect().right_top();
                    let pill = egui::Rect::from_min_size(egui::pos2(corner.x - size.x, corner.y), size);
                    let edge = egui::Stroke::new(1.0, *color);
                    ui.painter().rect(pill, 4, theme::BACKGROUND, edge, egui::StrokeKind::Inside);
                    if *busy {
                        let at = egui::Rect::from_center_size(egui::pos2(pill.left() + pad.x + 6.0, pill.center().y), egui::vec2(12.0, 12.0));
                        // A turning arc, redrawn a dozen times a second: egui's own spinner
                        // asks for a new pass of every window as fast as they can be drawn.
                        let turn = ui.input(|i| i.time) as f32 * std::f32::consts::TAU;
                        let points = (0..=12).map(|step| at.center() + 5.0 * egui::Vec2::angled(turn + step as f32 * 0.4));
                        ui.painter().add(egui::Shape::line(points.collect(), egui::Stroke::new(2.0, theme::GOLD)));
                        ui.ctx().request_repaint_after(Duration::from_millis(80));
                    }
                    ui.painter().galley(pill.min + pad + egui::vec2(spinner, 0.0), galley, *color);
                }
            });
        });
        self.overlay_rect = rect;
        // A size only goes to the window when the wanted one changes, so one the system
        // gives the window meanwhile would stay: macOS has brought back a size from
        // another screen. Each such size is asked away once, should the window keep it.
        let wanted = egui::Vec2::from(size);
        let settled = self.overlay_wanted.replace(wanted) == Some(wanted);
        let off = real_size.filter(|real| anchored && settled && (*real - wanted).abs().max_elem() > 1.0);
        if let Some(real) = off.filter(|_| off != self.overlay_off) {
            crate::diag::log(format!("overlay: its window was {real:?}, made {wanted:?} again"));
            ctx.send_viewport_cmd_to(overlay_id(), ViewportCommand::InnerSize(wanted));
        }
        self.overlay_off = off;
        self.bar = bar;
        self.held = hold;
        self.bottom = bottom;
        *self.places.lock().unwrap() = crate::mouse::Places { overlay: on_screen, bar: bar_zone, scale };
    }
}

impl eframe::App for CompanionApp {
    /// Runs before every pass, and alone while none of the app's windows can be seen, when
    /// no pass is run. The overlay is stacked here for that case: under this window, the
    /// game's window covers both when it comes forward, and if that is known before the
    /// next pass, no pass would ever come to float the overlay over the game again.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(target_os = "macos")]
        crate::focus::stack_overlay(self.overlay_under_window(ctx));
        #[cfg(not(target_os = "macos"))]
        let _ = ctx;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.passes.begin();
        self.drain_events();
        self.keep_updated(&ctx);
        self.raise_prompts(&ctx);
        self.ask_for_names();
        self.control_panel(ui);
        self.window_visibility(&ctx);
        // A copy started only to be pictured must not put a second overlay over the game.
        if std::env::var_os("NAIMASPEAK_SHOTS").is_none() {
            self.overlay(&ctx);
        }
        self.reply_box(&ctx);
        self.undo_question(&ctx);
        self.prompt_box(&ctx);
        self.keep_settings(&ctx);
        self.keep_backlog(&ctx);
        // After both windows laid out their text, so this frame's new glyphs are included.
        self.refresh_font_texture(&ctx);
        self.shots(&ctx);
        self.passes.end(&ctx, || {
            format!(
                "tab {}, reply box {}, translating {}, window hidden {}, overlay hidden {}, {} lines",
                Tab::ALL.iter().position(|(tab, _)| *tab == self.tab).unwrap_or(0),
                self.reply_box,
                matches!(self.reply_state, ReplyState::Translating),
                self.window_hidden,
                self.overlay_hidden,
                self.lines.len()
            )
        });
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_line_goes_before_the_lines_that_followed_it() {
        let lines = [Some(10), None, Some(12), Some(14), None];
        assert_eq!(place(lines.into_iter(), Some(15)), 5, "the newest goes last");
        assert_eq!(place(lines.into_iter(), Some(13)), 3);
        assert_eq!(place(lines.into_iter(), Some(11)), 2, "after a line the player asked for at that time");
        assert_eq!(place(lines.into_iter(), Some(5)), 0);
        assert_eq!(place(lines.into_iter(), None), 5, "a line the player asked for goes last");
    }

    #[test]
    fn the_scroll_bar_follows_the_pointer_by_whole_rows() {
        // 100 rows of 20 points, 10 of them in view, 500 points down the screen.
        let bar = Bar { top: 500.0, length: 200.0, content: 2000.0, view: 200.0, offset: 900.0, row: 20.0 };
        assert_eq!((bar.handle(), bar.most(), bar.handle_top()), (BAR_LEAST, 1800.0, 588.0));
        // A press on the handle holds it there; one beside it takes it by its middle.
        assert_eq!((bar.grab(590.0), bar.grab(520.0), bar.grab(690.0)), (2.0, 12.0, 12.0));
        // Half way down the track is half way through the lines.
        assert_eq!(bar.offset_at(588.0), 900.0);
        assert_eq!(bar.offset_at(588.4), 900.0, "less of the track than stands for a row");
        assert_eq!((bar.offset_at(400.0), bar.offset_at(500.0)), (0.0, 0.0));
        // At the bottom and below it, past the end.
        assert_eq!((bar.offset_at(676.0), bar.offset_at(900.0)), (1820.0, 1820.0));
    }

    /// The overlay scrolls by calling `scroll_with_delta` inside its scroll area; this
    /// checks that doing so moves a scroll area that sticks to the bottom, and which way.
    #[test]
    fn wheel_steps_scroll_back_through_earlier_lines() {
        let ctx = egui::Context::default();
        let offset = |steps: f32| {
            let mut offset = 0.0;
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_max_height(100.0);
                let area = egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink(false).animated(false);
                let shown = area.show(ui, |ui| {
                    if steps != 0.0 {
                        ui.scroll_with_delta(egui::vec2(0.0, steps * 30.0));
                    }
                    ui.allocate_exact_size(egui::vec2(50.0, 1000.0), egui::Sense::hover());
                });
                offset = shown.state.offset.y;
            });
            output.textures_delta.clear();
            offset
        };
        offset(0.0);
        let bottom = offset(0.0);
        assert!(bottom > 800.0, "starts at the bottom: {bottom}");
        let up = offset(2.0);
        assert!((bottom - up - 60.0).abs() < 1.0, "two steps up show earlier lines: {bottom} -> {up}");
        assert!((offset(0.0) - up).abs() < 1.0, "and it stays there");
        assert!((offset(-5.0) - bottom).abs() < 1.0, "scrolling down stops at the bottom");
    }
}
