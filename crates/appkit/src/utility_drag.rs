//! The modal pointer-tracking loop that drags a floating utility palette by its header band and
//! drops it on a side of a host window — the mechanics of the native docked utility windows.
//!
//! [`run_band_drag`] runs synchronously on the main thread in AppKit's event-tracking run-loop
//! mode: it takes the drag and release events of the press that began it, moves the palette's
//! window 1:1 with the pointer, covers the landing zone of the host window under the pointer with
//! a translucent overlay window, and reports where the button came up. The caller then docks the
//! palette through its own placement machinery. A press that never moved past the threshold is a
//! click and docks nothing; a fresh press that arrives before the release (the release went to
//! another app) is handed back to AppKit. Windows are found by title, as the rest of the window
//! library does on macOS, so two windows with one title are indistinguishable here.
//!
//! [`watch_tear_press`] is the same modal loop without the window movement, for a press on a
//! docked palette's header row: it reports the moment the pointer moves past the threshold while
//! the button is still held, so the caller can tear the palette away as a float and let the drag
//! continue on it. [`left_mouse_down`] reads the button state such a continuation needs.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{define_class, msg_send, ClassType, DefinedClass};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSBezierPath, NSColor, NSColorSpace, NSEvent, NSEventMask, NSEventType, NSView, NSWindow,
    NSWindowOcclusionState, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSPoint, NSRect, NSSize, NSString};

/// The system accent color at `alpha`, as red, green, blue and alpha components: the drop-zone
/// highlight follows the system accent, as the MultiTabbed reference's `ZoneHighlightView` does,
/// so it adjusts when the application's accent color changes. Falls back to the default blue
/// accent where the color cannot be resolved.
pub fn accent_color(alpha: f64) -> [f64; 4] {
    NSColor::controlAccentColor()
        .colorUsingColorSpace(&NSColorSpace::deviceRGBColorSpace())
        .map(|color| [color.redComponent(), color.greenComponent(), color.blueComponent(), alpha])
        .unwrap_or([0.0, 0.478, 1.0, alpha])
}

/// A side of a host window a palette can dock on. The declaration order is the tie order when two
/// sides are equally near the pointer: left, right, top, bottom.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DockSide {
    /// The host window's left edge; docked palettes stack top-down in a column there.
    Left,
    /// The host window's right edge; docked palettes stack top-down in a column there.
    Right,
    /// The host window's top edge; docked palettes spread side by side in a row there.
    Top,
    /// The host window's bottom edge; docked palettes spread side by side in a row there.
    Bottom,
}

impl DockSide {
    /// Every side, in the tie order.
    pub const ALL: [DockSide; 4] = [DockSide::Left, DockSide::Right, DockSide::Top, DockSide::Bottom];
}

/// How deep from each edge of a host window a drop lands on that side, in points. A side whose
/// width is not positive never takes a drop.
#[derive(Clone, Copy, Debug)]
pub struct LandingWidths {
    /// The left edge's landing width.
    pub left: f64,
    /// The right edge's landing width.
    pub right: f64,
    /// The top edge's landing width.
    pub top: f64,
    /// The bottom edge's landing width.
    pub bottom: f64,
}

impl LandingWidths {
    /// The same width on every side.
    pub fn uniform(width: f64) -> Self {
        Self { left: width, right: width, top: width, bottom: width }
    }

    /// The width of `side`.
    fn of(self, side: DockSide) -> f64 {
        match side {
            DockSide::Left => self.left,
            DockSide::Right => self.right,
            DockSide::Top => self.top,
            DockSide::Bottom => self.bottom,
        }
    }
}

/// A host window that can take a drop.
pub struct HostWindow<'a> {
    /// The window's title, as AppKit reports it.
    pub title: &'a str,
    /// How deep from each edge a drop lands.
    pub landing: LandingWidths,
}

