//! The native utility-palette chrome, ported verbatim from the MultiTabbed reference: its
//! `UtilityCloseButton` and `UtilityChevronButton` (a gray traffic light with a small cross that
//! turns red on hover and dims and grows while pressed, and the docked-only collapse chevron) and
//! the one header row that holds them with the title label. macOS only; the crate is empty
//! elsewhere, so platforms without AppKit keep their own platform-neutral rendering.
//!
//! The colors are the reference's sampled native traffic-light values, kept verbatim for now; a dark
//! style can replace them later. Every `unsafe` block says why it is sound, as the rest of the crate
//! does.

use std::cell::{Cell, RefCell};
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSApplicationDidBecomeActiveNotification, NSApplicationDidResignActiveNotification, NSBezierPath, NSColor, NSEvent,
    NSFont, NSFontWeightSemibold, NSLayoutAttribute, NSLayoutConstraint, NSLayoutRelation, NSLineCapStyle, NSLineJoinStyle, NSTextField,
    NSView,
};
use objc2_foundation::{NSArray, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString};

use crate::utility_drag::left_mouse_down;

/// The same object reference with its pointee type erased, as the reference's `as_any` helper does.
///
/// # Safety
///
/// `AnyObject` has the same layout as any object reference; the pointee type is erased, not converted.
unsafe fn as_any<T: objc2::Message + ?Sized>(obj: &T) -> &AnyObject {
    unsafe { &*(std::ptr::from_ref(obj) as *const AnyObject) }
}

/// The colors of the native close button, each as red, green, blue and alpha components. The
/// default is the MultiTabbed reference's verbatim values; an application whose color theme
/// changes sets its own through [`CloseButton::set_colors`] or [`UtilityHeader::set_colors`], and
/// the button redraws in them. The chevron and the title keep their system colors
/// (`secondaryLabelColor`), which follow the appearance on their own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloseColors {
    /// The idle dot.
    pub idle: [f64; 4],
    /// The dot under the pointer.
    pub hover: [f64; 4],
    /// The dot while pressed under the pointer (drawn one point larger).
    pub pressed: [f64; 4],
    /// The dot while pressed away from the pointer.
    pub pressed_idle: [f64; 4],
    /// The cross on the idle dot.
    pub idle_cross: [f64; 4],
    /// The cross on the red dot.
    pub hover_cross: [f64; 4],
}

impl Default for CloseColors {
    /// The reference's sampled native traffic-light values, verbatim.
    fn default() -> Self {
        CloseColors {
            idle: [214.0 / 255.0, 214.0 / 255.0, 217.0 / 255.0, 1.0],
            hover: [234.0 / 255.0, 136.0 / 255.0, 126.0 / 255.0, 1.0],
            pressed: [208.0 / 255.0, 120.0 / 255.0, 111.0 / 255.0, 1.0],
            pressed_idle: [190.0 / 255.0, 190.0 / 255.0, 192.0 / 255.0, 1.0],
            idle_cross: [0.45, 0.45, 0.45, 0.75],
            hover_cross: [173.0 / 255.0, 12.0 / 255.0, 9.0 / 255.0, 1.0],
        }
    }
}

/// The color as an AppKit color.
fn ns_color(c: [f64; 4]) -> Retained<NSColor> {
    NSColor::colorWithCalibratedRed_green_blue_alpha(c[0], c[1], c[2], c[3])
}

/// The ivars of the close button view.
struct CloseButtonIvars {
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    colors: Cell<CloseColors>,
    hover_tracking_area: Cell<Option<Retained<objc2_app_kit::NSTrackingArea>>>,
    activation_subscriptions: RefCell<Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    on_click: RefCell<Option<Box<dyn Fn()>>>,
}

