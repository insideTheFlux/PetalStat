//! The in-window menu, ported from `drawDesktopControls()` and `desktopMousePressed()` in
//! `reference/DesktopControls.pde`: a "Menu" button at the top right, a list of themes and actions under it, a
//! preferences page, and a grip in the bottom right corner for resizing. Layout, hit testing and drawing are
//! pure; the host turns the returned [`Action`]s into window and settings changes.

use crate::canvas::{Canvas, Rgba};

/// What a click asks the host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Action {
    /// Nothing for the host (the menu may have opened, closed or changed page).
    None,
    /// Switch to the theme with this id.
    ChooseTheme(String),
    /// Hide the window to the tray.
    MinimizeToTray,
    /// Close the app.
    Quit,
    /// Toggle "Always on top".
    ToggleAlwaysOnTop,
    /// Toggle the start at login.
    ToggleStartup,
    /// The resize grip was pressed: let the window system resize.
    StartResize,
}

/// What the menu shows and offers, taken from the app each frame.
#[derive(Debug, Clone)]
pub(super) struct State<'a> {
    /// `(id, name)` of every theme, in menu order.
    pub(super) themes: &'a [(&'static str, &'static str)],
    /// Id of the active theme.
    pub(super) current: &'a str,
    /// A tray icon exists, so "Minimize to tray" works.
    pub(super) tray: bool,
    /// The start at login is on, or `None` when it cannot be changed here.
    pub(super) startup: Option<bool>,
    /// "Always on top" is on.
    pub(super) always_on_top: bool,
}

/// What the start at login is called, and what is said when it was switched on, off, or could not be. Windows has the
/// original's words.
pub(super) const STARTUP: [&str; 4] = if cfg!(windows) {
    [
        "Start with Windows",
        "Starts in tray at Windows login",
        "Windows startup is off",
        "Could not update Windows startup",
    ]
} else {
    [
        "Start at login",
        "Starts in tray at login",
        "Start at login is off",
        "Could not update start at login",
    ]
};

/// The menu's open/closed state.
#[derive(Debug, Default)]
pub(super) struct Menu {
    open: bool,
    preferences: bool,
    /// A line shown under the rows, e.g. why something failed.
    pub(super) status: String,
}

/// Pixel positions, scaled by `k = max(1, min(w, h) / 820)` so the menu stays readable on large screens.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    k: f32,
    width: f32,
    height: f32,
    rows: usize,
}

impl Layout {
    fn new(width: f32, height: f32, rows: usize) -> Self {
        Self {
            k: (width.min(height) / 820.0).max(1.0),
            width,
            height,
            rows,
        }
    }

    /// The "Menu" button: x, y, w, h.
    fn button(&self) -> [f32; 4] {
        let k = self.k;
        [self.width - 112.0 * k, 12.0 * k, 100.0 * k, 38.0 * k]
    }

    fn menu_x(&self) -> f32 {
        (8.0 * self.k).max(self.width - 320.0 * self.k)
    }

    fn row_height(&self) -> f32 {
        let k = self.k;
        ((self.height - 90.0 * k) / self.rows.max(1) as f32).clamp(18.0 * k, 38.0 * k)
    }

    fn first_row_y(&self) -> f32 {
        64.0 * self.k
    }

    /// The panel behind the rows: x, y, w, h.
    fn panel(&self) -> [f32; 4] {
        let k = self.k;
        [
            self.menu_x(),
            58.0 * k,
            308.0 * k,
            self.rows as f32 * self.row_height() + 12.0 * k,
        ]
    }

    /// The resize grip in the bottom right corner: x, y, side.
    fn grip(&self) -> [f32; 3] {
        let side = 32.0 * self.k;
        [self.width - side, self.height - side, side]
    }

    /// The row under a point, if the point is inside the list.
    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let k = self.k;
        if x < self.menu_x() || x >= self.width - 12.0 * k || y < self.first_row_y() {
            return None;
        }
        let row = ((y - self.first_row_y()) / self.row_height()) as usize;
        (row < self.rows).then_some(row)
    }
}