/// Where a band drag ended.
#[derive(Clone, PartialEq, Debug)]
pub enum BandDrop {
    /// The button came up without the pointer having moved past the threshold: a plain click.
    /// Nothing docked.
    Click,
    /// The button came up over no host window; the palette stays where it was left, at this
    /// origin in screen coordinates (AppKit's, bottom-left origin).
    Floating([f64; 2]),
    /// The button came up over the host window titled `host`, on `side`; the caller docks the
    /// palette there.
    Dock {
        /// The host window's title, as AppKit reports it.
        host: String,
        /// The side of the host the pointer was nearest.
        side: DockSide,
    },
    /// A fresh press arrived before the release came (the release went to another app); the press
    /// was handed back to AppKit and the palette stays where it was left.
    LostRelease,
    /// The loop could not run: off the main thread, or a named window was not found.
    Unavailable,
}

/// A band drag to run.
pub struct BandDrag<'a> {
    /// The floating palette's window title.
    pub float: &'a str,
    /// The host windows that can take a drop, in the order they are tried.
    pub hosts: &'a [HostWindow<'a>],
    /// The highlight's fill color, as red, green, blue and alpha components.
    pub highlight_color: [f64; 4],
    /// How far the pointer must move, in points, before the press counts as a drag rather than a
    /// click.
    pub threshold: f64,
    /// The screen point the press began at, in raw AppKit coordinates (bottom-left origin), when
    /// the drag may start late — the pointer already moved since the press: the moved latch starts
    /// at `already_moved` and the threshold is measured from this point instead of the entry-time
    /// mouse location. The grab offset still comes from the entry-time pointer against the window
    /// frame, so a late start causes no jump. `None` measures the threshold from the entry-time
    /// location, as before.
    pub start: Option<[f64; 2]>,
    /// The moved latch's initial value when `start` is `Some`. Ignored when `start` is `None`,
    /// which always starts unmoved.
    pub already_moved: bool,
}

/// Whether the left mouse button is currently held down: bit 0 of `NSEvent.pressedMouseButtons`.
/// Call on the main thread, where AppKit tracks the buttons.
pub fn left_mouse_down() -> bool {
    NSEvent::pressedMouseButtons() & 1 != 0
}

/// What a watched tear press ended as, from [`watch_tear_press`].
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TearPress {
    /// The button came up without the pointer having moved past the threshold: a plain click.
    Click,
    /// The pointer moved past the threshold while the button was still held: a drag that should
    /// tear the palette away as a float. The watch loop exits immediately, with the button still
    /// down, so the caller's side can float the palette under the cursor.
    Drag {
        /// Where the press began, in raw AppKit screen points (bottom-left origin).
        start: [f64; 2],
        /// Where the threshold was crossed, in raw AppKit screen points (bottom-left origin).
        mouse: [f64; 2],
    },
    /// A fresh press arrived before the release came (the release went to another app); the press
    /// was handed back to AppKit.
    LostRelease,
    /// The loop could not run: off the main thread.
    Unavailable,
}

/// Runs the modal tracking loop of a tear press and reports what the press ended as. Call it on the
/// main thread from inside a header row's `mouseDown`, with the button held: like
/// [`run_band_drag`], the loop blocks the caller and takes the press's drag and release events in
/// AppKit's event-tracking run-loop mode (`nextEventMatchingMask` with the drag, release and
/// fresh-press mask, dequeuing). The entry mouse location is the press's start; a drag event whose
/// Chebyshev distance from it exceeds `threshold` returns [`TearPress::Drag`] immediately — the
/// button is still held, so the caller can float the palette and let the drag continue on it. A
/// release before the threshold returns [`TearPress::Click`]; a fresh press (the previous release
/// went to another app) is handed back to AppKit with `sendEvent` and returns
/// [`TearPress::LostRelease`]. Off the main thread the loop cannot run and returns
/// [`TearPress::Unavailable`]. All screen points are raw `NSEvent::mouseLocation` values (AppKit's
/// bottom-left origin); they are not flipped.
pub fn watch_tear_press(threshold: f64) -> TearPress {
    let Some(mtm) = MainThreadMarker::new() else { return TearPress::Unavailable };
    let app = NSApplication::sharedApplication(mtm);
    let start = NSEvent::mouseLocation();
    let mask = NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp | NSEventMask::LeftMouseDown;
    let until = NSDate::distantFuture();
    // The tracking run-loop mode by string value, as in `run_band_drag`: run-loop modes compare by
    // string value, and the repo's established safe pattern for AppKit constant strings is
    // `NSString::from_str`.
    let mode = NSString::from_str("NSEventTrackingRunLoopMode");
    loop {
        let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(mask, Some(&until), &mode, true) else {
            continue;
        };
        match event.r#type() {
            NSEventType::LeftMouseDragged => {
                let mouse = NSEvent::mouseLocation();
                if moved_past(start, mouse, threshold) {
                    // The button is still held: report the tear now, not on release.
                    return TearPress::Drag { start: [start.x, start.y], mouse: [mouse.x, mouse.y] };
                }
            }
            NSEventType::LeftMouseUp => return TearPress::Click,
            NSEventType::LeftMouseDown => {
                // The previous release never arrived (it was delivered to another app): end the loop
                // and let the fresh press go through normal dispatch.
                app.sendEvent(&event);
                return TearPress::LostRelease;
            }
            _ => {}
        }
    }
}

