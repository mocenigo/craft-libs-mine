//! macOS native header rows over floating dock windows and docked palettes.
//!
//! A floating dock group whose mount opened an OS window of its own can show the ported MultiTabbed
//! header row — close button, column chevron, title — attached above the app's rendering
//! ([`attach_palette_header`]), instead of its egui title row. A docked palette gets the same row
//! pinned at its place inside the root window ([`attach_docked_header`]), where a press past the
//! threshold tears the palette away as a float: the row reports
//! [`NativeOutcome::TearAway`](craft_window::NativeOutcome::TearAway), the egui side floats the
//! palette and notes the press ([`note_pending_tear`]), and the float row that then attaches takes
//! the still-held press over ([`arm_continuation_if_pending`]), so the drag that tore the palette
//! away continues on the float and docks on release without moving a further threshold. The
//! rows' callbacks report through a queue the caller drains in its next pass
//! ([`drain_palette_outcomes_for`]); a press on a float's row runs the native band drag session over
//! the root window as the drop host and reports where the button came up. Everything here is macOS
//! only; other platforms keep the egui title row.

use std::cell::RefCell;

use craft_window::{
    BandDrag, CloseColors, HeaderLayout, HostWindow, LandingWidths, NativeOutcome, TearPress, accent_color, attach_float_header,
    attach_header_at, continue_band_drag_on_next_move, drain_outcomes_for, left_mouse_down, push_outcome, register_header,
    run_band_drag, unregister_header, watch_tear_press, with_header,
};
use egui::{Context, ViewportId};

use super::host::WindowHost;
use crate::runtime::egui::viewports;

/// How far a press must move, in points, before it counts as a drag rather than a click: the
/// reference's threshold.
const THRESHOLD: f64 = 10.0;

/// The depth of a drop zone along a host window's edge, in points: the reference's default landing
/// width.
const LANDING: f64 = 220.0;

thread_local! {
    /// The press point of a tear the egui side has just applied, in raw AppKit screen points
    /// (bottom-left origin): one mouse, one tear at a time. Set by [`note_pending_tear`] when the
    /// float action runs, consumed by [`arm_continuation_if_pending`] as the float row attaches.
    static PENDING_TEAR: RefCell<Option<[f64; 2]>> = const { RefCell::new(None) };
}

/// The content area's top-left corner of `viewport`'s window in physical screen pixels, top-left
/// origin, as `attach_float_header` and `attach_header_at` take it to pick among windows that
/// share a title: the window's reported inner corner times its scale, which is what takes the
/// window's points to physical pixels.
fn client_origin(ctx: &Context, viewport: ViewportId) -> Option<[i32; 2]> {
    WindowHost::of(ctx).facts(viewport).and_then(|facts| {
        let scale = facts.scale?;
        Some([(facts.inner.min.x * scale).round() as i32, (facts.inner.min.y * scale).round() as i32])
    })
}

/// `rect` — `[x, y, width, height]` in egui points in the root window's space, top-left origin — as
/// the content view's logical points, flipped (top-left origin, y down from the content top), which
/// `attach_header_at` and `AttachedHeader::set_rect` take. The window's own points are the content
/// view's logical points as they are: it is the backing scale that takes points to physical screen
/// pixels, as [`client_origin`] does for the window's corner, so the rect passes through widened and
/// unflipped — egui's window space is already top-left origin over the content.
fn content_rect(rect: [f32; 4]) -> [f64; 4] {
    let [x, y, width, height] = rect;
    [f64::from(x), f64::from(y), f64::from(width), f64::from(height)]
}

/// Attaches a native header row titled `title` to the OS window of `viewport`, registered under
/// `token`. Returns whether the row is attached now; a failed attach (the window not found yet, or
/// not uniquely) is retried by the caller's next pass, and until it succeeds the caller keeps its
/// egui title row. The row's callbacks report under `token`: close and chevron clicks, and a press
/// on the row itself, which runs the band drag session with the root window as the drop host.
pub fn attach_palette_header(ctx: &Context, viewport: ViewportId, token: u64, title: &str) -> bool {
    let Some(window_title) = viewports::title_of(ctx, viewport) else { return false };
    let origin = client_origin(ctx, viewport);
    let host_title = viewports::title_of(ctx, ViewportId::ROOT).unwrap_or_default();
    let float_title = window_title.clone();
    let repaint = ctx.clone();
    let on_press = move || {
        let hosts = [HostWindow { title: &host_title, landing: LandingWidths::uniform(LANDING) }];
        // The highlight fill is the system accent at the reference's 0.22 alpha, read when the
        // drag starts so it follows the application's accent color. A fresh press on the float's
        // row runs as before; a torn-away press continues through the monitor installed by
        // arm_continuation_if_pending, not through this callback.
        let drag = BandDrag {
            float: &float_title,
            hosts: &hosts,
            highlight_color: accent_color(0.22),
            threshold: THRESHOLD,
            start: None,
            already_moved: false,
        };
        push_outcome(token, NativeOutcome::Drag(run_band_drag(&drag)));
        // The outcome is drained in a later pass; ask for one even when no further input event
        // arrives to schedule it.
        repaint.request_repaint();
    };
    let on_close = move || push_outcome(token, NativeOutcome::Close);
    let on_chevron = move || push_outcome(token, NativeOutcome::Chevron);
    match attach_float_header(&window_title, origin, title, on_close, on_chevron, on_press) {
        Some(header) => {
            register_header(token, header);
            true
        }
        None => false,
    }
}

