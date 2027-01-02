//! Hosting of the native utility-palette header row in an app window, macOS only.
//!
//! [`attach_float_header`] finds an app window and pins the ported [`UtilityHeader`](crate::utility_panel::UtilityHeader)
//! row to the top of its content view, above the app's own rendering, so the palette shows one
//! native header — the close button, the column-only chevron and the title — instead of an
//! app-drawn title row. The window is found by its title; when several windows share the title,
//! the one whose content area starts at the given client origin is taken, and the attach fails
//! while the match is not exactly one window (the caller tries again later). Two windows with one
//! title at one origin remain indistinguishable, as everywhere else in the window library.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, Message};
use objc2_app_kit::{NSApplication, NSLayoutAttribute, NSLayoutConstraint, NSLayoutRelation, NSWindow};
use objc2_foundation::{NSArray, NSString};

use crate::utility_panel::{HeaderLayout, UtilityHeader};

/// The same object reference with its pointee type erased.
///
/// # Safety
///
/// `AnyObject` has the same layout as any object reference; the pointee type is erased, not converted.
unsafe fn as_any<T: Message + ?Sized>(obj: &T) -> &AnyObject {
    unsafe { &*(std::ptr::from_ref(obj) as *const AnyObject) }
}

/// A native header row attached to an app window's top band. Dropping it does not detach the row;
/// call [`detach`](Self::detach) to remove it.
pub struct AttachedHeader {
    header: UtilityHeader,
}

impl AttachedHeader {
    /// Applies where the palette sits, moving the title and showing or hiding the chevron.
    pub fn set_layout(&self, layout: HeaderLayout) {
        self.header.set_layout(layout);
    }

    /// Sets the chevron glyph: down while shown, right while collapsed.
    pub fn set_collapsed(&self, collapsed: bool) {
        self.header.set_collapsed(collapsed);
    }

    /// Replaces the title text.
    pub fn set_title(&self, title: &str) {
        self.header.set_title(title);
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
    Some(AttachedHeader { header })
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