/// Whether the pointer at `current` has moved past `threshold` from `start`, in Chebyshev distance
/// — the greater of the two axis distances — in points.
fn moved_past(start: NSPoint, current: NSPoint, threshold: f64) -> bool {
    (current.x - start.x).abs().max((current.y - start.y).abs()) > threshold
}

// The local event monitor continuing a torn-away drag, if one is installed. A new call replaces
// any previous monitor, so a press that never produced another event cannot leave a stale one
// firing into a later gesture.
thread_local! {
    static TEAR_MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
}

/// Removes the installed tear monitor, if any.
fn remove_tear_monitor() {
    let token = TEAR_MONITOR.with(|monitor| monitor.borrow_mut().take());
    if let Some(token) = token {
        // SAFETY: `token` is a monitor this code installed and has not removed yet.
        unsafe { NSEvent::removeMonitor(&token) };
    }
}

/// Continues a torn-away drag on the float when the still-held press next moves, reporting the
/// drop through `on_drop`. Returns whether the monitor was installed.
///
/// A press that began on a docked row keeps its dragged and released events routed to the view
/// that received the mouse-down — AppKit does not re-hit-test them — so the float's own header
/// row never sees them. A local event monitor sees every event targeted at the application
/// before dispatch, whatever view routing does: this installs one for left dragged, up and down
/// events, and on the first dragged event removes it and runs [`run_band_drag`] for the float
/// with the original press point and `already_moved`, so the release docks without a further
/// threshold of movement. A mouse-up first (the press ended without moving again) or a fresh
/// mouse-down (the previous release was lost to another app) removes the monitor and reports
/// nothing; the fresh press goes through normal dispatch. Off the main thread, nothing happens.
pub fn continue_band_drag_on_next_move(
    float_title: String,
    host_title: String,
    landing: f64,
    highlight_color: [f64; 4],
    threshold: f64,
    start: [f64; 2],
    on_drop: impl Fn(BandDrop) + 'static,
) -> bool {
    let Some(_mtm) = MainThreadMarker::new() else { return false };
    remove_tear_monitor();
    let on_drop = RefCell::new(Some(on_drop));
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        let raw = event.as_ptr();
        // SAFETY: the event is valid for the duration of the call, delivered on the main thread.
        let ty = unsafe { event.as_ref() }.r#type();
        match ty {
            NSEventType::LeftMouseDragged => {
                remove_tear_monitor();
                // The drag loop takes the gesture from here: it reads the following events
                // itself, moves the float 1:1 and reports where the button came up.
                let hosts = [HostWindow { title: &host_title, landing: LandingWidths::uniform(landing) }];
                let drag = BandDrag {
                    float: &float_title,
                    hosts: &hosts,
                    highlight_color,
                    threshold,
                    start: Some(start),
                    already_moved: true,
                };
                let drop = run_band_drag(&drag);
                if let Some(on_drop) = on_drop.borrow_mut().take() {
                    on_drop(drop);
                }
                // Swallow the event: the drag loop owns the gesture now.
                std::ptr::null_mut()
            }
            NSEventType::LeftMouseUp | NSEventType::LeftMouseDown => {
                remove_tear_monitor();
                raw
            }
            _ => raw,
        }
    });
    let mask = NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp | NSEventMask::LeftMouseDown;
    // SAFETY: the mask is a valid combination; the block is copied by AppKit and runs on the main
    // thread, where everything it touches lives.
    let token = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &handler) };
    let Some(token) = token else { return false };
    TEAR_MONITOR.with(|monitor| *monitor.borrow_mut() = Some(token));
    true
}

