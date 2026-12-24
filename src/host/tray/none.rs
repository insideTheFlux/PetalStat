//! For systems without a tray module of their own.

use super::UserEvent;
use winit::event_loop::EventLoopProxy;

pub(in super::super) struct Tray;

impl Tray {
    pub(in super::super) fn new(
        themes: &[(&'static str, &'static str)],
        _proxy: &EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        Err(format!("no tray on this system for {} themes", themes.len()))
    }

    pub(in super::super) fn is_ready(&self) -> bool {
        false
    }
}
