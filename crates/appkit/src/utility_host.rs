//! Hosting of the native utility-palette header row in an app window, macOS only.
//!
//! [`attach_float_header`] finds an app window and pins the ported [`UtilityHeader`](crate::utility_panel::UtilityHeader)
//! row to the top of its content view, above the app's own rendering, so the palette shows one
//! native header — the close button, the column-only chevron and the title — instead of an
//! app-drawn title row. [`attach_header_at`] pins the same row at an arbitrary rect inside the
//! content view instead, for a docked palette whose header sits in the dock's own column or row,
//! keeping the four placement constraints so a per-pass re-sync can move the row. The window is
//! found by its title; when several windows share the title,
//! the one whose content area starts at the given client origin is taken, and the attach fails
//! while the match is not exactly one window (the caller tries again later). Two windows with one
//! title at one origin remain indistinguishable, as everywhere else in the window library.
//!
//! AppKit views are confined to the main thread and are neither `Send` nor `Sync`, so an egui pass
//! cannot keep them in its own memory. [`register_header`] and the outcome queue below keep them in
//! thread-local storage instead: every access — an egui pass, a native callback — runs on the main
//! thread, where eframe runs the app and AppKit delivers events.

use std::cell::RefCell;
use std::collections::HashMap;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{NSApplication, NSLayoutAttribute, NSLayoutConstraint, NSLayoutRelation, NSWindow};
use objc2_foundation::{NSArray, NSString};

use crate::utility_drag::BandDrop;
use crate::utility_panel::{CloseColors, HeaderLayout, UtilityHeader};

/// The same object reference with its pointee type erased.
///
/// # Safety
///
/// `AnyObject` has the same layout as any object reference; the pointee type is erased, not converted.
unsafe fn as_any<T: Message + ?Sized>(obj: &T) -> &AnyObject {
    unsafe { &*(std::ptr::from_ref(obj) as *const AnyObject) }
}

/// A native header row attached to an app window. Dropping it does not detach the row;
/// call [`detach`](Self::detach) to remove it.
pub struct AttachedHeader {
    header: UtilityHeader,
    /// The row's four placement constraints — leading, top, width, height, in `rect` component
    /// order — when it was pinned at an arbitrary rect by [`attach_header_at`], kept so
    /// [`set_rect`](Self::set_rect) can re-sync them. `None` when the row is pinned to the window's
    /// top band by [`attach_float_header`].
    rect_constraints: Option<[Retained<NSLayoutConstraint>; 4]>,
}

impl AttachedHeader {
    /// Applies where the palette sits, moving the title and showing or hiding the chevron.
    pub fn set_layout(&self, layout: HeaderLayout) {
        self.header.set_layout(layout);
    }

    /// Arms the press: the next drag event on the row while the left button is held fires
    /// `on_press`, so a drag that started on a docked header continues on the row of the float
    /// that appears under the cursor.
    pub fn arm_press(&self) {
        self.header.arm_press();
    }

    /// Re-pins the row to `rect` — `[x, y, width, height]` in the content view's logical points,
    /// flipped (top-left origin, y down from the content top) — by updating the four placement
    /// constraints' constants, for a per-pass re-sync as the dock layout changes. Does nothing when
    /// the row was attached to the top band rather than at a rect.
    pub fn set_rect(&self, rect: [f64; 4]) {
        let Some(constraints) = &self.rect_constraints else { return };
        for (constraint, constant) in constraints.iter().zip(rect) {
            constraint.setConstant(constant);
        }
    }

    /// Sets the chevron glyph: down while shown, right while collapsed.
    pub fn set_collapsed(&self, collapsed: bool) {
        self.header.set_collapsed(collapsed);
    }

    /// Replaces the title text.
    pub fn set_title(&self, title: &str) {
        self.header.set_title(title);
    }

    /// Sets the close button's colors, for an application whose color theme changes.
    pub fn set_colors(&self, colors: CloseColors) {
        self.header.set_colors(colors);
    }

    /// Removes the row from its window.
    pub fn detach(self) {
        self.header.view().removeFromSuperview();
    }
}

