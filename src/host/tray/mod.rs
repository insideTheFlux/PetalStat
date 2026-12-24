//! The tray icon, ported from `initializeDesktopControls()` in `reference/DesktopControls.pde`: a small flower
//! icon with a menu (Show, Show Overlay, Theme, Preferences, Minimize to tray, Quit) that wakes the window when
//! clicked. The `tray-icon` crate delivers menu and click events on its own thread; they are forwarded to the window's
//! event loop as [`UserEvent`]s.

use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::event_loop::EventLoopProxy;

/// What the tray asks the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UserEvent {
    /// Show and focus the window (tray click, "Show PetalStat", or a second launch).
    Show,
    /// Swap the window for the overlay, as "Show Overlay" in the original's tray: the overlay starts as its own
    /// process and the window waits in the tray. Showing the window again closes that overlay.
    ShowOverlay,
    /// Switch to the theme with this id and show the window.
    Theme(String),
    /// Show the window with the preferences page open.
    Preferences,
    /// Hide the window to the tray.
    Minimize,
    /// Close the app.
    Quit,
}

/// The menu item ids the tray uses.
const SHOW: &str = "show";
const OVERLAY: &str = "overlay";
const PREFERENCES: &str = "preferences";
const MINIMIZE: &str = "minimize";
const QUIT: &str = "quit";
const THEME_PREFIX: &str = "theme:";

/// What a menu item id stands for.
pub(super) fn event_for_id(id: &str) -> Option<UserEvent> {
    match id {
        SHOW => Some(UserEvent::Show),
        OVERLAY => Some(UserEvent::ShowOverlay),
        PREFERENCES => Some(UserEvent::Preferences),
        MINIMIZE => Some(UserEvent::Minimize),
        QUIT => Some(UserEvent::Quit),
        _ => id
            .strip_prefix(THEME_PREFIX)
            .filter(|theme| !theme.is_empty())
            .map(|theme| UserEvent::Theme(theme.to_string())),
    }
}

/// The tray icon. Dropping it removes the icon from the tray.
pub(super) struct Tray {
    _icon: TrayIcon,
}

impl Tray {
    /// Creates the icon and its menu; clicks and menu choices are sent to `proxy`. `themes` are `(id, name)`.
    /// Must be called on the thread that runs the event loop, once it is running.
    pub(super) fn new(
        themes: &[(&'static str, &'static str)],
        proxy: &EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        let failed = |what: &str, e: &dyn std::fmt::Display| format!("tray {what}: {e}");
        let menu = Menu::new();
        let item = |id: &str, text: &str| MenuItem::with_id(id, text, true, None);
        let theme_menu = Submenu::new("Theme", true);
        for (id, name) in themes {
            theme_menu
                .append(&item(&format!("{THEME_PREFIX}{id}"), name))
                .map_err(|e| failed("menu", &e))?;
        }
        menu.append(&item(SHOW, &format!("Show {}", crate::APP_NAME)))
            .map_err(|e| failed("menu", &e))?;
        menu.append(&item(OVERLAY, "Show Overlay"))
            .map_err(|e| failed("menu", &e))?;
        menu.append(&theme_menu).map_err(|e| failed("menu", &e))?;
        menu.append(&item(PREFERENCES, "Preferences..."))
            .map_err(|e| failed("menu", &e))?;
        menu.append(&item(MINIMIZE, "Minimize to tray"))
            .map_err(|e| failed("menu", &e))?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| failed("menu", &e))?;
        menu.append(&item(QUIT, "Quit")).map_err(|e| failed("menu", &e))?;

        let size = 32; // Windows scales it to the tray size
        let icon =
            Icon::from_rgba(crate::icon::flower_rgba(size), size, size).map_err(|e| failed("icon", &e))?;
        let to_window = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            if let Some(event) = event_for_id(&e.id().0) {
                let _ = to_window.send_event(event);
            }
        }));
        let to_window = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| match e {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } => {
                let _ = to_window.send_event(UserEvent::Show);
            }
            _ => {}
        }));
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip(crate::APP_NAME)
            .with_icon(icon)
            .build()
            .map_err(|e| failed("icon", &e))?;
        Ok(Self { _icon: icon })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // No handler may outlive the window's event loop.
        MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_map_to_events() {
        assert_eq!(event_for_id("show"), Some(UserEvent::Show));
        assert_eq!(event_for_id("overlay"), Some(UserEvent::ShowOverlay));
        assert_eq!(event_for_id("preferences"), Some(UserEvent::Preferences));
        assert_eq!(event_for_id("minimize"), Some(UserEvent::Minimize));
        assert_eq!(event_for_id("quit"), Some(UserEvent::Quit));
        assert_eq!(
            event_for_id("theme:ridge"),
            Some(UserEvent::Theme("ridge".into()))
        );
        assert_eq!(event_for_id("theme:"), None);
        assert_eq!(event_for_id("unknown"), None);
        assert_eq!(event_for_id(""), None);
    }
}
