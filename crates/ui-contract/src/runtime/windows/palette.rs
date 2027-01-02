//! macOS native header rows over floating dock windows.
//!
//! A floating dock group whose mount opened an OS window of its own can show the ported MultiTabbed
//! header row — close button, column chevron, title — attached above the app's rendering
//! ([`attach_palette_header`]), instead of its egui title row. The row's callbacks report through a
//! queue the caller drains in its next pass ([`drain_palette_outcomes`]); a press on the row runs
//! the native band drag session over the root window as the drop host and reports where the button
//! came up. Everything here is macOS only; other platforms keep the egui title row.

use craft_window::{
    BandDrag, CloseColors, HeaderLayout, HostWindow, LandingWidths, NativeOutcome, accent_color, attach_float_header, drain_outcomes_for,
    push_outcome, register_header, run_band_drag, unregister_header, with_header,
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

/// Attaches a native header row titled `title` to the OS window of `viewport`, registered under
/// `token`. Returns whether the row is attached now; a failed attach (the window not found yet, or
/// not uniquely) is retried by the caller's next pass, and until it succeeds the caller keeps its
/// egui title row. The row's callbacks report under `token`: close and chevron clicks, and a press
/// on the row itself, which runs the band drag session with the root window as the drop host.
pub fn attach_palette_header(ctx: &Context, viewport: ViewportId, token: u64, title: &str) -> bool {
    let Some(window_title) = viewports::title_of(ctx, viewport) else { return false };
    let origin = WindowHost::of(ctx).facts(viewport).and_then(|facts| {
        let scale = facts.scale?;
        Some([(facts.inner.min.x * scale).round() as i32, (facts.inner.min.y * scale).round() as i32])
    });
    let host_title = viewports::title_of(ctx, ViewportId::ROOT).unwrap_or_default();
    let float_title = window_title.clone();
    let on_press = move || {
        let hosts = [HostWindow { title: &host_title, landing: LandingWidths::uniform(LANDING) }];
        // The highlight fill is the system accent at the reference's 0.22 alpha, read when the
        // drag starts so it follows the application's accent color.
        let drag = BandDrag { float: &float_title, hosts: &hosts, highlight_color: accent_color(0.22), threshold: THRESHOLD };
        push_outcome(token, NativeOutcome::Drag(run_band_drag(&drag)));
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

/// Sets the close button's colors on the row registered under `token`, for an application whose
/// color theme changes. The chevron and the title keep their system colors, which follow the
/// appearance on their own.
pub fn set_palette_header_colors(token: u64, colors: CloseColors) {
    with_header(token, |header| header.set_colors(colors));
}

/// Detaches the row registered under `token`, when the palette it heads closes.
pub fn detach_palette_header(token: u64) {
    unregister_header(token);
}

/// The height of the native header row, in points: `UtilityHeader::HEIGHT` in craft-appkit, kept
/// here so the dock code reserves the band without naming the AppKit crate.
pub const PALETTE_HEADER_HEIGHT: f32 = 30.0;

/// Drains the outcomes reported under `token` since the last call, leaving every other token's
/// queued, in the order they arrived.
pub fn drain_palette_outcomes_for(token: u64) -> Vec<NativeOutcome> {
    drain_outcomes_for(token)
}