/// Attaches a native header row titled `title` at `rect` inside the root window's content, with
/// `layout` applied, registered under `token`. `rect` is `[x, y, width, height]` in egui points in
/// the root window's space, top-left origin, converted to the content view's logical points as
/// [`content_rect`] does. Returns whether the row is attached now; a failed attach (the root window
/// not found yet, or not uniquely among windows of its title) is retried by the caller's next
/// pass, and until it succeeds the caller keeps its egui header row. The row's callbacks report under
/// `token`: close and chevron clicks, and a press on the row itself, which watches for the tear
/// threshold and reports [`NativeOutcome::TearAway`](craft_window::NativeOutcome::TearAway) when
/// the press moves past it with the button still held — a plain click reports nothing.
pub fn attach_docked_header(ctx: &Context, token: u64, title: &str, layout: HeaderLayout, rect: [f32; 4]) -> bool {
    let Some(window_title) = viewports::title_of(ctx, ViewportId::ROOT) else { return false };
    let origin = client_origin(ctx, ViewportId::ROOT);
    let rect = content_rect(rect);
    let repaint = ctx.clone();
    let on_press = move || {
        if let TearPress::Drag { start, mouse } = watch_tear_press(THRESHOLD) {
            push_outcome(token, NativeOutcome::TearAway { press: start, mouse });
            // The tear is applied in a later pass; ask for one even when the pointer then holds
            // still and no further input event arrives to schedule it.
            repaint.request_repaint();
        }
    };
    let on_close = move || push_outcome(token, NativeOutcome::Close);
    let on_chevron = move || push_outcome(token, NativeOutcome::Chevron);
    match attach_header_at(&window_title, origin, rect, title, on_close, on_chevron, on_press) {
        Some(header) => {
            header.set_layout(layout);
            register_header(token, header);
            true
        }
        None => false,
    }
}

/// Whether a native header row is registered under `token`.
pub fn palette_header_attached(token: u64) -> bool {
    with_header(token, |_| ()).is_some()
}

/// Updates the row registered under `token`: its title, where the palette sits (which moves the
/// title and shows or hides the chevron) and the chevron's glyph.
pub fn update_palette_header(token: u64, title: &str, layout: HeaderLayout, collapsed: bool) {
    with_header(token, |header| {
        header.set_title(title);
        header.set_layout(layout);
        header.set_collapsed(collapsed);
    });
}

/// Re-syncs the docked row registered under `token` for the pass: its title, layout and chevron
/// glyph, and its `rect` — `[x, y, width, height]` in egui points in the root window's space,
/// top-left origin, converted as [`content_rect`] does — as the dock layout moved it. Does nothing
/// when no row is registered under `token`.
pub fn update_docked_header(token: u64, title: &str, layout: HeaderLayout, collapsed: bool, rect: [f32; 4]) {
    let rect = content_rect(rect);
    with_header(token, |header| {
        header.set_title(title);
        header.set_layout(layout);
        header.set_collapsed(collapsed);
        header.set_rect(rect);
    });
}

/// Sets the close button's colors on the row registered under `token`, for an application whose
/// color theme changes. The chevron and the title keep their system colors, which follow the
/// appearance on their own.
pub fn set_palette_header_colors(token: u64, colors: CloseColors) {
    with_header(token, |header| header.set_colors(colors));
}

/// Detaches the row registered under `token`, when the palette it heads closes. The same for a
/// floating and a docked row.
pub fn detach_palette_header(token: u64) {
    unregister_header(token);
}

/// Notes the screen point a tear's press began at, in raw AppKit screen points (bottom-left origin).
/// The egui side calls this when it applies the float action for a
/// [`NativeOutcome::TearAway`](craft_window::NativeOutcome::TearAway), so the float row that
/// attaches under the still-held button can take the press over with
/// [`arm_continuation_if_pending`]. One mouse, one tear: a later note replaces an earlier one.
pub fn note_pending_tear(start: [f64; 2]) {
    PENDING_TEAR.with(|pending| *pending.borrow_mut() = Some(start));
}

/// Consumes the pending tear noted by [`note_pending_tear`], when the left button is still held,
/// and continues its drag on `viewport`'s float: installs a local event monitor that runs the band
/// drag for the float on the press's next movement, from the original press point and already
/// moved, reporting the drop under `token`. A press that began on a docked row keeps its dragged
/// events routed to the window that received the mouse-down, so the float's own row never sees
/// them — the monitor sees every event targeted at the application before dispatch. Returns
/// whether the continuation was installed. With no pending tear, or with the button already
/// released, the slot is dropped and nothing is installed. Called by the float wiring right after
/// its header attach succeeds.
pub fn arm_continuation_if_pending(ctx: &Context, viewport: ViewportId, token: u64) -> bool {
    let start = PENDING_TEAR.with(|pending| pending.borrow_mut().take());
    let Some(start) = start.filter(|_| left_mouse_down()) else { return false };
    let Some(float_title) = viewports::title_of(ctx, viewport) else { return false };
    let host_title = viewports::title_of(ctx, ViewportId::ROOT).unwrap_or_default();
    let repaint = ctx.clone();
    continue_band_drag_on_next_move(float_title, host_title, LANDING, accent_color(0.22), THRESHOLD, start, move |drop| {
        push_outcome(token, NativeOutcome::Drag(drop));
        repaint.request_repaint();
    })
}

/// The height of the native header row, in points: `UtilityHeader::HEIGHT` in craft-appkit, kept
/// here so the dock code reserves the band without naming the AppKit crate.
pub const PALETTE_HEADER_HEIGHT: f32 = 30.0;

/// Drains the outcomes reported under `token` since the last call, leaving every other token's
/// queued, in the order they arrived.
pub fn drain_palette_outcomes_for(token: u64) -> Vec<NativeOutcome> {
    drain_outcomes_for(token)
}
