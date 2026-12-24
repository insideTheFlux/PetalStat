//! The main screen. AppKit measures in points and from the bottom; the app wants pixels from the top, as winit gives
//! them.

use crate::error::{Error, Result};
use crate::geometry::Rect;
use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::NSRect;

/// The screen with the menu bar.
pub(super) fn whole() -> Result<Rect> {
    let (frame, _, scale) = main_screen()?;
    Ok(pixels(frame, frame, scale))
}

/// The same without the menu bar and the Dock.
pub(super) fn work_area() -> Result<Rect> {
    let (frame, visible, scale) = main_screen()?;
    Ok(pixels(visible, frame, scale))
}

fn main_screen() -> Result<(NSRect, NSRect, f64)> {
    let main = MainThreadMarker::new()
        .ok_or_else(|| Error::Sensor("the screen can only be asked for on the main thread".into()))?;
    // The first screen is the one with the menu bar; `mainScreen` is the one with the active window.
    let screen = NSScreen::screens(main)
        .firstObject()
        .ok_or_else(|| Error::Sensor("no screen".into()))?;
    Ok((screen.frame(), screen.visibleFrame(), screen.backingScaleFactor()))
}

/// `area` of the screen that takes up `frame`, both in points from the bottom left.
fn pixels(area: NSRect, frame: NSRect, scale: f64) -> Rect {
    let top = (frame.origin.y + frame.size.height) - (area.origin.y + area.size.height);
    let px = |points: f64| (points * scale).round() as i32;
    Rect {
        x: px(area.origin.x),
        y: px(top),
        width: px(area.size.width),
        height: px(area.size.height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::{NSPoint, NSSize};

    fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
    }

    #[test]
    fn points_from_the_bottom_become_pixels_from_the_top() {
        // A MacBook: 1512 x 982 points at 2 pixels each, a menu bar of 38 points, a Dock of 80 at the bottom.
        let frame = rect(0.0, 0.0, 1512.0, 982.0);
        let visible = rect(0.0, 80.0, 1512.0, 864.0);
        let whole = Rect {
            x: 0,
            y: 0,
            width: 3024,
            height: 1964,
        };
        assert_eq!(pixels(frame, frame, 2.0), whole);
        let work = Rect {
            x: 0,
            y: 76,
            width: 3024,
            height: 1728,
        };
        assert_eq!(pixels(visible, frame, 2.0), work);
    }

    #[test]
    fn away_from_the_main_thread_the_screen_is_an_error_not_a_crash() {
        // Tests run on threads of their own.
        assert!(whole().is_err() && work_area().is_err());
    }
}