/// Attaches a native header row titled `title` to the top of the app window titled `window_title`.
///
/// When several windows share `window_title`, `client_origin` — the content area's top-left corner
/// in physical screen pixels, top-left origin — picks the one it starts at, within two pixels;
/// the attach returns `None` while the match is not exactly one window. With one window of the
/// title the origin is not consulted. `None` also off the main thread, where no AppKit view may be
/// created, and when no window has the title.
///
/// The row is pinned to the content view's leading, trailing and top edges and keeps its own
/// 30pt height ([`UtilityHeader::HEIGHT`]); it draws no background, so the palette surface the app
/// paints under the band shows through. `on_close` and `on_chevron` fire from the buttons,
/// `on_press` from a press on the row itself, where the caller starts the drag session.
pub fn attach_float_header(
    window_title: &str,
    client_origin: Option<[i32; 2]>,
    title: &str,
    on_close: impl Fn() + 'static,
    on_chevron: impl Fn() + 'static,
    on_press: impl Fn() + 'static,
) -> Option<AttachedHeader> {
    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    let window = pick_window(&app, window_title, client_origin)?;
    let header = UtilityHeader::new(title, on_close, on_chevron, on_press)?;
    let content = window.contentView()?;
    content.addSubview(header.view());
    // SAFETY: pins between the header and its own superview only.
    unsafe {
        let row = as_any(header.view());
        let host = as_any(&*content);
        let pin = |attribute: NSLayoutAttribute, constant: f64| {
            NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                row,
                attribute,
                NSLayoutRelation::Equal,
                Some(host),
                attribute,
                1.0,
                constant,
            )
        };
        let pins = [
            pin(NSLayoutAttribute::Leading, 0.0),
            pin(NSLayoutAttribute::Trailing, 0.0),
            pin(NSLayoutAttribute::Top, 0.0),
        ];
        NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&pins));
    }
    Some(AttachedHeader { header, rect_constraints: None })
}

/// Attaches a native header row titled `title` at `rect` inside the app window titled
/// `window_title`. The window is picked exactly as [`attach_float_header`] picks it — by title,
/// disambiguated by `client_origin` when several share the title, `None` while the match is not
/// exactly one window — and `None` also off the main thread, where no AppKit view may be created.
///
/// `rect` is `[x, y, width, height]` in the content view's logical points, flipped (top-left
/// origin, y down from the content top). Unlike the top-band attach, which pins the row's leading,
/// trailing and top edges, this pins its leading, top, width and height attributes to the four
/// constants, and the four constraints are kept on the returned header so a per-pass re-sync as
/// the dock layout changes can move the row with [`AttachedHeader::set_rect`]. `on_close` and
/// `on_chevron` fire from the buttons, `on_press` from a press on the row itself, where the caller
/// starts the tear-away drag session.
pub fn attach_header_at(
    window_title: &str,
    client_origin: Option<[i32; 2]>,
    rect: [f64; 4],
    title: &str,
    on_close: impl Fn() + 'static,
    on_chevron: impl Fn() + 'static,
    on_press: impl Fn() + 'static,
) -> Option<AttachedHeader> {
    let mtm = MainThreadMarker::new()?;
    let app = NSApplication::sharedApplication(mtm);
    let window = pick_window(&app, window_title, client_origin)?;
    let header = UtilityHeader::new(title, on_close, on_chevron, on_press)?;
    let content = window.contentView()?;
    content.addSubview(header.view());
    // SAFETY: pins between the header and its own superview only.
    let constraints = unsafe { pin_rect(as_any(header.view()), as_any(&*content), rect) };
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&constraints));
    Some(AttachedHeader { header, rect_constraints: Some(constraints) })
}

/// The four constraints pinning `view` to `rect` inside `host`: leading = x, top = y, width = w,
/// height = h, in the order of `rect`'s components, so the caller can re-sync them by index.
///
/// # Safety
///
/// AppKit requires both views to share a hierarchy; the caller guarantees it.
unsafe fn pin_rect(view: &AnyObject, host: &AnyObject, rect: [f64; 4]) -> [Retained<NSLayoutConstraint>; 4] {
    let [x, y, w, h] = rect;
    // SAFETY: the caller guarantees the hierarchy; each pin relates `view` to its superview only,
    // or to nothing for the size pins.
    unsafe {
        [
            NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                view,
                NSLayoutAttribute::Leading,
                NSLayoutRelation::Equal,
                Some(host),
                NSLayoutAttribute::Leading,
                1.0,
                x,
            ),
            NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                view,
                NSLayoutAttribute::Top,
                NSLayoutRelation::Equal,
                Some(host),
                NSLayoutAttribute::Top,
                1.0,
                y,
            ),
            NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                view,
                NSLayoutAttribute::Width,
                NSLayoutRelation::Equal,
                None,
                NSLayoutAttribute::NotAnAttribute,
                1.0,
                w,
            ),
            NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                view,
                NSLayoutAttribute::Height,
                NSLayoutRelation::Equal,
                None,
                NSLayoutAttribute::NotAnAttribute,
                1.0,
                h,
            ),
        ]
    }
}

/// The window titled `title`, disambiguated by `client_origin` when several share the title.
fn pick_window(app: &NSApplication, title: &str, client_origin: Option<[i32; 2]>) -> Option<Retained<NSWindow>> {
    let title = NSString::from_str(title);
    let candidates: Vec<Retained<NSWindow>> =
        app.windows().to_vec().into_iter().filter(|window| window.title().isEqualToString(&title)).collect();
    if candidates.len() == 1 {
        return candidates.into_iter().next();
    }
    let origin = client_origin?;
    let mut matching = candidates.into_iter().filter(|window| {
        content_origin(window).is_some_and(|at| (at[0] - origin[0]).abs() <= 2 && (at[1] - origin[1]).abs() <= 2)
    });
    match (matching.next(), matching.next()) {
        (Some(window), None) => Some(window),
        _ => None,
    }
}

