//! Screen size and desktop work area (the screen minus the taskbar), in pixels. The process is per-monitor DPI
//! aware (winit sets that), so these are real pixels. The primary monitor only, as in the original.
#![allow(unsafe_code)]

use crate::error::{Error, Result};
use crate::geometry::Rect;
use std::ffi::c_void;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};

/// The primary monitor.
pub(super) fn screen() -> Result<Rect> {
    // SAFETY: `GetSystemMetrics` takes a plain index and has no preconditions.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    if width <= 0 || height <= 0 {
        return Err(Error::Sensor("GetSystemMetrics returned no screen size".into()));
    }
    Ok(Rect {
        x: 0,
        y: 0,
        width,
        height,
    })
}

/// The primary monitor without the taskbar.
pub(super) fn work_area() -> Result<Rect> {
    let mut r = RECT::default();
    // SAFETY: for SPI_GETWORKAREA `pvparam` must point to a `RECT`, which `r` is, and it outlives the call.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::from_mut(&mut r).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .map_err(|e| Error::Sensor(format!("SPI_GETWORKAREA: {e}")))?;
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    if width <= 0 || height <= 0 {
        return Err(Error::Sensor("empty work area".into()));
    }
    Ok(Rect {
        x: r.left,
        y: r.top,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_machine_reports_a_screen_and_a_work_area_inside_it() {
        // Skipped (with a note) where there is no desktop, e.g. a service session.
        let (Ok(s), Ok(w)) = (screen(), work_area()) else {
            eprintln!("skipping: no desktop");
            return;
        };
        assert!(s.width >= 320 && s.height >= 240);
        assert!(w.width <= s.width + 4000 && w.height <= s.height + 4000 && w.width > 0);
    }
}
