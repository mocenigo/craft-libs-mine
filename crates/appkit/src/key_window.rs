//! The app's key window as a window handle, for a sheet whose caller has none of its own.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSView};
use raw_window_handle::{AppKitWindowHandle, DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle, WindowHandle};

/// The content view of the app's key window, else of its main window: the window the user acts in.
#[derive(Debug)]
pub struct KeyWindow(Retained<NSView>);

impl KeyWindow {
    /// The key (else main) window, when the app has one and this is the main thread.
    pub fn find() -> Option<Self> {
        let app = NSApplication::sharedApplication(MainThreadMarker::new()?);
        let window = app.keyWindow().or_else(|| app.mainWindow())?;
        window.contentView().map(Self)
    }
}

impl HasWindowHandle for KeyWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = NonNull::from(&*self.0).cast::<c_void>();
        // SAFETY: `self` retains the view, so it outlives the borrowed handle.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))) })
    }
}

impl HasDisplayHandle for KeyWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::appkit())
    }
}