const BUTTON: Rgba = [30, 36, 48, 245];
const PANEL: Rgba = [24, 29, 40, 250];
const HOVER: Rgba = [55, 68, 88, 255];
const GRIP: Rgba = [30, 36, 48, 230];
const TEXT: Rgba = [240, 240, 240, 255];
const TITLE: Rgba = [150, 150, 150, 255];
const OUTLINE: Rgba = [200, 200, 200, 255];

impl Menu {
    /// True while the menu is showing.
    #[cfg(test)]
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Opens the menu on the preferences page (the tray's "Preferences...").
    pub(super) fn show_preferences(&mut self) {
        self.open = true;
        self.preferences = true;
        self.status.clear();
    }

    /// Closes the menu (Esc). Returns true when it was open.
    pub(super) fn close(&mut self) -> bool {
        std::mem::take(&mut self.open)
    }

    /// The rows of the current page. The first one is a title.
    fn labels(&self, state: &State<'_>) -> Vec<String> {
        if self.preferences {
            let mut rows = vec![String::from("Preferences")];
            if state.startup.is_some() {
                rows.push(String::from(STARTUP[0]));
            }
            rows.push(String::from("Always on top"));
            rows.push(String::from("Back"));
            return rows;
        }
        let mut rows = vec![String::from("Theme")];
        rows.extend(state.themes.iter().map(|(id, name)| {
            let mark = if *id == state.current { "* " } else { "  " };
            format!("{mark}{name}")
        }));
        rows.push(String::from("Preferences..."));
        rows.push(String::from(if state.tray {
            "Minimize to tray"
        } else {
            "System tray unavailable"
        }));
        rows.push(String::from("Quit"));
        rows
    }

    /// A press of the left button at `(x, y)` in a window of `size` pixels.
    pub(super) fn press(&mut self, x: f32, y: f32, size: (f32, f32), state: &State<'_>) -> Action {
        let labels = self.labels(state);
        let layout = Layout::new(size.0, size.1, labels.len());
        let k = layout.k;
        let grip = layout.grip();
        if x >= grip[0] && y >= grip[1] {
            return Action::StartResize;
        }
        let button = layout.button();
        // Inside the button on all four sides (the original forgets the right edge, so a click in the margin beside
        // the button also counted).
        if x >= button[0] && x <= button[0] + button[2] && y >= button[1] && y <= button[1] + button[3] {
            self.open = !self.open;
            self.preferences = false;
            return Action::None;
        }
        if !self.open {
            return Action::None;
        }
        let Some(row) = layout.row_at(x, y) else {
            // A click outside the list closes it.
            self.open = false;
            return Action::None;
        };
        if self.preferences {
            // Title (0), then the optional startup row, "Always on top", "Back".
            let startup = state.startup.is_some();
            return match (row, startup) {
                (1, true) => Action::ToggleStartup,
                (1, false) | (2, true) => Action::ToggleAlwaysOnTop,
                (r, s) if r == if s { 3 } else { 2 } => {
                    self.preferences = false;
                    Action::None
                }
                _ => Action::None,
            };
        }
        let themes = state.themes.len();
        let _ = k;
        match row {
            r if (1..=themes).contains(&r) => {
                self.open = false;
                state
                    .themes
                    .get(r - 1)
                    .map_or(Action::None, |(id, _)| Action::ChooseTheme((*id).to_string()))
            }
            r if r == themes + 1 => {
                self.preferences = true;
                self.status.clear();
                Action::None
            }
            r if r == themes + 2 => {
                self.open = false;
                if state.tray {
                    Action::MinimizeToTray
                } else {
                    Action::None
                }
            }
            r if r == themes + 3 => Action::Quit,
            _ => Action::None,
        }
    }

    /// Draws the button, the menu if open, and the resize grip.
    pub(super) fn draw(&self, c: &mut Canvas<'_>, state: &State<'_>, cursor: Option<(f32, f32)>) {
        let labels = self.labels(state);
        let layout = Layout::new(c.width(), c.height(), labels.len());
        let k = layout.k;
        let [bx, by, bw, bh] = layout.button();
        c.rounded_rect(bx + bw / 2.0, by + bh / 2.0, bw, bh, 7.0 * k, BUTTON);
        left_text(
            c,
            if self.open { "Close" } else { "Menu" },
            bx + 16.0 * k,
            by + bh / 2.0,
            20.0 * k,
            TEXT,
        );
        if self.open {
            self.draw_rows(c, &layout, &labels, state, cursor);
        }
        // A generous grip, since the window's thin native border is hard to grab on a high-DPI screen.
        let [gx, gy, side] = layout.grip();
        c.quad(
            [gx, gy],
            [gx + side, gy],
            [gx + side, gy + side],
            [gx, gy + side],
            GRIP,
        );
        for i in [8.0, 16.0, 24.0] {
            let (a, b) = (
                [gx + side - i * k, gy + side - 4.0 * k],
                [gx + side - 4.0 * k, gy + side - i * k],
            );
            c.line(a, b, 2.0 * k, OUTLINE);
        }
    }

    fn draw_rows(
        &self,
        c: &mut Canvas<'_>,
        layout: &Layout,
        labels: &[String],
        state: &State<'_>,
        cursor: Option<(f32, f32)>,
    ) {
        let k = layout.k;
        let [px, py, pw, ph] = layout.panel();
        c.rounded_rect(px + pw / 2.0, py + ph / 2.0, pw, ph, 8.0 * k, PANEL);
        let row_h = layout.row_height();
        let size = (20.0 * k).min(row_h - 4.0 * k);
        let hovered = cursor.and_then(|(x, y)| layout.row_at(x, y));
        for (i, label) in labels.iter().enumerate() {
            let row_y = layout.first_row_y() + i as f32 * row_h;
            let centre_y = row_y + row_h / 2.0;
            if i > 0 && hovered == Some(i) {
                c.rounded_rect(
                    px + 4.0 * k + 150.0 * k,
                    centre_y,
                    300.0 * k,
                    row_h,
                    4.0 * k,
                    HOVER,
                );
            }
            let checkbox = self.checkbox(i, state);
            let text_x = px + if checkbox.is_some() { 42.0 } else { 14.0 } * k;
            left_text(
                c,
                label,
                text_x,
                centre_y,
                size,
                if i == 0 { TITLE } else { TEXT },
            );
            if let Some(checked) = checkbox {
                draw_checkbox(c, px + 14.0 * k, centre_y, k, checked);
            }
        }
        if !self.status.is_empty() {
            let y = py + 28.0 * k + labels.len() as f32 * row_h;
            left_text(c, &self.status, px + 8.0 * k, y, 14.0 * k, TEXT);
        }
    }

    /// Whether row `i` of the preferences page is a checkbox, and if so whether it is ticked.
    fn checkbox(&self, i: usize, state: &State<'_>) -> Option<bool> {
        if !self.preferences {
            return None;
        }
        match (i, state.startup) {
            (1, Some(on)) => Some(on),
            (1, None) | (2, Some(_)) => Some(state.always_on_top),
            _ => None,
        }
    }
}

/// Text starting at `x`, vertically centred on `y`.
fn left_text(c: &mut Canvas<'_>, text: &str, x: f32, y: f32, px: f32, color: Rgba) {
    let width = c.text_width(text, px);
    c.text_centered(text, x + width / 2.0, y, px, color);
}

fn draw_checkbox(c: &mut Canvas<'_>, x: f32, y: f32, k: f32, checked: bool) {
    let (w, top) = (16.0 * k, y - 8.0 * k);
    let weight = 2.0 * k;
    for (a, b) in [
        ([x, top], [x + w, top]),
        ([x + w, top], [x + w, top + w]),
        ([x + w, top + w], [x, top + w]),
        ([x, top + w], [x, top]),
    ] {
        c.line(a, b, weight, OUTLINE);
    }
    if checked {
        c.line([x + 3.0 * k, y], [x + 7.0 * k, y + 4.0 * k], weight, OUTLINE);
        c.line(
            [x + 7.0 * k, y + 4.0 * k],
            [x + 14.0 * k, y - 5.0 * k],
            weight,
            OUTLINE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{FixedMeasure, Scene};

    const THEMES: [(&str, &str); 3] = [("bloom", "Bloom"), ("lotus", "Lotus"), ("ridge", "Ridge")];
    const SIZE: (f32, f32) = (820.0, 820.0);

    fn state(tray: bool, startup: Option<bool>) -> State<'static> {
        State {
            themes: &THEMES,
            current: "lotus",
            tray,
            startup,
            always_on_top: true,
        }
    }

    /// Where row `i` of a 7-row main menu is, in a 820 x 820 window: the first row starts at y = 64.
    fn row_y(i: usize, rows: usize) -> f32 {
        let h = ((820.0 - 90.0) / rows as f32).clamp(18.0, 38.0);
        64.0 + i as f32 * h + h / 2.0
    }

    fn open(menu: &mut Menu, s: &State<'_>) {
        // The button is 100 x 38 at (708, 12).
        assert_eq!(menu.press(750.0, 30.0, SIZE, s), Action::None);
        assert!(menu.is_open());
    }

    #[test]
    fn the_button_toggles_the_menu_and_the_grip_starts_a_resize() {
        let s = state(true, None);
        let mut menu = Menu::default();
        open(&mut menu, &s);
        assert_eq!(menu.press(750.0, 30.0, SIZE, &s), Action::None);
        assert!(!menu.is_open());
        // Anywhere in the bottom right 32 x 32 px.
        assert_eq!(menu.press(800.0, 800.0, SIZE, &s), Action::StartResize);
        assert_eq!(menu.press(787.0, 787.0, SIZE, &s), Action::None);
        // A closed menu ignores clicks elsewhere.
        assert_eq!(menu.press(400.0, 400.0, SIZE, &s), Action::None);
    }

    #[test]
    fn only_a_click_inside_the_button_counts_on_every_side() {
        let s = state(true, None);
        // The button is 100 x 38 at (708, 12) in an 820 px window: right edge 808, bottom 50.
        for (x, y, inside) in [
            (708.0, 12.0, true),
            (808.0, 50.0, true),
            (760.0, 30.0, true),
            (808.5, 30.0, false),
            (815.0, 30.0, false),
            (819.0, 30.0, false),
            (707.0, 30.0, false),
            (760.0, 11.0, false),
            (760.0, 51.0, false),
        ] {
            let mut menu = Menu::default();
            menu.press(x, y, SIZE, &s);
            assert_eq!(menu.is_open(), inside, "click at ({x}, {y})");
        }
        // The same on a 4K window, where the button and the margin are 2.63 times bigger.
        let big = (3840.0, 2160.0);
        let k = 2160.0 / 820.0;
        let right_edge = 3840.0 - 12.0 * k;
        let mut menu = Menu::default();
        menu.press(right_edge + 4.0, 12.0 * k + 10.0, big, &s);
        assert!(
            !menu.is_open(),
            "a click in the margin beside the button must not open the menu"
        );
        menu.press(right_edge - 4.0, 12.0 * k + 10.0, big, &s);
        assert!(menu.is_open());
    }

    #[test]
    fn main_page_rows_choose_themes_open_preferences_minimize_and_quit() {
        let s = state(true, None);
        let mut menu = Menu::default();
        // Rows: Theme, Bloom, Lotus, Ridge, Preferences..., Minimize to tray, Quit.
        let rows = 7;
        open(&mut menu, &s);
        assert_eq!(
            menu.press(600.0, row_y(0, rows), SIZE, &s),
            Action::None,
            "the title does nothing"
        );
        assert!(menu.is_open());
        assert_eq!(
            menu.press(600.0, row_y(3, rows), SIZE, &s),
            Action::ChooseTheme("ridge".into())
        );
        assert!(!menu.is_open(), "choosing a theme closes the menu");
        open(&mut menu, &s);
        assert_eq!(
            menu.press(600.0, row_y(5, rows), SIZE, &s),
            Action::MinimizeToTray
        );
        assert!(!menu.is_open());
        open(&mut menu, &s);
        assert_eq!(menu.press(600.0, row_y(6, rows), SIZE, &s), Action::Quit);
        // Quitting leaves the menu as it is (the app is closing); close it for the next step.
        assert!(menu.close());
        // Outside the list closes it, without doing anything.
        open(&mut menu, &s);
        assert_eq!(menu.press(100.0, 400.0, SIZE, &s), Action::None);
        assert!(!menu.is_open());
        // Without a tray the row says so and does nothing.
        let no_tray = state(false, None);
        open(&mut menu, &no_tray);
        assert_eq!(menu.press(600.0, row_y(5, rows), SIZE, &no_tray), Action::None);
        assert!(!menu.labels(&no_tray).iter().any(|l| l == "Minimize to tray"));
    }

    #[test]
    fn preferences_page_toggles_and_goes_back() {
        let s = state(true, Some(false));
        let mut menu = Menu::default();
        open(&mut menu, &s);
        assert_eq!(menu.press(600.0, row_y(4, 7), SIZE, &s), Action::None);
        assert_eq!(
            menu.labels(&s),
            vec!["Preferences", STARTUP[0], "Always on top", "Back"]
        );
        // The page has four rows, so they are taller (clamped to 38 px).
        assert_eq!(menu.press(600.0, row_y(1, 4), SIZE, &s), Action::ToggleStartup);
        assert_eq!(
            menu.press(600.0, row_y(2, 4), SIZE, &s),
            Action::ToggleAlwaysOnTop
        );
        assert_eq!(menu.press(600.0, row_y(3, 4), SIZE, &s), Action::None);
        assert!(
            menu.is_open() && menu.labels(&s)[0] == "Theme",
            "Back returns to the main page"
        );
        // Without a startup option the page has no such row.
        let plain = state(true, None);
        open(&mut Menu::default(), &plain);
        let mut m = Menu::default();
        open(&mut m, &plain);
        m.press(600.0, row_y(4, 7), SIZE, &plain);
        assert_eq!(m.labels(&plain), vec!["Preferences", "Always on top", "Back"]);
        assert_eq!(
            m.press(600.0, row_y(1, 3), SIZE, &plain),
            Action::ToggleAlwaysOnTop
        );
    }

    #[test]
    fn layout_scales_on_big_windows_and_stays_inside_small_ones() {
        let big = Layout::new(3840.0, 1640.0, 7);
        assert_eq!(big.k, 2.0);
        assert_eq!(big.button(), [3840.0 - 224.0, 24.0, 200.0, 76.0]);
        assert_eq!(big.menu_x(), 3840.0 - 640.0);
        let small = Layout::new(300.0, 300.0, 7);
        assert_eq!(small.k, 1.0);
        assert_eq!(small.menu_x(), 8.0, "never off the left edge");
        // Rows are at least 18 px tall even when the window is short.
        assert_eq!(Layout::new(800.0, 150.0, 7).row_height(), 18.0);
        assert!(small.row_at(100.0, 200.0).is_some() && small.row_at(100.0, 10.0).is_none());
    }

    #[test]
    fn drawing_shows_the_labels_marks_the_theme_and_ticks_checkboxes() {
        let s = state(true, Some(true));
        let mut menu = Menu::default();
        let (mut scene, mut measure) = (Scene::default(), FixedMeasure);
        let texts = |menu: &Menu, scene: &mut Scene, measure: &mut FixedMeasure| {
            let mut c = Canvas::new(scene, measure, 820.0, 820.0);
            menu.draw(&mut c, &s, Some((600.0, row_y(2, 7))));
            scene.texts().iter().map(|t| t.text.clone()).collect::<Vec<_>>()
        };
        assert_eq!(texts(&menu, &mut scene, &mut measure), vec!["Menu"]);
        open(&mut menu, &s);
        let shown = texts(&menu, &mut scene, &mut measure);
        assert_eq!(
            shown,
            vec![
                "Close",
                "Theme",
                "  Bloom",
                "* Lotus",
                "  Ridge",
                "Preferences...",
                "Minimize to tray",
                "Quit"
            ]
        );
        // The hovered row has a highlight: more shapes than without a cursor.
        let with_hover = scene.vertex_count();
        let mut c = Canvas::new(&mut scene, &mut measure, 820.0, 820.0);
        menu.draw(&mut c, &s, None);
        assert!(with_hover > scene.vertex_count());
        // A ticked checkbox draws two more lines than an empty one.
        menu.press(600.0, row_y(4, 7), SIZE, &s);
        let mut on = s.clone();
        on.always_on_top = true;
        let mut off = s.clone();
        off.always_on_top = false;
        let count = |st: &State<'_>, scene: &mut Scene, measure: &mut FixedMeasure| {
            let mut c = Canvas::new(scene, measure, 820.0, 820.0);
            menu.draw(&mut c, st, None);
            scene.vertex_count()
        };
        assert_eq!(
            count(&on, &mut scene, &mut measure) - count(&off, &mut scene, &mut measure),
            12
        );
    }

    #[test]
    fn a_status_line_is_shown_under_the_rows_and_cleared_when_preferences_open() {
        let s = state(true, None);
        let mut menu = Menu::default();
        open(&mut menu, &s);
        menu.status = String::from(STARTUP[3]);
        let (mut scene, mut measure) = (Scene::default(), FixedMeasure);
        let mut c = Canvas::new(&mut scene, &mut measure, 820.0, 820.0);
        menu.draw(&mut c, &s, None);
        assert!(scene.texts().iter().any(|t| t.text.starts_with("Could not")));
        menu.press(600.0, row_y(4, 7), SIZE, &s);
        assert!(menu.status.is_empty());
    }
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use crate::offscreen::{Offscreen, save_png};

    #[test]
    fn the_open_menu_is_drawn_over_the_frame_through_the_ui_layer() {
        let _turn = crate::offscreen::software_gpu_turn();
        let Ok(mut gfx) = Offscreen::new(false) else {
            eprintln!("skipping: no software adapter");
            return;
        };
        let themes = [("bloom", "Bloom"), ("lotus", "Lotus"), ("ridge", "Ridge")];
        let state = State {
            themes: &themes,
            current: "lotus",
            tray: true,
            startup: Some(true),
            always_on_top: false,
        };
        let mut menu = Menu::default();
        menu.press(750.0, 30.0, (820.0, 820.0), &state);
        {
            // Something bright in the theme layer under where the menu goes.
            gfx.canvas(820, 820)
                .fill_circle(600.0, 200.0, 150.0, [255, 80, 80, 255]);
            menu.draw(&mut gfx.ui_canvas(820, 820), &state, Some((600.0, 150.0)));
        }
        let frame = gfx.render(820, 820, None).unwrap();
        let px = |x: usize, y: usize| {
            let at = (y * 820 + x) * 4;
            [frame.rgba[at], frame.rgba[at + 1], frame.rgba[at + 2]]
        };
        // The menu panel (24, 29, 40 at 98 %) covers the bright circle behind it.
        let p = px(520, 330);
        assert!(p[0] < 40 && p[2] < 60, "panel not drawn over the circle: {p:?}");
        // The grip in the bottom right.
        assert!(px(815, 815)[0] < 60 && px(810, 790)[0] < 60);
        let _ = std::fs::create_dir_all("target/shots");
        save_png(&frame, std::path::Path::new("target/shots/p53_menu.png")).unwrap();
    }
}