/// Runs the modal tracking loop of a band drag and reports where the button came up. Call it on
/// the main thread from the press that began the drag, inside the palette's own event handling:
/// the loop blocks the caller until the button comes up and takes that press's drag and release
/// events, so no other event processing runs meanwhile. The palette's window moves 1:1 with the
/// pointer, keeping the grabbed point under it.
pub fn run_band_drag(drag: &BandDrag) -> BandDrop {
    let Some(mtm) = MainThreadMarker::new() else { return BandDrop::Unavailable };
    let app = NSApplication::sharedApplication(mtm);
    let Some(float) = window_titled(&app, drag.float).filter(|window| window.isVisible()) else {
        return BandDrop::Unavailable;
    };
    let entry = NSEvent::mouseLocation();
    let frame = float.frame();
    // The grabbed point stays under the pointer, as the reference implementation keeps it. The grab
    // offset comes from the entry-time pointer against the window frame, so a drag that starts
    // late (a `start` point from an earlier press) causes no jump.
    let grab = (entry.x - frame.origin.x, entry.y - frame.origin.y);
    let mask = NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp | NSEventMask::LeftMouseDown;
    let until = NSDate::distantFuture();
    // The tracking run-loop mode by string value, not the extern static `NSEventTrackingRunLoopMode`:
    // run-loop modes compare by string value (the extern constant's value is this very string), and
    // the repo's established safe pattern for AppKit constant strings is `NSString::from_str`.
    // Empirically confirmed: the loop receives the drag events and ends on the button's release.
    let mode = NSString::from_str("NSEventTrackingRunLoopMode");
    // The threshold is measured from the press's start point when the drag carries one, else from
    // the entry-time location; with a `start` the latch may also begin already moved.
    let start = drag.start.map_or(entry, |[x, y]| NSPoint::new(x, y));
    let mut moved = drag.start.is_some() && drag.already_moved;
    let mut highlight = Highlight::new(drag.highlight_color);
    loop {
        let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(mask, Some(&until), &mode, true) else {
            continue;
        };
        match event.r#type() {
            NSEventType::LeftMouseDragged => {
                let mouse = NSEvent::mouseLocation();
                if !moved && moved_past(start, mouse, drag.threshold) {
                    moved = true;
                }
                float.setFrameOrigin(NSPoint::new(mouse.x - grab.0, mouse.y - grab.1));
                float.orderFrontRegardless();
                highlight.update(mtm, &app, drag.hosts, mouse);
            }
            NSEventType::LeftMouseUp => {
                return release_outcome(&float, &app, drag.hosts, moved);
            }
            NSEventType::LeftMouseDown => {
                // The previous release never arrived (it was delivered to another app): end the loop
                // and let the fresh press go through normal dispatch.
                app.sendEvent(&event);
                return BandDrop::LostRelease;
            }
            _ => {}
        }
    }
}

/// The outcome of the button's release: a click docks nothing; a drag docks on the host under the
/// pointer or leaves the palette floating where it was left.
fn release_outcome(float: &NSWindow, app: &NSApplication, hosts: &[HostWindow], moved: bool) -> BandDrop {
    if !moved {
        return BandDrop::Click;
    }
    match drop_target(app, hosts, NSEvent::mouseLocation()) {
        Some(target) => BandDrop::Dock { host: target.window.title().to_string(), side: target.side },
        None => {
            let frame = float.frame();
            BandDrop::Floating([frame.origin.x, frame.origin.y])
        }
    }
}

/// The drop target under the pointer: the window and side a release would dock on.
struct Target {
    window: Retained<NSWindow>,
    side: DockSide,
    landing: LandingWidths,
}