define_class!(
    // SAFETY: NSView's subclassing requirements are met by the overrides below, which match the
    // AppKit signatures; the class implements no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = CloseButtonIvars]
    #[name = "CraftUtilityCloseButton"]
    struct CloseButtonView;

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for CloseButtonView {}

    impl CloseButtonView {
        /// The close glyph acts on the first click, without activating the app.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        unsafe fn draw_rect(&self, _dirty_rect: NSRect) {
            // Sizes kept verbatim from the reference: 14 pt dot, one point larger while pressed.
            // The colors are the ivars', the reference's values until the application sets its own.
            let bounds = self.bounds();
            let (mid_x, mid_y) = (bounds.mid().x, bounds.mid().y);
            let is_red = self.ivars().hovered.get() || self.ivars().pressed.get();
            let colors = self.ivars().colors.get();

            let circle = NSRect::new(NSPoint::new(mid_x - 7.0, mid_y - 7.0), NSSize::new(14.0, 14.0));
            if self.ivars().pressed.get() {
                // The pressed light is slightly larger and dimmer, like the native buttons.
                let pressed =
                    NSRect::new(NSPoint::new(circle.min().x - 1.0, circle.min().y - 1.0), NSSize::new(circle.size.width + 2.0, circle.size.height + 2.0));
                ns_color(if is_red { colors.pressed } else { colors.pressed_idle }).setFill();
                NSBezierPath::bezierPathWithOvalInRect(pressed).fill();
            } else {
                ns_color(if is_red { colors.hover } else { colors.idle }).setFill();
                NSBezierPath::bezierPathWithOvalInRect(circle).fill();
            }

            // The cross: slightly smaller than the circle, dark red on hover, gray otherwise. The
            // stroke thickness matches the native glyph.
            let reach: f64 = 3.0;
            let path = NSBezierPath::new();
            path.setLineWidth(1.6);
            path.setLineCapStyle(NSLineCapStyle::Round);
            ns_color(if is_red { colors.hover_cross } else { colors.idle_cross }).setStroke();
            path.moveToPoint(NSPoint::new(mid_x - reach, mid_y - reach));
            path.lineToPoint(NSPoint::new(mid_x + reach, mid_y + reach));
            path.moveToPoint(NSPoint::new(mid_x + reach, mid_y - reach));
            path.lineToPoint(NSPoint::new(mid_x - reach, mid_y + reach));
            path.stroke();
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            // SAFETY: super's implementation has no additional requirements.
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if let Some(area) = self.ivars().hover_tracking_area.take() {
                self.removeTrackingArea(&area);
            }
            // SAFETY: owner is this view; options match the API.
            let area = unsafe {
                objc2_app_kit::NSTrackingArea::initWithRect_options_owner_userInfo(
                    objc2_app_kit::NSTrackingArea::alloc(),
                    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                    objc2_app_kit::NSTrackingAreaOptions::MouseEnteredAndExited
                        | objc2_app_kit::NSTrackingAreaOptions::ActiveInActiveApp
                        | objc2_app_kit::NSTrackingAreaOptions::InVisibleRect,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
            self.ivars().hover_tracking_area.set(Some(area));
        }

        #[unsafe(method(mouseEntered:))]
        fn mouse_entered(&self, _event: &NSEvent) {
            self.ivars().hovered.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hovered.set(false);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            self.ivars().pressed.set(true);
            self.setNeedsDisplay(true);
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            self.ivars().pressed.set(false);
            self.setNeedsDisplay(true);

            let location = self.convertPoint_fromView(event.locationInWindow(), None);
            let inside = location.x >= 0.0 && location.y >= 0.0 && location.x < self.bounds().size.width && location.y < self.bounds().size.height;
            if inside
                && let Some(on_click) = self.ivars().on_click.borrow().as_ref()
            {
                on_click();
            }
        }
    }
);

impl CloseButtonView {
    fn new(mtm: MainThreadMarker, on_click: Box<dyn Fn()>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(CloseButtonIvars {
            hovered: Cell::new(false),
            pressed: Cell::new(false),
            colors: Cell::new(CloseColors::default()),
            hover_tracking_area: Cell::new(None),
            activation_subscriptions: RefCell::new(Vec::new()),
            on_click: RefCell::new(Some(on_click)),
        });
        // SAFETY: superclass init matches, called once on the allocated subclass.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);

        // Generous hit area; the visual glyph is smaller and centered within it, so the tracking
        // survives the jitter of a real click.
        // SAFETY: self-pins on an NSView subclass.
        let size_pins = unsafe {
            [
                objc2_app_kit::NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                    as_any(&*this),
                    objc2_app_kit::NSLayoutAttribute::Width,
                    objc2_app_kit::NSLayoutRelation::Equal,
                    None,
                    objc2_app_kit::NSLayoutAttribute::NotAnAttribute,
                    1.0,
                    18.0,
                ),
                objc2_app_kit::NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                    as_any(&*this),
                    objc2_app_kit::NSLayoutAttribute::Height,
                    objc2_app_kit::NSLayoutRelation::Equal,
                    None,
                    objc2_app_kit::NSLayoutAttribute::NotAnAttribute,
                    1.0,
                    18.0,
                ),
            ]
        };
        objc2_app_kit::NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&size_pins));

        // While the app is inactive the tracking area delivers no events, so hover and press state
        // are re-derived when activation changes.
        let weak = Weak::from_retained(&this);
        let center = NSNotificationCenter::defaultCenter();
        for name in unsafe { [NSApplicationDidBecomeActiveNotification, NSApplicationDidResignActiveNotification] } {
            let weak = weak.clone();
            let block = RcBlock::new(move |_: NonNull<NSNotification>| {
                // SAFETY: delivered on the main thread; the weak load skips a freed button.
                if let Some(button) = weak.load() {
                    button.sync_hover_state();
                }
            });
            // SAFETY: `name` is one of AppKit's notification names; the center copies the block. The
            // token is kept in the ivars so the subscription can be removed with the button.
            let token = unsafe { center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block) };
            this.ivars().activation_subscriptions.borrow_mut().push(token);
        }
        this
    }

    /// Sets the button's colors and redraws it.
    fn set_colors(&self, colors: CloseColors) {
        self.ivars().colors.set(colors);
        self.setNeedsDisplay(true);
    }

    /// Clears hover and press state when the app deactivates (no exit event would arrive while
    /// inactive) and re-evaluates hover on activation.
    fn sync_hover_state(&self) {
        let app = NSApplication::sharedApplication(self.mtm());
        if app.isActive() {
            let inside = self.mouse_is_inside();
            if self.ivars().hovered.get() != inside {
                self.ivars().hovered.set(inside);
                self.setNeedsDisplay(true);
            }
        } else {
            self.ivars().hovered.set(false);
            self.ivars().pressed.set(false);
            self.setNeedsDisplay(true);
        }
    }

    fn mouse_is_inside(&self) -> bool {
        // NSEvent::mouseLocation() is in screen coordinates; convert to window coordinates first,
        // then to this view.
        if let Some(window) = self.window() {
            let in_window = window.convertPointFromScreen(NSEvent::mouseLocation());
            let location = self.convertPoint_fromView(in_window, None);
            return location.x >= 0.0 && location.y >= 0.0 && location.x < self.bounds().size.width && location.y < self.bounds().size.height;
        }
        false
    }
}

