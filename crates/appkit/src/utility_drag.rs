//! The AppKit primitives of an app-owned modal window-drag loop, behind a safe API: the tracking run-loop mode,
//! the `nextEvent` match, the window moves and the event re-send. macOS only; the crate is empty elsewhere.
//!
//! Provenance (repo rules 23/24): derived from the MIT-licensed demo "Programmatic NSWindow Tabbing" (Christian
//! Tietze / Roberto Avanzi), reference copy at `reference/nswindow-tabbing/UtilityDocking.swift`; reading and
//! deriving authorized by the owner on 30 Dec. The loop these primitives serve mirrors `beginDraggingUtility`
//! (demo lines ~633-681): `-[NSApplication nextEventMatchingMask:untilDate:inMode:dequeue:]` in
//! `NSEventTrackingRunLoopMode`, `setFrameOrigin:` per left-mouse-dragged, `orderFrontRegardless`, end on
//! left-mouse-up, and a re-sent fresh left-mouse-down whose predecessor release was lost. Written fresh in Rust
//! against the objc2 0.3.2 bindings; no Swift code is copied.
//!
//! Every call here is a safe `pub fn` in the generated objc2 0.3.2 bindings (verified against the vendored
//! sources), so this module needs no `unsafe`. The one extern static the loop would otherwise read —
//! `NSEventTrackingRunLoopMode` — is passed by string value instead ([`tracking_run_loop_mode`]), the repo's
//! established safe pattern for AppKit constant strings; run-loop modes compare by string value, and
//! `NSRunLoopMode` is a type alias for `NSString`.
//!
//! The port target: the loop itself will be driven from craft-ui-panels' docking module, which names the drag
//! target through the library's own window handles, not `NSApp.windows()` enumeration, so this module
//! deliberately has no window-picking helper. The spike's highlight overlay `NSView` waits for a spike verdict
//! and is not ported here.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSEventType, NSWindow};
use objc2_foundation::{NSDate, NSPoint, NSRect, NSString};

/// The tracking run-loop mode, by string value (`NSEventTrackingRunLoopMode`): the mode the drag loop's
/// [`next_event`] waits in. Passed as a string because reading the extern static would need `unsafe`; run-loop
/// modes compare by string value, so this is the same mode.
pub fn tracking_run_loop_mode() -> Retained<NSString> {
    NSString::from_str("NSEventTrackingRunLoopMode")
}

/// The shared application object (`+[NSApplication sharedApplication]`).
pub fn shared_application(mtm: MainThreadMarker) -> Retained<NSApplication> {
    NSApplication::sharedApplication(mtm)
}

/// A date far in the future (`+[NSDate distantFuture]`): the `until` bound that lets [`next_event`] wait
/// indefinitely for a matching event.
pub fn distant_future() -> Retained<NSDate> {
    NSDate::distantFuture()
}

/// The event mask the drag loop watches: left-mouse dragged, up and down.
pub fn drag_event_mask() -> NSEventMask {
    NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp | NSEventMask::LeftMouseDown
}

/// The next event matching `mask` (`-[NSApplication nextEventMatchingMask:untilDate:inMode:dequeue:]`), waiting
/// until `until` in the run-loop mode `mode`, and removed from the queue when `dequeue` is true. `None` when no
/// event arrives before `until`, which cannot happen with [`distant_future`].
pub fn next_event(
    app: &NSApplication,
    mask: NSEventMask,
    until: &NSDate,
    mode: &NSString,
    dequeue: bool,
) -> Option<Retained<NSEvent>> {
    app.nextEventMatchingMask_untilDate_inMode_dequeue(mask, Some(until), mode, dequeue)
}

/// The event's type (`-[NSEvent type]`). The drag loop moves the window on `LeftMouseDragged` and ends on the
/// predicates below.
pub fn event_type(event: &NSEvent) -> NSEventType {
    event.r#type()
}

/// Whether the event is a left-mouse-up: the drag loop's end condition.
pub fn is_left_mouse_up(event: &NSEvent) -> bool {
    event.r#type() == NSEventType::LeftMouseUp
}

/// Whether the event is a fresh left-mouse-down: the previous release never arrived (it was delivered to another
/// app), so the loop ends and re-sends the press with [`send_event`].
pub fn is_left_mouse_down(event: &NSEvent) -> bool {
    event.r#type() == NSEventType::LeftMouseDown
}

/// The current mouse location in screen coordinates (`+[NSEvent mouseLocation]`).
pub fn mouse_location() -> NSPoint {
    NSEvent::mouseLocation()
}

/// The window's frame rectangle in screen coordinates (`-[NSWindow frame]`).
pub fn window_frame(window: &NSWindow) -> NSRect {
    window.frame()
}

/// Moves the window so its frame origin is `origin`, keeping its size (`-[NSWindow setFrameOrigin:]`).
pub fn set_window_origin(window: &NSWindow, origin: NSPoint) {
    window.setFrameOrigin(origin);
}

/// Moves the window in front of all other windows, regardless of its window level
/// (`-[NSWindow orderFrontRegardless]`).
pub fn order_front_regardless(window: &NSWindow) {
    window.orderFrontRegardless();
}

/// Sends `event` back through the application's normal dispatch (`-[NSApplication sendEvent:]`). The drag loop
/// uses this for the fresh left-mouse-down whose predecessor release was lost, so the press goes through normal
/// dispatch once the loop ends.
pub fn send_event(app: &NSApplication, event: &NSEvent) {
    app.sendEvent(event);
}
