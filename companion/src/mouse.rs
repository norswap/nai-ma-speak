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

/// Starts listening and returns whether that worked. The system calls a mouse hook
/// before it moves the pointer, and waits for it: so the hook has a thread of its own,
/// where nothing the window does can hold it up, and only looks at each event.
#[cfg(windows)]
pub fn watch(ui: UiSender, places: Shared) -> bool {
    use std::cell::OnceCell;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, SetWindowsHookExW, HC_ACTION, MSLLHOOKSTRUCT, WHEEL_DELTA, WH_MOUSE_LL,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    };

    thread_local! {
        /// The hook is called with nothing of ours, on the thread that set it.
        static LISTENER: OnceCell<Listener> = const { OnceCell::new() };
    }

    unsafe extern "system" fn hook(code: i32, kind: WPARAM, event: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // For a mouse event the system passes a valid MSLLHOOKSTRUCT.
            let event = unsafe { &*(event as *const MSLLHOOKSTRUCT) };
            let held = |button| unsafe { GetAsyncKeyState(button as i32) } < 0;
            let what = match kind as u32 {
                // With a button held the game turns the camera, the pointer hidden where
                // it was, and the wheel moves the camera in and out.
                WM_MOUSEWHEEL if held(VK_LBUTTON) || held(VK_RBUTTON) => None,
                // How far the wheel turned is the upper half, a notch counting 120.
                WM_MOUSEWHEEL => Some(Heard::Wheel((event.mouseData >> 16) as i16 as f32 / WHEEL_DELTA as f32)),
                WM_LBUTTONDOWN => Some(Heard::Pressed),
                WM_LBUTTONUP => Some(Heard::Released),
                WM_MOUSEMOVE => Some(Heard::Moved),
                _ => None,
            };
            if let Some(what) = what {
                // In pixels from the main display's top-left corner.
                let at = (event.pt.x as f32, event.pt.y as f32);
                LISTENER.with(|listener| {
                    if let Some(listener) = listener.get() {
                        listener.heard(what, at);
                    }
                });
            }
        }
        // Every event goes on to the game and everything else, unchanged.
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, kind, event) }
    }

    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        LISTENER.with(|listener| {
            listener.get_or_init(|| Listener::new(ui, places));
        });
        let set = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0) };
        let _ = tell.send(!set.is_null());
        // The system calls the hook while this thread waits for messages, of which it gets
        // none: the hook lasts as long as the app does.
        let mut message = unsafe { std::mem::zeroed() };
        while !set.is_null() && unsafe { GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) } > 0 {}
    });
    told.recv().unwrap_or(false)
}

/// Starts listening and returns whether that worked: it does wherever an X server
/// answers. On a Wayland desktop that server only hears the mouse over the windows of
/// X11 programs, which the game and the overlay are (see `main`). It has a thread of
/// its own, waiting for what the server tells.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn watch(ui: UiSender, places: Shared) -> bool {
    use x11rb::connection::Connection;
    use x11rb::protocol::xinput::{ConnectionExt as _, Device, EventMask, XIEventMask};
    use x11rb::protocol::xproto::{ConnectionExt as _, KeyButMask};
    use x11rb::protocol::Event;

    // The server's numbers for the left button and for a notch of the wheel each way.
    const LEFT: u32 = 1;
    const WHEEL_UP: u32 = 4;
    const WHEEL_DOWN: u32 = 5;

    fn what(event: &Event) -> Option<Heard> {
        match event {
            Event::XinputRawButtonPress(press) => match press.detail {
                LEFT => Some(Heard::Pressed),
                WHEEL_UP => Some(Heard::Wheel(1.0)),
                WHEEL_DOWN => Some(Heard::Wheel(-1.0)),
                _ => None,
            },
            Event::XinputRawButtonRelease(release) if release.detail == LEFT => Some(Heard::Released),
            Event::XinputRawMotion(_) => Some(Heard::Moved),
            _ => None,
        }
    }

    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let listen = || -> Result<(), Box<dyn std::error::Error>> {
            let (server, screen) = x11rb::connect(None)?;
            let root = server.setup().roots[screen].root;
            // Asked for as version 2.1, the events also come while the game holds the
            // pointer, as it does for as long as a button is down.
            server.xinput_xi_query_version(2, 1)?.reply()?;
            let events = XIEventMask::RAW_BUTTON_PRESS | XIEventMask::RAW_BUTTON_RELEASE | XIEventMask::RAW_MOTION;
            let all = EventMask { deviceid: Device::ALL_MASTER.into(), mask: vec![events] };
            server.xinput_xi_select_events(root, &[all])?.check()?;
            let _ = tell.send(());
            let listener = Listener::new(ui, places);
            let mut next = None;
            loop {
                let event = match next.take() {
                    Some(event) => event,
                    None => server.wait_for_event()?,
                };
                let Some(heard) = what(&event) else { continue };
                // Of the moves that have piled up only the last matters: a mouse may
                // tell of thousands a second, and each one costs a question below.
                if matches!(heard, Heard::Moved) {
                    next = server.poll_for_event()?;
                    if matches!(next.as_ref().and_then(what), Some(Heard::Moved)) {
                        continue;
                    }
                }
                // The events tell how far the mouse moved, not where the pointer is.
                let pointer = server.query_pointer(root)?.reply()?;
                // With a button held the game turns the camera, the pointer hidden where
                // it was, and the wheel moves the camera in and out.
                let held = pointer.mask.intersects(KeyButMask::BUTTON1 | KeyButMask::BUTTON2 | KeyButMask::BUTTON3);
                if !(held && matches!(heard, Heard::Wheel(_))) {
                    listener.heard(heard, (pointer.root_x as f32, pointer.root_y as f32));
                }
            }
        };
        if let Err(error) = listen() {
            crate::diag::log(format!("mouse: the X server is not heard: {error}"));
        }
    });
    // Without a word the thread has ended: no server, or one that does not tell.
    told.recv().is_ok()
}