/// A native utility-palette close button: a gray traffic light with a small cross that turns red on
/// hover and dims and grows while pressed, drawn exactly as the MultiTabbed reference draws it. The
/// click is reported through `on_click`; the button acts on the first click without activating the
/// app, and its hover state follows app activation changes.
pub struct CloseButton {
    view: Retained<CloseButtonView>,
}

impl CloseButton {
    /// A close button on the main thread, calling `on_click` when clicked inside. `None` off the
    /// main thread, where no AppKit view may be created.
    pub fn new(on_click: impl Fn() + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        Some(Self { view: CloseButtonView::new(mtm, Box::new(on_click)) })
    }

    /// The button as a view, to add to a header row.
    pub fn view(&self) -> &NSView {
        self.view.as_super()
    }

    /// Shows or hides the button.
    pub fn set_hidden(&self, hidden: bool) {
        self.view.setHidden(hidden);
    }

    /// Sets the button's colors, for an application whose color theme changes.
    pub fn set_colors(&self, colors: CloseColors) {
        self.view.set_colors(colors);
    }
}

/// The ivars of the chevron button view.
struct ChevronButtonIvars {
    collapsed: Cell<bool>,
    hover_tracking_area: Cell<Option<Retained<objc2_app_kit::NSTrackingArea>>>,
    on_click: RefCell<Option<Box<dyn Fn()>>>,
}

