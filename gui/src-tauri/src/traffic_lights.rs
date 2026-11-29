//! The macOS window buttons, centred on the app's header. Tauri's `trafficLightPosition`
//! is undone by later layout passes (wry #1747), so this re-places them after each one.

/// Half the 54px header in `App.tsx`, which is what the buttons centre on.
#[cfg(target_os = "macos")]
const HEADER_MIDLINE: f64 = 27.0;
#[cfg(target_os = "macos")]
const LEFT_INSET: f64 = 20.0;

#[cfg(target_os = "macos")]
pub fn place<R: tauri::Runtime>(window: &tauri::Window<R>) {
    use objc2_app_kit::{NSWindow, NSWindowButton};
    use objc2_foundation::{MainThreadMarker, NSPoint};

    // Window events and `setup` both arrive on the main thread; AppKit allows no other.
    if MainThreadMarker::new().is_none() {
        return;
    }
    let Ok(ptr) = window.ns_window() else { return };
    // SAFETY: tauri's live NSWindow for this window, used on the main thread within this call.
    let Some(ns_window) = (unsafe { ptr.cast::<NSWindow>().as_ref() }) else {
        return;
    };

    let kinds = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ];
    let [Some(close), Some(mini), Some(zoom)] = kinds.map(|k| ns_window.standardWindowButton(k))
    else {
        return;
    };
    // SAFETY: plain view-hierarchy reads on the main thread.
    let Some(titlebar) = (unsafe { close.superview() }) else {
        return;
    };
    let Some(container) = (unsafe { titlebar.superview() }) else {
        return;
    };

    // As tall as the header, so a button centred on its midline is not clipped.
    let height = 2.0 * HEADER_MIDLINE;
    let mut frame = container.frame();
    frame.size.height = height;
    frame.origin.y = ns_window.frame().size.height - height;
    container.setFrame(frame);
    let mut bar = titlebar.frame();
    bar.origin.y = 0.0;
    bar.size.height = height;
    titlebar.setFrame(bar);

    // The midline is the same distance from either edge, so this holds whether the view is flipped or not.
    let spacing = mini.frame().origin.x - close.frame().origin.x;
    for (button, nth) in [close, mini, zoom].iter().zip([0.0, 1.0, 2.0]) {
        let y = HEADER_MIDLINE - button.frame().size.height / 2.0;
        button.setFrameOrigin(NSPoint::new(LEFT_INSET + nth * spacing, y));
    }
}

// `ns_window` exists only on macOS, so callers hand over the window and never name it.
#[cfg(not(target_os = "macos"))]
pub const fn place<R: tauri::Runtime>(_window: &tauri::Window<R>) {}
