//! The mouse over the overlay. Clicks and scrolling pass through the overlay to the
//! game, which tells addons of the wheel only over a chat window, and on macOS only of
//! some steps (a slow single notch reaches it as a fraction of a step, which it drops).
//! So the companion listens to the system's mouse events itself: only listening, the
//! game still gets them all, and nothing of the game is touched. It hears the wheel, the
//! pointer coming over the overlay, and the left button on the overlay's scroll bar,
//! which can so be dragged while the keyboard stays with the game.

use crate::focus::Rect;
use crate::worker::{UiEvent, UiSender};
use std::cell::Cell;
use std::sync::{Arc, Mutex};

/// Where on screen, in points, the overlay lets the pointer through, and where its
/// scroll bar can be grabbed; None while there is none. The overlay sets them.
#[derive(Clone, Copy, Default)]
pub struct Places {
    pub overlay: Option<Rect>,
    pub bar: Option<Rect>,
    /// Screen pixels per point there: all but macOS tell where the pointer is in pixels.
    pub scale: f32,
}

pub type Shared = Arc<Mutex<Places>>;

/// What the system tells of the mouse.
enum Heard {
    /// The wheel or a trackpad scrolled; up counted positive, a wheel's notch as one step.
    Wheel(f32),
    /// The left button went down.
    Pressed,
    Released,
    Moved,
}

/// Sends on what matters to the overlay of what is heard: a wheel step over it as
/// `UiEvent::Scrolled`; the pointer coming over it or leaving it as `UiEvent::Hovered`;
/// a press on the scroll bar and the dragging that follows as `UiEvent::BarDragged`.
struct Listener {
    ui: UiSender,
    places: Shared,
    dragging: Cell<bool>,
    hovered: Cell<bool>,
}

impl Listener {
    fn new(ui: UiSender, places: Shared) -> Self {
        Self { ui, places, dragging: Cell::new(false), hovered: Cell::new(false) }
    }

    /// `at` is where the pointer is, as the system tells it.
    fn heard(&self, what: Heard, at: (f32, f32)) {
        let places = *self.places.lock().unwrap();
        let (x, y) = if cfg!(target_os = "macos") { at } else { (at.0 / places.scale, at.1 / places.scale) };
        let over = |place: Option<Rect>| place.is_some_and(|rect| crate::focus::holds(rect, (x, y)));
        match what {
            Heard::Wheel(steps) if over(places.overlay) => self.ui.send(UiEvent::Scrolled(steps)),
            Heard::Wheel(_) => {}
            Heard::Pressed => {
                self.dragging.set(over(places.bar));
                if self.dragging.get() {
                    self.ui.send(UiEvent::BarDragged { y, grabbed: true });
                }
            }
            Heard::Released => self.dragging.set(false),
            Heard::Moved if self.dragging.get() => self.ui.send(UiEvent::BarDragged { y, grabbed: false }),
            Heard::Moved => {}
        }
        // Only the coming and the going are told, not every move.
        let inside = over(places.overlay);
        if inside != self.hovered.replace(inside) {
            self.ui.send(UiEvent::Hovered(inside));
        }
    }
}

/// Starts listening and returns whether that worked; call it on the main thread.
#[cfg(target_os = "macos")]
pub fn watch(ui: UiSender, places: Shared) -> bool {
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};
    use std::ptr::NonNull;

    /// How far a trackpad scrolls for one wheel step, in points.
    const POINTS_PER_STEP: f32 = 40.0;

    let listener = Listener::new(ui, places);
    let handler = block2::RcBlock::new(move |event: NonNull<NSEvent>| {
        // The system hands the block a valid event for the length of the call.
        let event = unsafe { event.as_ref() };
        let kind = event.r#type();
        let what = if kind == NSEventType::ScrollWheel {
            let delta = event.scrollingDeltaY() as f32;
            // With a button held the game turns the camera, the pointer hidden where it
            // was, and the wheel moves the camera in and out.
            if delta == 0.0 || NSEvent::pressedMouseButtons() != 0 {
                return;
            }
            // A wheel's notch is one event, whatever speed the system makes of it.
            Heard::Wheel(if event.hasPreciseScrollingDeltas() { delta / POINTS_PER_STEP } else { delta.signum() })
        } else if kind == NSEventType::LeftMouseDown {
            Heard::Pressed
        } else if kind == NSEventType::LeftMouseUp {
            Heard::Released
        } else {
            Heard::Moved
        };
        // In screen points from the main display's top-left corner, as windows are placed.
        let at = objc2_core_graphics::CGEvent::location(event.CGEvent().as_deref());
        listener.heard(what, (at.x as f32, at.y as f32));
    });
    let events = NSEventMask::ScrollWheel
        | NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::LeftMouseDragged
        | NSEventMask::MouseMoved;
    // The monitor lasts as long as the app does.
    NSEvent::addGlobalMonitorForEventsMatchingMask_handler(events, &handler).map(std::mem::forget).is_some()
}

/// Elsewhere the mouse is not heard, and the wheel is left to the addon.
#[cfg(not(target_os = "macos"))]
pub fn watch(_ui: UiSender, _places: Shared) -> bool {
    false
}