define_class!(
    // SAFETY: NSView's subclassing requirements are met by the overrides below, which match the
    // AppKit signatures; the class implements no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = ChevronButtonIvars]
    #[name = "CraftUtilityChevronButton"]
    struct ChevronButtonView;

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for ChevronButtonView {}

    impl ChevronButtonView {
        /// The reference's chevron is an `NSButton`, whose bounds are flipped; a plain `NSView` is
        /// not, and without this the glyph path below — copied verbatim — draws mirrored (pointing
        /// up instead of down). Flipped, the vertex at the larger y is the glyph's lowest point.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// The chevron acts on the first click, without activating the app.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        unsafe fn draw_rect(&self, _dirty_rect: NSRect) {
            NSColor::secondaryLabelColor().setStroke();
            let bounds = self.bounds();
            let (mid_x, mid_y) = (bounds.mid().x, bounds.mid().y);

            // The angle glyph: > when collapsed, v when expanded. This view is flipped (see
            // is_flipped) — bounds y grows downward — so the vertex at the larger y is the glyph's
            // lowest point: the chevron points down (v).
            let path = NSBezierPath::new();
            path.setLineWidth(2.0);
            path.setLineCapStyle(NSLineCapStyle::Round);
            path.setLineJoinStyle(NSLineJoinStyle::Round);
            let reach: f64 = 4.0;
            if self.ivars().collapsed.get() {
                path.moveToPoint(NSPoint::new(mid_x - reach / 1.6, mid_y - reach));
                path.lineToPoint(NSPoint::new(mid_x + reach / 1.6, mid_y));
                path.lineToPoint(NSPoint::new(mid_x - reach / 1.6, mid_y + reach));
            } else {
                path.moveToPoint(NSPoint::new(mid_x - reach, mid_y - reach / 1.6));
                path.lineToPoint(NSPoint::new(mid_x, mid_y + reach / 1.6));
                path.lineToPoint(NSPoint::new(mid_x + reach, mid_y - reach / 1.6));
            }
            path.stroke();
        }

        #[unsafe(method(updateTrackingAreas))]
        fn update_tracking_areas(&self) {
            // SAFETY: super's implementation has no additional requirements.
            let _: () = unsafe { msg_send![super(self), updateTrackingAreas] };
            if let Some(area) = self.ivars().hover_tracking_area.take() {
                self.removeTrackingArea(&area);
            }
            // SAFETY: owner is this view; options match the API.
            let area = unsafe {
                objc2_app_kit::NSTrackingArea::initWithRect_options_owner_userInfo(
                    objc2_app_kit::NSTrackingArea::alloc(),
                    NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                    objc2_app_kit::NSTrackingAreaOptions::MouseEnteredAndExited
                        | objc2_app_kit::NSTrackingAreaOptions::ActiveInActiveApp
                        | objc2_app_kit::NSTrackingAreaOptions::InVisibleRect,
                    Some(self),
                    None,
                )
            };
            self.addTrackingArea(&area);
            self.ivars().hover_tracking_area.set(Some(area));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            let location = self.convertPoint_fromView(event.locationInWindow(), None);
            let inside = location.x >= 0.0 && location.y >= 0.0 && location.x < self.bounds().size.width && location.y < self.bounds().size.height;
            if inside
                && let Some(on_click) = self.ivars().on_click.borrow().as_ref()
            {
                on_click();
            }
        }
    }
);