/// The first host window under the pointer, and the side of it nearest the pointer among the sides
/// whose landing width reaches it. A host under the pointer whose sides all miss decides nothing:
/// the point docks nowhere, as the reference implementation's drop target rules.
fn drop_target(app: &NSApplication, hosts: &[HostWindow], mouse: NSPoint) -> Option<Target> {
    for host in hosts {
        let Some(window) = window_titled(app, host.title) else { continue };
        if !window.isVisible() || !window.occlusionState().contains(NSWindowOcclusionState::Visible) {
            continue;
        }
        let frame = rect_of(window.frame());
        if !contains(frame, (mouse.x, mouse.y)) {
            continue;
        }
        // The first host under the pointer decides; a point no landing width reaches docks nowhere.
        let side = nearest_side(frame, (mouse.x, mouse.y), host.landing)?;
        return Some(Target { window, side, landing: host.landing });
    }
    None
}

/// The app's window titled `title`, whatever its visibility; `None` when no window has that title.
/// Two windows with one title are indistinguishable, as everywhere else in the window library.
fn window_titled(app: &NSApplication, title: &str) -> Option<Retained<NSWindow>> {
    let title = NSString::from_str(title);
    app.windows().to_vec().into_iter().find(|window| window.title().isEqualToString(&title))
}

/// A screen rect in AppKit coordinates (bottom-left origin).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// The rect as this module's plain type.
fn rect_of(rect: NSRect) -> Rect {
    Rect { x: rect.origin.x, y: rect.origin.y, w: rect.size.width, h: rect.size.height }
}

/// Whether the rect contains the point, edges included.
fn contains(rect: Rect, at: (f64, f64)) -> bool {
    at.0 >= rect.x && at.0 <= rect.x + rect.w && at.1 >= rect.y && at.1 <= rect.y + rect.h
}

/// The side of `frame` nearest the point among the sides whose landing width reaches it; ties
/// within half a point break in [`DockSide::ALL`] order. `None` when no side reaches the point.
fn nearest_side(frame: Rect, at: (f64, f64), landing: LandingWidths) -> Option<DockSide> {
    let mut best: Option<(DockSide, f64)> = None;
    for side in DockSide::ALL {
        let width = landing.of(side);
        let distance = match side {
            DockSide::Left => at.0 - frame.x,
            DockSide::Right => frame.x + frame.w - at.0,
            DockSide::Top => frame.y + frame.h - at.1,
            DockSide::Bottom => at.1 - frame.y,
        };
        if width <= 0.0 || !(0.0..=width).contains(&distance) {
            continue;
        }
        // The iteration is in the tie order, so a side replaces the best only by clearly winning.
        if best.is_none_or(|(_, best_distance)| distance < best_distance - 0.5) {
            best = Some((side, distance));
        }
    }
    best.map(|(side, _)| side)
}

/// The screen rect of `side`'s landing zone on `frame`: the strip the highlight covers.
fn landing_zone(frame: Rect, side: DockSide, landing: LandingWidths) -> Rect {
    match side {
        DockSide::Left => Rect { w: landing.left, ..frame },
        DockSide::Right => Rect { x: frame.x + frame.w - landing.right, w: landing.right, ..frame },
        DockSide::Top => Rect { y: frame.y + frame.h - landing.top, h: landing.top, ..frame },
        DockSide::Bottom => Rect { h: landing.bottom, ..frame },
    }
}

/// The translucent overlay that covers the landing zone of the host window under the pointer: a
/// borderless, non-activating window above the host that ignores mouse events, so the drag never
/// interacts with it. It is created on first use and hidden, not destroyed, when the pointer
/// leaves every landing zone and when the loop ends.
struct Highlight {
    window: Option<Retained<NSWindow>>,
    color: [f64; 4],
}

impl Highlight {
    /// A hidden overlay with the fill color `color`.
    fn new(color: [f64; 4]) -> Self {
        Self { window: None, color }
    }

    /// Covers the landing zone of the drop target under the pointer, or hides the overlay when
    /// there is none.
    fn update(&mut self, mtm: MainThreadMarker, app: &NSApplication, hosts: &[HostWindow], mouse: NSPoint) {
        let Some(target) = drop_target(app, hosts, mouse) else {
            self.clear();
            return;
        };
        let window = self.window.get_or_insert_with(|| overlay_window(mtm, self.color));
        let zone = landing_zone(rect_of(target.window.frame()), target.side, target.landing);
        window.setFrame_display(NSRect::new(NSPoint::new(zone.x, zone.y), NSSize::new(zone.w, zone.h)), true);
        // Above the host, below the dragged palette at its floating level.
        window.setLevel(target.window.level() + 1);
        window.orderFrontRegardless();
    }

