//! The tray icon, ported from `initializeDesktopControls()` in `reference/DesktopControls.pde`: a small flower
//! icon with a menu (Show, Show Overlay, Theme, Preferences, Minimize to tray, Quit) that wakes the window when
//! clicked. What the user chooses reaches the window's event loop as a [`UserEvent`].
//!
//! The menu is described here once. How the icon gets into the tray differs: [`native`] for Windows' notification area
//! and macOS' menu bar, [`sni`] for the Linux desktops.

#[cfg(any(windows, target_os = "macos"))]
mod native;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod none;
#[cfg(target_os = "linux")]
mod sni;

#[cfg(any(windows, target_os = "macos"))]
pub(super) use native::Tray;
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(super) use none::Tray;
#[cfg(target_os = "linux")]
pub(super) use sni::Tray;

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
fn event_for_id(id: &str) -> Option<UserEvent> {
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

/// A line of the menu that can be chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    id: String,
    label: String,
}

/// One line of the menu.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Entry {
    Item(Item),
    Submenu(&'static str, Vec<Item>),
    Separator,
}

/// The menu from top to bottom. `themes` are `(id, name)`.
fn entries(themes: &[(&'static str, &'static str)]) -> Vec<Entry> {
    let item = |id: &str, label: &str| {
        Entry::Item(Item {
            id: id.to_string(),
            label: label.to_string(),
        })
    };
    let themes = themes.iter().map(|(id, name)| Item {
        id: format!("{THEME_PREFIX}{id}"),
        label: (*name).to_string(),
    });
    vec![
        item(SHOW, &format!("Show {}", crate::APP_NAME)),
        item(OVERLAY, "Show Overlay"),
        Entry::Submenu("Theme", themes.collect()),
        item(PREFERENCES, "Preferences..."),
        item(MINIMIZE, "Minimize to tray"),
        Entry::Separator,
        item(QUIT, "Quit"),
    ]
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

    #[test]
    fn every_line_of_the_menu_does_something() {
        let entries = entries(&[("bloom", "Bloom"), ("ridge", "Ridge")]);
        let mut labels = Vec::new();
        for entry in &entries {
            let items = match entry {
                Entry::Item(item) => std::slice::from_ref(item),
                Entry::Submenu(label, items) => {
                    labels.push(*label);
                    items
                }
                Entry::Separator => &[],
            };
            for item in items {
                assert!(event_for_id(&item.id).is_some(), "{item:?}");
                labels.push(&item.label);
            }
        }
        assert_eq!(
            labels,
            [
                "Show PetalStat",
                "Show Overlay",
                "Theme",
                "Bloom",
                "Ridge",
                "Preferences...",
                "Minimize to tray",
                "Quit"
            ]
        );
    }
}