impl ChevronButtonView {
    fn new(mtm: MainThreadMarker, on_click: Box<dyn Fn()>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(ChevronButtonIvars {
            collapsed: Cell::new(false),
            hover_tracking_area: Cell::new(None),
            on_click: RefCell::new(Some(on_click)),
        });
        // SAFETY: superclass init matches, called once on the allocated subclass.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);

        // Same generous hit area as the close button.
        // SAFETY: self-pins on an NSView subclass.
        let size_pins = unsafe {
            [
                objc2_app_kit::NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                    as_any(&*this),
                    objc2_app_kit::NSLayoutAttribute::Width,
                    objc2_app_kit::NSLayoutRelation::Equal,
                    None,
                    objc2_app_kit::NSLayoutAttribute::NotAnAttribute,
                    1.0,
                    18.0,
                ),
                objc2_app_kit::NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                    as_any(&*this),
                    objc2_app_kit::NSLayoutAttribute::Height,
                    objc2_app_kit::NSLayoutRelation::Equal,
                    None,
                    objc2_app_kit::NSLayoutAttribute::NotAnAttribute,
                    1.0,
                    18.0,
                ),
            ]
        };
        objc2_app_kit::NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&size_pins));
        this
    }

    fn set_collapsed(&self, collapsed: bool) {
        self.ivars().collapsed.set(collapsed);
        self.setNeedsDisplay(true);
    }
}

/// A native utility-palette collapse chevron: a stroked angle in `secondaryLabelColor` that points
/// down while the palette is shown and right while it is collapsed to the header, drawn exactly as
/// the MultiTabbed reference draws it. Shown only while the palette is docked in a column; the click
/// is reported through `on_click`.
pub struct ChevronButton {
    view: Retained<ChevronButtonView>,
}

impl ChevronButton {
    /// A chevron button on the main thread, calling `on_click` when clicked inside. `None` off the
    /// main thread.
    pub fn new(on_click: impl Fn() + 'static) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        Some(Self { view: ChevronButtonView::new(mtm, Box::new(on_click)) })
    }

    /// The button as a view, to add to a header row.
    pub fn view(&self) -> &NSView {
        self.view.as_super()
    }

    /// Sets the glyph: down while shown, right while collapsed.
    pub fn set_collapsed(&self, collapsed: bool) {
        self.view.set_collapsed(collapsed);
    }

    /// Shows or hides the button.
    pub fn set_hidden(&self, hidden: bool) {
        self.view.setHidden(hidden);
    }
}

/// Where a palette header sits, which decides which of its neighbors the title follows and whether
/// the collapse chevron shows: the chevron exists only in a column, as the reference's
/// `set_docked_layout` rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderLayout {
    /// A floating palette: the title sits right after the close button, no chevron.
    Floating,
    /// Docked in a column: the chevron shows and the title slides right of it.
    Column,
    /// Docked in a row: no chevron (a row has no collapse), the title after the close button.
    Row,
}

/// A pin of `view`'s `attribute` to `other`'s `to_attribute`, offset by `constant`; `None` pins to
/// no second item.
///
/// # Safety
///
/// AppKit requires both views to share a hierarchy; the caller guarantees it.
unsafe fn pin(
    view: &AnyObject,
    attribute: NSLayoutAttribute,
    other: Option<&AnyObject>,
    to_attribute: NSLayoutAttribute,
    constant: f64,
) -> Retained<NSLayoutConstraint> {
    unsafe {
        NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
            view,
            attribute,
            NSLayoutRelation::Equal,
            other,
            to_attribute,
            1.0,
            constant,
        )
    }
}

/// Activates `pins` together.
fn activate(pins: &[Retained<NSLayoutConstraint>]) {
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(pins));
}

/// The ivars of the header row view.
struct UtilityHeaderIvars {
    title_label: Retained<NSTextField>,
    close_button: Retained<CloseButtonView>,
    chevron_button: Retained<ChevronButtonView>,
    title_leading_after_close: RefCell<Option<Retained<NSLayoutConstraint>>>,
    title_leading_after_chevron: RefCell<Option<Retained<NSLayoutConstraint>>>,
    on_press: RefCell<Option<Box<dyn Fn()>>>,
    press_armed: Cell<bool>,
}

