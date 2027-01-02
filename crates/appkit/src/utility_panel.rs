//! The native utility-palette header buttons, ported verbatim from the MultiTabbed reference
//! (`UtilityCloseButton` and `UtilityChevronButton` in its `utility.rs`): a gray traffic light with a
//! small cross that turns red on hover and dims and grows while pressed, and the docked-only collapse
//! chevron. macOS only; the crate is empty elsewhere, so platforms without AppKit keep their own
//! platform-neutral rendering.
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
    NSLineCapStyle, NSLineJoinStyle, NSView,
};
use objc2_foundation::{NSArray, NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize};

/// The same object reference with its pointee type erased, as the reference's `as_any` helper does.
///
/// # Safety
///
/// `AnyObject` has the same layout as any object reference; the pointee type is erased, not converted.
unsafe fn as_any<T: objc2::Message + ?Sized>(obj: &T) -> &AnyObject {
    unsafe { &*(std::ptr::from_ref(obj) as *const AnyObject) }
}

/// The ivars of the close button view.
struct CloseButtonIvars {
    hovered: Cell<bool>,
    pressed: Cell<bool>,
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
            // Sizes and colors sampled from the native traffic lights, kept verbatim from the
            // reference: 14 pt dot, red (234, 136, 126), dark red (173, 12, 9) symbol; idle lights
            // are gray (214, 214, 217).
            let bounds = self.bounds();
            let (mid_x, mid_y) = (bounds.mid().x, bounds.mid().y);
            let is_red = self.ivars().hovered.get() || self.ivars().pressed.get();

            let circle = NSRect::new(NSPoint::new(mid_x - 7.0, mid_y - 7.0), NSSize::new(14.0, 14.0));
            if self.ivars().pressed.get() {
                // The pressed light is slightly larger and dimmer, like the native buttons.
                let pressed =
                    NSRect::new(NSPoint::new(circle.min().x - 1.0, circle.min().y - 1.0), NSSize::new(circle.size.width + 2.0, circle.size.height + 2.0));
                let color = NSColor::colorWithCalibratedRed_green_blue_alpha(
                    if is_red { 208.0 / 255.0 } else { 190.0 / 255.0 },
                    if is_red { 120.0 / 255.0 } else { 190.0 / 255.0 },
                    if is_red { 111.0 / 255.0 } else { 192.0 / 255.0 },
                    1.0,
                );
                color.setFill();
                NSBezierPath::bezierPathWithOvalInRect(pressed).fill();
            } else {
                let color = NSColor::colorWithCalibratedRed_green_blue_alpha(
                    if is_red { 234.0 / 255.0 } else { 214.0 / 255.0 },
                    if is_red { 136.0 / 255.0 } else { 214.0 / 255.0 },
                    if is_red { 126.0 / 255.0 } else { 217.0 / 255.0 },
                    1.0,
                );
                color.setFill();
                NSBezierPath::bezierPathWithOvalInRect(circle).fill();
            }

            // The cross: slightly smaller than the circle, dark red on hover, gray otherwise. The
            // stroke thickness matches the native glyph.
            let reach: f64 = 3.0;
            let path = NSBezierPath::new();
            path.setLineWidth(1.6);
            path.setLineCapStyle(NSLineCapStyle::Round);
            if is_red {
                NSColor::colorWithCalibratedRed_green_blue_alpha(173.0 / 255.0, 12.0 / 255.0, 9.0 / 255.0, 1.0).setStroke();
            } else {
                NSColor::colorWithCalibratedWhite_alpha(0.45, 0.75).setStroke();
            }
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

            // The angle glyph: > when collapsed, v when expanded. The header that hosts this view is
            // flipped, as the reference's panel is — bounds y grows downward — so the vertex at the
            // larger y is the glyph's lowest point: the chevron points down (v).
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
