//! The tray of the Linux desktops: a StatusNotifierItem, which KDE, Xfce, Cinnamon, Ubuntu's GNOME and others show.
//! A plain GNOME needs the "AppIndicator and KStatusNotifierItem Support" extension for it.
//!
//! The desktop's side of it comes and goes, for example when GNOME locks the screen, and at login it may start after
//! this app. The icon waits and returns with it; [`Tray::is_ready`] tells whether it can be seen now.

use super::{Entry, Item, UserEvent, entries, event_for_id};
use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use winit::event_loop::EventLoopProxy;

/// The desktops take the size that fits their panel best.
const ICON_SIZES: [u32; 5] = [16, 22, 32, 48, 64];

/// Whether the icon can be seen.
#[derive(Debug, Default)]
struct Presence {
    /// The icon was handed to the desktop.
    offered: AtomicBool,
    /// The desktop has nothing that shows it, at the moment. `ksni` reports this and the end of it, but not that all
    /// was well from the start.
    alone: AtomicBool,
}

impl Presence {
    fn is_ready(&self) -> bool {
        self.offered.load(Ordering::Acquire) && !self.alone.load(Ordering::Acquire)
    }
}

/// The tray icon. Dropping it removes the icon from the tray.
pub(in super::super) struct Tray {
    presence: Arc<Presence>,
    /// The icon's thread ends when this is dropped.
    _running: Sender<()>,
}

impl Tray {
    /// Creates the icon and its menu; clicks and menu choices are sent to `proxy`. `themes` are `(id, name)`.
    /// The desktop is asked on a thread of its own, so a slow answer does not hold up the window.
    pub(in super::super) fn new(
        themes: &[(&'static str, &'static str)],
        proxy: &EventLoopProxy<UserEvent>,
    ) -> Result<Self, String> {
        let to_window = proxy.clone();
        Self::start(themes, move |event| {
            let _ = to_window.send_event(event);
        })
    }

    fn start(
        themes: &[(&'static str, &'static str)],
        send: impl Fn(UserEvent) + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let presence = Arc::new(Presence::default());
        let flower = Flower {
            entries: entries(themes),
            send: Arc::new(send),
            presence: Arc::clone(&presence),
        };
        let (running, until_dropped) = channel::<()>();
        std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || {
                let presence = Arc::clone(&flower.presence);
                match flower.assume_sni_available(true).spawn() {
                    Ok(icon) => {
                        presence.offered.store(true, Ordering::Release);
                        // Nothing is ever sent; this returns when the other end is gone.
                        let _ = until_dropped.recv();
                        presence.offered.store(false, Ordering::Release);
                        icon.shutdown().wait();
                    }
                    Err(e) => eprintln!("petalstat: tray: {e}"),
                }
            })
            .map_err(|e| format!("tray thread: {e}"))?;
        Ok(Self {
            presence,
            _running: running,
        })
    }

    /// Whether the user can see the icon, so that the window may be hidden.
    pub(in super::super) fn is_ready(&self) -> bool {
        self.presence.is_ready()
    }
}

/// What the desktop asks about the icon.
struct Flower {
    entries: Vec<Entry>,
    send: Arc<dyn Fn(UserEvent) + Send + Sync>,
    presence: Arc<Presence>,
}

fn item(line: &Item) -> MenuItem<Flower> {
    let id = line.id.clone();
    StandardItem {
        label: line.label.clone(),
        activate: Box::new(move |flower: &mut Flower| {
            if let Some(event) = event_for_id(&id) {
                (flower.send)(event);
            }
        }),
        ..Default::default()
    }
    .into()
}

impl ksni::Tray for Flower {
    fn id(&self) -> String {
        String::from("petalstat")
    }

    fn title(&self) -> String {
        crate::APP_NAME.to_string()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.send)(UserEvent::Show);
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        ICON_SIZES.map(argb_icon).to_vec()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: crate::APP_NAME.to_string(),
            ..Default::default()
        }
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        self.entries
            .iter()
            .map(|entry| match entry {
                Entry::Item(line) => item(line),
                Entry::Submenu(label, lines) => SubMenu {
                    label: (*label).to_string(),
                    submenu: lines.iter().map(item).collect(),
                    ..Default::default()
                }
                .into(),
                Entry::Separator => MenuItem::Separator,
            })
            .collect()
    }

    fn watcher_online(&self) {
        self.presence.alone.store(false, Ordering::Release);
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.presence.alone.store(true, Ordering::Release);
        true // Stay, and come back with the desktop's tray.
    }
}

/// The flower with the alpha value first, as the desktops want it.
fn argb_icon(size: u32) -> ksni::Icon {
    let mut data = crate::icon::flower_rgba(size);
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.rotate_right(1);
    }
    let side = i32::try_from(size).unwrap_or(0);
    ksni::Icon {
        width: side,
        height: side,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ksni::Tray as _;
    use std::sync::Mutex;

    fn flower() -> (Flower, Arc<Mutex<Vec<UserEvent>>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&sent);
        let flower = Flower {
            entries: entries(&[("bloom", "Bloom"), ("ridge", "Ridge")]),
            send: Arc::new(move |event| log.lock().unwrap().push(event)),
            presence: Arc::default(),
        };
        (flower, sent)
    }

    #[test]
    fn choosing_a_line_or_clicking_the_icon_tells_the_window() {
        let (mut flower, sent) = flower();
        let mut lines = Vec::new();
        for entry in flower.menu() {
            match entry {
                MenuItem::Standard(item) => lines.push(item),
                MenuItem::SubMenu(menu) => lines.extend(menu.submenu.into_iter().map(|entry| match entry {
                    MenuItem::Standard(item) => item,
                    _ => panic!("the themes are plain lines"),
                })),
                _ => {}
            }
        }
        for line in &lines {
            (line.activate)(&mut flower);
        }
        flower.activate(0, 0);
        assert_eq!(
            *sent.lock().unwrap(),
            [
                UserEvent::Show,
                UserEvent::ShowOverlay,
                UserEvent::Theme("bloom".into()),
                UserEvent::Theme("ridge".into()),
                UserEvent::Preferences,
                UserEvent::Minimize,
                UserEvent::Quit,
                UserEvent::Show,
            ]
        );
    }

    #[test]
    fn the_icon_is_ready_only_while_the_desktop_shows_it() {
        let (flower, _) = flower();
        let presence = Arc::clone(&flower.presence);
        assert!(!presence.is_ready(), "not offered yet");
        presence.offered.store(true, Ordering::Release);
        assert!(presence.is_ready());
        assert!(flower.watcher_offline(ksni::OfflineReason::No), "it stays");
        assert!(!presence.is_ready());
        flower.watcher_online();
        assert!(presence.is_ready());
    }

    #[test]
    fn icons_have_the_alpha_value_first() {
        let icon = argb_icon(32);
        assert_eq!((icon.width, icon.height, icon.data.len()), (32, 32, 32 * 32 * 4));
        assert_eq!(icon.data[..4], [0, 0, 0, 0], "a transparent corner");
        let middle = (16 * 32 + 16) * 4;
        assert_eq!(icon.data[middle], 255, "alpha");
        assert!(
            icon.data[middle + 1..middle + 4].iter().all(|c| *c > 225),
            "white"
        );
    }
}