define_class!(
    // SAFETY: NSView's subclassing requirements are met by the overrides below, which match the
    // AppKit signatures; the class implements no `Drop`.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = UtilityHeaderIvars]
    #[name = "CraftUtilityHeader"]
    struct UtilityHeaderView;

    // SAFETY: NSObjectProtocol has no additional requirements.
    unsafe impl NSObjectProtocol for UtilityHeaderView {}

    impl UtilityHeaderView {
        /// The header lays out from its top down, as the reference's panel view does.
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        /// A press on the header row starts the palette's drag session. The buttons are subviews
        /// and hit-test themselves, so this fires only for presses on the row itself.
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            if let Some(on_press) = self.ivars().on_press.borrow().as_ref() {
                on_press();
            }
        }

        /// A drag that started on a docked header continues on the row of the float that appears
        /// under the cursor: while the row is armed and the left button is held, the first drag
        /// event disarms and fires the same `on_press` as `mouseDown`. When not armed, the row
        /// behaves exactly as before.
        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            if self.ivars().press_armed.get() && left_mouse_down() {
                self.ivars().press_armed.set(false);
                if let Some(on_press) = self.ivars().on_press.borrow().as_ref() {
                    on_press();
                }
            } else {
                // SAFETY: super's implementation has no additional requirements.
                let _: () = unsafe { msg_send![super(self), mouseDragged: event] };
            }
        }
    }
);

impl UtilityHeaderView {
    /// A header row titled `title` with its close and chevron buttons; a press on the row calls
    /// `on_press`, which starts the drag session. The row pins its own height
    /// ([`UtilityHeader::HEIGHT`]); the host pins its top, leading and trailing edges.
    fn new(
        mtm: MainThreadMarker,
        title: &str,
        on_close: Box<dyn Fn()>,
        on_chevron: Box<dyn Fn()>,
        on_press: Box<dyn Fn()>,
    ) -> Retained<Self> {
        let title_label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        // SAFETY: AppKit's exported constant, read on the main thread.
        let font = NSFont::systemFontOfSize_weight(11.0, unsafe { NSFontWeightSemibold });
        title_label.setFont(Some(&font));
        title_label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        let this = Self::alloc(mtm).set_ivars(UtilityHeaderIvars {
            title_label,
            close_button: CloseButtonView::new(mtm, on_close),
            chevron_button: ChevronButtonView::new(mtm, on_chevron),
            title_leading_after_close: RefCell::new(None),
            title_leading_after_chevron: RefCell::new(None),
            on_press: RefCell::new(Some(on_press)),
            press_armed: Cell::new(false),
        });
        // SAFETY: superclass init matches, called once on the allocated subclass.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        this.setTranslatesAutoresizingMaskIntoConstraints(false);
        let ivars = this.ivars();
        ivars.title_label.setTranslatesAutoresizingMaskIntoConstraints(false);
        this.addSubview(ivars.title_label.as_super());
        this.addSubview(ivars.close_button.as_super());
        this.addSubview(ivars.chevron_button.as_super());
        // SAFETY: pins among this view and its subviews only.
        unsafe {
            let panel = as_any(&*this);
            let close = as_any(&*ivars.close_button);
            let chevron = as_any(&*ivars.chevron_button);
            let title = as_any(&*ivars.title_label);
            let pins = [
                pin(panel, NSLayoutAttribute::Height, None, NSLayoutAttribute::NotAnAttribute, UtilityHeader::HEIGHT),
                pin(close, NSLayoutAttribute::Leading, Some(panel), NSLayoutAttribute::Leading, 8.0),
                pin(close, NSLayoutAttribute::CenterY, Some(title), NSLayoutAttribute::CenterY, 0.0),
                pin(chevron, NSLayoutAttribute::Leading, Some(close), NSLayoutAttribute::Trailing, 6.0),
                pin(chevron, NSLayoutAttribute::CenterY, Some(title), NSLayoutAttribute::CenterY, 0.0),
                pin(title, NSLayoutAttribute::Top, Some(panel), NSLayoutAttribute::Top, 8.0),
            ];
            activate(&pins);
            // While floating the title sits right after the close button; while column-docked it
            // slides right of the chevron. Only one of the two leading pins is active at a time,
            // so a layout change never pins the title to two places at once.
            let after_close = pin(title, NSLayoutAttribute::Leading, Some(close), NSLayoutAttribute::Trailing, 8.0);
            let after_chevron = pin(title, NSLayoutAttribute::Leading, Some(chevron), NSLayoutAttribute::Trailing, 6.0);
            activate(std::slice::from_ref(&after_close));
            *ivars.title_leading_after_close.borrow_mut() = Some(after_close);
            *ivars.title_leading_after_chevron.borrow_mut() = Some(after_chevron);
        }
        // A new row starts in the floating layout: the chevron hidden, the title after the close
        // button. A docked host moves it to its own layout explicitly; without this the chevron
        // would show under the title until the first layout call.
        this.set_layout(HeaderLayout::Floating);
        this
    }