    /// Hides the overlay.
    fn clear(&mut self) {
        if let Some(window) = &self.window {
            window.orderOut(None);
        }
    }
}

impl Drop for Highlight {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The ivars of the highlight overlay's stroke view.
struct HighlightStrokeIvars {
    color: Cell<[f64; 4]>,
}

define_class!(
    // SAFETY: NSView's subclassing requirements are met by the override below, which matches the
    // AppKit signature; the class implements no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = HighlightStrokeIvars]
    #[name = "CraftHighlightStrokeView"]
    struct HighlightStrokeView;

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for HighlightStrokeView {}

    impl HighlightStrokeView {
        /// Strokes the view's bounds inset by half the line width so the border is not clipped. The
        /// overlay window's background already fills the zone; this draws the border the reference's
        /// `ZoneHighlightView` strokes over that fill — the same accent at 0.85 alpha, 1.5pt, flush
        /// with the zone's edges, no rounding.
        #[unsafe(method(drawRect:))]
        unsafe fn draw_rect(&self, _dirty_rect: NSRect) {
            let [red, green, blue, alpha] = self.ivars().color.get();
            NSColor::colorWithRed_green_blue_alpha(red, green, blue, alpha).setStroke();
            let bounds = self.bounds();
            let inset = 0.75;
            let rect = NSRect::new(
                NSPoint::new(bounds.origin.x + inset, bounds.origin.y + inset),
                NSSize::new(
                    (bounds.size.width - 2.0 * inset).max(0.0),
                    (bounds.size.height - 2.0 * inset).max(0.0),
                ),
            );
            let path = NSBezierPath::bezierPathWithRect(rect);
            path.setLineWidth(1.5);
            path.stroke();
        }
    }
);

impl HighlightStrokeView {
    /// A stroke view drawing `color` on the main thread.
    fn new(mtm: MainThreadMarker, color: [f64; 4]) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(HighlightStrokeIvars { color: Cell::new(color) });
        // SAFETY: superclass init matches, called once on the allocated subclass.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this
    }
}

