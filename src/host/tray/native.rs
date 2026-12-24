//! The tray of Windows and the menu bar of macOS, through the `tray-icon` crate. It delivers menu and click events on
//! a thread of its own.

use super::{Entry, Item, UserEvent, entries, event_for_id};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::event_loop::EventLoopProxy;

/// Windows scales the icon to the tray's size. The menu bar shows it 18 points high, which is 36 pixels on a Retina
/// screen.
const ICON_SIZE: u32 = if cfg!(target_os = "macos") { 36 } else { 32 };
/// On macOS a click on a menu bar icon opens its menu; anywhere else it brings the window back.
const MENU_ON_LEFT_CLICK: bool = cfg!(target_os = "macos");

/// The tray icon. Dropping it removes the icon from the tray.
pub(in super::super) struct Tray {
    _icon: TrayIcon,
}

impl Tray {
    /// Creates the icon and its menu; clicks and menu choices are sent to `proxy`. `themes` are `(id, name)`.
    /// Must be called on the thread that runs the event loop, once it is running.
    pub(in super::super) fn new(
        themes: &[(&'static str, &'static str)],
        proxy: &EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        let menu = menu(themes).map_err(|e| format!("tray menu: {e}"))?;
        let icon = Icon::from_rgba(crate::icon::flower_rgba(ICON_SIZE), ICON_SIZE, ICON_SIZE)
            .map_err(|e| format!("tray icon: {e}"))?;
        let to_window = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            if let Some(event) = event_for_id(&e.id().0) {
                let _ = to_window.send_event(event);
            }
        }));
        let to_window = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if !MENU_ON_LEFT_CLICK && is_left_click(&e) {
                let _ = to_window.send_event(UserEvent::Show);
            }
        }));
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(MENU_ON_LEFT_CLICK)
            .with_tooltip(crate::APP_NAME)
            .with_icon(icon)
            .build()
            .map_err(|e| format!("tray icon: {e}"))?;
        Ok(Self { _icon: icon })
    }

    /// Whether the user can see the icon, so that the window may be hidden.
    pub(in super::super) fn is_ready(&self) -> bool {
        true
    }
}

fn menu(themes: &[(&'static str, &'static str)]) -> Result<Menu, tray_icon::menu::Error> {
    let item = |item: &Item| MenuItem::with_id(item.id.as_str(), &item.label, true, None);
    let menu = Menu::new();
    for entry in entries(themes) {
        match entry {
            Entry::Item(line) => menu.append(&item(&line))?,
            Entry::Submenu(label, lines) => {
                let submenu = Submenu::new(label, true);
                for line in &lines {
                    submenu.append(&item(line))?;
                }
                menu.append(&submenu)?;
            }
            Entry::Separator => menu.append(&PredefinedMenuItem::separator())?,
        }
    }
    Ok(menu)
}

fn is_left_click(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } | TrayIconEvent::DoubleClick {
            button: MouseButton::Left,
            ..
        }
    )
}

impl Drop for Tray {
    fn drop(&mut self) {
        // No handler may outlive the window's event loop.
        MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
        TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
    }
}