    /// Applies `layout`: the chevron shows only in a column, and the title's leading pin moves to
    /// whichever neighbor is in play, the outgoing pin deactivating first.
    fn set_layout(&self, layout: HeaderLayout) {
        let ivars = self.ivars();
        ivars.chevron_button.setHidden(layout != HeaderLayout::Column);
        let (outgoing, incoming) = if layout == HeaderLayout::Column {
            (&ivars.title_leading_after_close, &ivars.title_leading_after_chevron)
        } else {
            (&ivars.title_leading_after_chevron, &ivars.title_leading_after_close)
        };
        if let Some(pin) = outgoing.borrow().as_ref() {
            pin.setActive(false);
        }
        if let Some(pin) = incoming.borrow().as_ref() {
            pin.setActive(true);
        }
    }

    /// Arms the press: the next drag event while the left button is held fires `on_press`, so a
    /// drag that started on a docked header continues on the row of the float that appears under
    /// the cursor.
    fn arm_press(&self) {
        self.ivars().press_armed.set(true);
    }
}

/// A native utility-palette header row, ported from the MultiTabbed reference's panel header: one
/// 30pt row with the close button at the leading edge, the collapse chevron after it (column-docked
/// only) and the title label, in the reference's font, color and pins. A press on the row itself
/// calls `on_press`, where the host starts the drag session; the row draws no background of its
/// own, so the palette surface behind it shows through. macOS only.
pub struct UtilityHeader {
    view: Retained<UtilityHeaderView>,
}

impl UtilityHeader {
    /// The height of the header row, as the reference's `HEADER_HEIGHT`.
    pub const HEIGHT: f64 = 30.0;

    /// A header row on the main thread. `on_close` and `on_chevron` fire from the buttons,
    /// `on_press` from a press on the row itself. `None` off the main thread, where no AppKit view
    /// may be created.
    pub fn new(
        title: &str,
        on_close: impl Fn() + 'static,
        on_chevron: impl Fn() + 'static,
        on_press: impl Fn() + 'static,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        Some(Self { view: UtilityHeaderView::new(mtm, title, Box::new(on_close), Box::new(on_chevron), Box::new(on_press)) })
    }

    /// The header as a view, to pin into the palette window's top band.
    pub fn view(&self) -> &NSView {
        self.view.as_super()
    }

    /// Applies where the palette sits, moving the title and showing or hiding the chevron.
    pub fn set_layout(&self, layout: HeaderLayout) {
        self.view.set_layout(layout);
    }

    /// Arms the press: the next drag event on the row while the left button is held fires
    /// `on_press`, so a drag that started on a docked header continues on the row of the float
    /// that appears under the cursor.
    pub fn arm_press(&self) {
        self.view.arm_press();
    }

    /// Sets the chevron glyph: down while shown, right while collapsed.
    pub fn set_collapsed(&self, collapsed: bool) {
        self.view.ivars().chevron_button.set_collapsed(collapsed);
    }

    /// Replaces the title text.
    pub fn set_title(&self, title: &str) {
        self.view.ivars().title_label.setStringValue(&NSString::from_str(title));
    }

    /// Sets the close button's colors, for an application whose color theme changes. The chevron
    /// and the title keep their system colors, which follow the appearance on their own.
    pub fn set_colors(&self, colors: CloseColors) {
        self.view.ivars().close_button.set_colors(colors);
    }
}