/// The highlight overlay: a borderless window with a translucent fill and a stroked border, above
/// its host, ignoring mouse events. A borderless window never becomes key, and `orderFrontRegardless`
/// activates nothing, so the overlay cannot steal the drag's events or the app's focus.
fn overlay_window(mtm: MainThreadMarker, color: [f64; 4]) -> Retained<NSWindow> {
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0));
    // SAFETY: `initWithContentRect:styleMask:backing:defer:` is AppKit's designated window
    // initializer; `NSWindow::alloc` hands it a fresh allocated window and the call returns that
    // window retained.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            frame,
            NSWindowStyleMask::Borderless,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    // SAFETY: the window is retained here for the whole drag and never closed, so AppKit must not
    // release it behind this code's back when it is ordered out.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setOpaque(false);
    window.setHasShadow(false);
    window.setIgnoresMouseEvents(true);
    let [red, green, blue, alpha] = color;
    window.setBackgroundColor(Some(&NSColor::colorWithRed_green_blue_alpha(red, green, blue, alpha)));
    // The border over the fill, as the reference's ZoneHighlightView draws it: the same accent at
    // 0.85 alpha. The content view fills the window's content rect and follows its resizes.
    let stroke = HighlightStrokeView::new(mtm, [red, green, blue, 0.85]);
    window.setContentView(Some(stroke.as_super()));
    window
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host frame at (100, 100), 800 x 600.
    fn frame() -> Rect {
        Rect { x: 100.0, y: 100.0, w: 800.0, h: 600.0 }
    }

    #[test]
    fn the_nearest_edge_wins() {
        let landing = LandingWidths::uniform(200.0);
        assert_eq!(nearest_side(frame(), (150.0, 400.0), landing), Some(DockSide::Left));
        assert_eq!(nearest_side(frame(), (850.0, 400.0), landing), Some(DockSide::Right));
        assert_eq!(nearest_side(frame(), (500.0, 650.0), landing), Some(DockSide::Top));
        assert_eq!(nearest_side(frame(), (500.0, 150.0), landing), Some(DockSide::Bottom));
    }

    #[test]
    fn a_point_no_landing_width_reaches_docks_nowhere() {
        let landing = LandingWidths::uniform(100.0);
        assert_eq!(nearest_side(frame(), (500.0, 400.0), landing), None);
    }

    #[test]
    fn a_side_without_width_never_takes_a_drop() {
        let landing = LandingWidths { left: 0.0, right: 200.0, top: 0.0, bottom: 0.0 };
        assert_eq!(nearest_side(frame(), (150.0, 400.0), landing), None);
        assert_eq!(nearest_side(frame(), (850.0, 400.0), landing), Some(DockSide::Right));
    }

    #[test]
    fn equally_near_sides_break_in_the_fixed_order() {
        let landing = LandingWidths::uniform(300.0);
        // Left and bottom are both 200 away: left comes first in the tie order.
        assert_eq!(nearest_side(frame(), (300.0, 300.0), landing), Some(DockSide::Left));
        // Right and top are both 200 away: right comes before top.
        assert_eq!(nearest_side(frame(), (700.0, 500.0), landing), Some(DockSide::Right));
    }

    #[test]
    fn a_clearly_nearer_side_wins_over_the_tie_order() {
        let landing = LandingWidths::uniform(300.0);
        // Right is 20 away, top 10: top wins although right comes first in the tie order.
        assert_eq!(nearest_side(frame(), (880.0, 690.0), landing), Some(DockSide::Top));
    }

    #[test]
    fn the_landing_zone_hugs_its_edge() {
        let landing = LandingWidths { left: 120.0, right: 140.0, top: 160.0, bottom: 180.0 };
        assert_eq!(landing_zone(frame(), DockSide::Left, landing), Rect { x: 100.0, y: 100.0, w: 120.0, h: 600.0 });
        assert_eq!(landing_zone(frame(), DockSide::Right, landing), Rect { x: 760.0, y: 100.0, w: 140.0, h: 600.0 });
        assert_eq!(landing_zone(frame(), DockSide::Top, landing), Rect { x: 100.0, y: 540.0, w: 800.0, h: 160.0 });
        assert_eq!(landing_zone(frame(), DockSide::Bottom, landing), Rect { x: 100.0, y: 100.0, w: 800.0, h: 180.0 });
    }

    #[test]
    fn the_frame_contains_its_edges() {
        assert!(contains(frame(), (100.0, 100.0)));
        assert!(contains(frame(), (900.0, 700.0)));
        assert!(!contains(frame(), (99.0, 400.0)));
        assert!(!contains(frame(), (500.0, 701.0)));
    }

    #[test]
    fn the_loop_does_not_run_off_the_main_thread() {
        // Tests run on their own threads, never the main one, so the loop must refuse.
        let drag = BandDrag { float: "palette", hosts: &[], highlight_color: [0.0; 4], threshold: 10.0, start: None, already_moved: false };
        assert_eq!(run_band_drag(&drag), BandDrop::Unavailable);
        // A late-starting drag refuses the same way.
        let late =
            BandDrag { float: "palette", hosts: &[], highlight_color: [0.0; 4], threshold: 10.0, start: Some([1.0, 2.0]), already_moved: true };
        assert_eq!(run_band_drag(&late), BandDrop::Unavailable);
    }

    #[test]
    fn the_tear_watch_refuses_off_the_main_thread() {
        assert_eq!(watch_tear_press(10.0), TearPress::Unavailable);
    }

    #[test]
    fn the_threshold_is_chebyshev_from_the_start_point() {
        let start = NSPoint::new(100.0, 100.0);
        // Within the threshold on both axes: not moved.
        assert!(!moved_past(start, NSPoint::new(110.0, 110.0), 10.0));
        // Past on one axis only: moved.
        assert!(moved_past(start, NSPoint::new(111.0, 105.0), 10.0));
        assert!(moved_past(start, NSPoint::new(89.0, 100.0), 10.0));
        // The greater axis decides: 10 in x and 11 in y is past.
        assert!(moved_past(start, NSPoint::new(110.0, 111.0), 10.0));
    }
}