/// The content area's top-left corner in physical screen pixels, top-left origin: AppKit reports
/// screen rects bottom-left, in points, so the corner is flipped against the window's screen and
/// scaled by the window's backing scale.
fn content_origin(window: &NSWindow) -> Option<[i32; 2]> {
    let content = window.contentView()?;
    let screen = window.screen()?;
    let rect = window.convertRectToScreen(content.frame());
    let scale = window.backingScaleFactor();
    let x = rect.origin.x * scale;
    let y = (screen.frame().size.height - rect.origin.y - rect.size.height) * scale;
    Some([x.round() as i32, y.round() as i32])
}

/// An outcome of a native header's interaction, reported from a native callback outside any egui
/// pass. The caller drains them with [`drain_outcomes`] in its next pass and applies them to its
/// model.
#[derive(Clone, Debug, PartialEq)]
pub enum NativeOutcome {
    /// The close button was clicked.
    Close,
    /// The collapse chevron was clicked.
    Chevron,
    /// A press on the header row ran the drag session and ended thus.
    Drag(BandDrop),
    /// A press on a docked header's row moved past the tear threshold while the button was still
    /// held, as [`watch_tear_press`](crate::utility_drag::watch_tear_press) reported: the palette
    /// should tear away as a float. The points are raw AppKit screen points (bottom-left origin),
    /// straight from the watch.
    TearAway {
        /// Where the press began, in raw AppKit screen points (bottom-left origin).
        press: [f64; 2],
        /// Where the threshold was crossed, in raw AppKit screen points (bottom-left origin).
        mouse: [f64; 2],
    },
}

thread_local! {
    /// The attached headers, by the caller's token. Main-thread confinement: every access runs on
    /// the thread that created the views.
    static HEADERS: RefCell<HashMap<u64, AttachedHeader>> = RefCell::new(HashMap::new());
    /// The outcomes pushed from native callbacks, in the order they arrived.
    static OUTCOMES: RefCell<Vec<(u64, NativeOutcome)>> = const { RefCell::new(Vec::new()) };
}

/// Registers `header` under `token`, detaching any header earlier registered under it. Call on the
/// main thread, from the pass that attached the header.
pub fn register_header(token: u64, header: AttachedHeader) {
    HEADERS.with(|headers| {
        if let Some(earlier) = headers.borrow_mut().insert(token, header) {
            earlier.detach();
        }
    });
}

/// Runs `f` with the header registered under `token`, if any. Call on the main thread.
pub fn with_header<R>(token: u64, f: impl FnOnce(&AttachedHeader) -> R) -> Option<R> {
    HEADERS.with(|headers| headers.borrow().get(&token).map(f))
}

/// Removes the header registered under `token` and detaches it from its window. Call on the main
/// thread, when the palette the header heads closes.
pub fn unregister_header(token: u64) {
    HEADERS.with(|headers| {
        if let Some(header) = headers.borrow_mut().remove(&token) {
            header.detach();
        }
    });
}

/// Pushes an outcome reported from a native callback under `token`. Call on the main thread; the
/// callback runs there, inside the header's own event handling.
pub fn push_outcome(token: u64, outcome: NativeOutcome) {
    OUTCOMES.with(|outcomes| outcomes.borrow_mut().push((token, outcome)));
}

/// Drains the outcomes pushed since the last call, in the order they arrived. Call on the main
/// thread, from the pass that applies them.
pub fn drain_outcomes() -> Vec<(u64, NativeOutcome)> {
    OUTCOMES.with(|outcomes| std::mem::take(&mut *outcomes.borrow_mut()))
}

/// Drains the outcomes reported under `token`, leaving every other token's queued. Call on the main
/// thread, from the pass of the row that reported them.
pub fn drain_outcomes_for(token: u64) -> Vec<NativeOutcome> {
    OUTCOMES.with(|outcomes| {
        let (taken, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut *outcomes.borrow_mut()).into_iter().partition(|(t, _)| *t == token);
        *outcomes.borrow_mut() = kept;
        taken.into_iter().map(|(_, outcome)| outcome).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outcomes_drain_in_the_order_they_arrived() {
        drain_outcomes();
        push_outcome(7, NativeOutcome::Close);
        push_outcome(9, NativeOutcome::Chevron);
        push_outcome(7, NativeOutcome::Drag(BandDrop::Click));
        assert_eq!(
            drain_outcomes(),
            vec![
                (7, NativeOutcome::Close),
                (9, NativeOutcome::Chevron),
                (7, NativeOutcome::Drag(BandDrop::Click)),
            ]
        );
        assert!(drain_outcomes().is_empty());
    }

    #[test]
    fn a_token_without_a_header_has_none() {
        assert!(with_header(41, |_| ()).is_none());
        unregister_header(41);
    }
}
