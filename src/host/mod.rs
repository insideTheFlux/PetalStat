//! The window: winit events, the wgpu surface, keys, the settings file and the HUD.

use crate::cli::Options;
use crate::offscreen::{Frame, save_png};
use crate::platform::{self, Claim};
use crate::render::{self, Renderer, Target};
use crate::session::Session;
use crate::settings::{Settings, Store};
use crate::theme;
use desktop::{Desktop, Grip};
use menu::{Action, Menu};
use shell::Shell;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tray::{Tray, UserEvent};
use watcher::Watcher;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId, WindowLevel};

mod desktop;
mod menu;
mod shell;
mod tray;
mod watcher;

pub use crate::color::{BACKGROUND_SRGB, hsb_to_rgb};

/// The fps figure is refreshed this often.
const FPS_WINDOW: Duration = Duration::from_millis(500);
/// While there is nothing to draw, the event loop wakes up this often for the settings file and the like.
const IDLE_WAIT: Duration = Duration::from_millis(250);
/// A start in the tray waits this long for the tray: at login, a Linux desktop may bring it up after the app.
const TRAY_PATIENCE: Duration = Duration::from_secs(10);

/// Runs the window until it is closed (or `CPU_BLOOM_EXIT_AFTER` seconds pass: a smoke-run guard).
/// Returns a message on failure; the caller prints it. Never panics.
pub fn run(options: &Options) -> Result<(), String> {
    let exit_after = std::env::var("CPU_BLOOM_EXIT_AFTER")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s > 0.0)
        .map(Duration::from_secs_f64);
    // One normal window per user session: a later launch asks the first to show itself, then exits. One overlay too:
    // a later overlay launch just exits, and a request to the running one (from the window's tray) closes it.
    let claim = if options.overlay {
        crate::platform::current().claim_overlay()
    } else {
        crate::platform::current().claim_instance(options.start_minimized)
    };
    let guard = match claim {
        Ok(Claim::Second) => return Ok(()),
        Ok(Claim::First(g)) => Some(g),
        Err(e) => {
            eprintln!("petalstat: single instance is not enforced: {e}");
            None
        }
    };
    let event_loop = desktop::event_loop(options.overlay, options.start_minimized)
        .map_err(|e| format!("event loop: {e}"))?;
    let proxy = event_loop.create_proxy();
    crate::timing::mark("event loop created");
    event_loop.set_control_flow(ControlFlow::Poll);

    let mut session = Session::start(options.theme.as_deref().unwrap_or(theme::DEFAULT_THEME));
    crate::timing::mark("session started (sampler thread, topology)");
    session.compact = options.overlay;
    // The overlay shows the flower alone; its HUD would cover it.
    session.show_hud = !options.overlay;
    // The first start under the name PetalStat brings the settings over from the earlier folder, once (before the
    // window and overlay sizes are read).
    if let (Some(previous), Ok(current)) = (
        session.platform.previous_settings_dir(),
        session.platform.settings_dir(),
    ) {
        match crate::settings::adopt_previous(&previous, &current) {
            Ok(copied) if !copied.is_empty() => eprintln!(
                "petalstat: settings copied from {}: {}",
                previous.display(),
                copied.join(", ")
            ),
            Ok(_) => {}
            Err(e) => eprintln!("petalstat: settings not copied from {}: {e}", previous.display()),
        }
    }
    let shell = Shell::new(session.platform.as_ref(), options.overlay);
    // Without a settings directory the app still runs; changes are just not remembered.
    let store = session
        .platform
        .settings_dir()
        .map_err(|e| eprintln!("petalstat: settings are not saved: {e}"))
        .ok()
        .map(|dir| Store::new(&dir));
    // Requests arrive as events: "show the window" from later launches, or "close" for the overlay. Kept alive until
    // the app ends.
    let request = if options.overlay {
        UserEvent::Quit
    } else {
        UserEvent::Show
    };
    let _watcher = guard.and_then(|g| {
        let to_window = proxy.clone();
        Watcher::start(g, move || {
            let _ = to_window.send_event(request.clone());
        })
    });
    let mut app = App {
        session,
        store,
        shell,
        theme_pinned: options.theme.is_some(),
        start_minimized: options.start_minimized,
        started: Instant::now(),
        exit_after,
        memlog: crate::memlog::MemLog::from_env(),
        auto_screenshot: std::env::var("CPU_BLOOM_AUTO_SCREENSHOT")
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s >= 0.0)
            .map(Duration::from_secs_f64),
        fps_since: Instant::now(),
        fps_frames: 0,
        last_frame: Instant::now(),
        menu: Menu::default(),
        themes: theme::list(),
        cursor: None,
        tray: None,
        proxy,
        fonts_job: std::thread::Builder::new()
            .name("fonts".into())
            .spawn(crate::text::Fonts::new)
            .ok(),
        desktop: None,
        unseen: Unseen::default(),
        resting: false,
        tray_awaited: None,
        overlay: None,
        screenshot_pending: false,
        startup: if options.overlay {
            None
        } else {
            platform::current().startup_enabled().ok()
        },
        gfx: None,
        error: None,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("event loop: {e}"))?;
    if std::env::var_os("CPU_BLOOM_GPU_REPORT").is_some() {
        match app.gfx.as_ref().map(|g| g.device.generate_allocator_report()) {
            Some(Some(report)) => eprintln!("{}", render::allocator_summary(&report)),
            Some(None) => eprintln!("petalstat: this graphics backend gives no allocator report"),
            None => eprintln!("petalstat: no graphics device to report on"),
        }
    }
    if std::env::var_os("CPU_BLOOM_GPU_TIMING").is_some() {
        match app.gfx.as_ref().and_then(|g| g.renderer.gpu_timing()) {
            Some(summary) => eprintln!("{summary}"),
            None => eprintln!("petalstat: this graphics device cannot time passes"),
        }
    }
    match app.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// What the interface layer needs to draw one frame.
struct Ui<'a> {
    menu: &'a Menu,
    state: menu::State<'a>,
    cursor: Option<(f32, f32)>,
}

/// Why the window cannot be seen: then nothing is drawn, and the sampler slows down.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Unseen {
    /// Hidden; only the tray icon is left.
    in_tray: bool,
    /// Minimised, or on a workspace that is not shown.
    minimised: bool,
    /// Behind other windows.
    covered: bool,
}

impl Unseen {
    fn any(self) -> bool {
        self.in_tray || self.minimised || self.covered
    }
}

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}

/// How the frames get to the display.
fn present_mode(asked_for_frames: bool, supported: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    // Where the desktop asks for each frame, that is all the waiting there has to be. A driver that waits for the
    // display as well can miss every other refresh: 30 frames a second with NVIDIA's under GNOME.
    if asked_for_frames && supported.contains(&wgpu::PresentMode::Mailbox) {
        return wgpu::PresentMode::Mailbox;
    }
    // Wait for the display's refresh, as the original does. wgpu's default takes the first mode the driver
    // lists, which for DirectX 12 here was not one that waits: hundreds of frames a second for the same picture.
    // Fifo is the one mode every backend supports.
    wgpu::PresentMode::Fifo
}

impl Gfx {
    /// Opens the graphics with the first of [`backend_attempts`] that works.
    fn new(window: Arc<Window>, mut fonts: Option<crate::text::Fonts>) -> Result<Self, String> {
        let mut last = String::from("no graphics backend");
        for attempt in backend_attempts() {
            match Self::open(&window, attempt, &mut fonts) {
                Ok(gfx) => return Ok(gfx),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn open(
        window: &Arc<Window>,
        attempt: Attempt,
        fonts: &mut Option<crate::text::Fonts>,
    ) -> Result<Self, String> {
        // On Linux, OpenGL has to know the display server from the start.
        let mut descriptor = if cfg!(target_os = "linux") {
            wgpu::InstanceDescriptor::new_with_display_handle(Box::new(Arc::clone(window)))
        } else {
            wgpu::InstanceDescriptor::new_without_display_handle()
        };
        descriptor.backends = attempt.backends;
        let instance = wgpu::Instance::new(descriptor);
        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("surface: {e}"))?;
        crate::timing::mark("surface created");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|e| format!("no graphics adapter: {e}"))?;
        if !attempt.software && adapter.get_info().device_type == wgpu::DeviceType::Cpu {
            return Err(String::from("no graphics adapter but the processor"));
        }
        let (device, queue) =
            pollster::block_on(adapter.request_device(&render::device_descriptor(&adapter)))
                .map_err(|e| format!("device: {e}"))?;
        crate::timing::mark(&format!(
            "graphics device ready ({:?}, {})",
            adapter.get_info().backend,
            adapter.get_info().name
        ));
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or_else(|| "surface not supported by the adapter".to_string())?;
        // The original blends in sRGB space, so prefer a non-sRGB format: colour values then match 1:1.
        crate::timing::mark("surface default config");
        let caps = surface.get_capabilities(&adapter);
        crate::timing::mark("surface capabilities");
        if let Some(f) = caps.formats.iter().copied().find(|f| !f.is_srgb()) {
            config.format = f;
        }
        config.present_mode = present_mode(desktop::asks_for_frames(), &caps.present_modes);
        surface.configure(&device, &config);
        crate::timing::mark("surface configure() returned");
        let samples = render::sample_count(&adapter, config.format);
        crate::timing::mark("surface configured");
        let fonts = fonts.take().unwrap_or_default();
        crate::timing::mark("fonts ready");
        let renderer = Renderer::new(&device, &queue, config.format, samples, fonts);
        crate::timing::mark("renderer built");
        Ok(Self {
            window: Arc::clone(window),
            surface,
            device,
            queue,
            config,
            renderer,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    fn render(
        &mut self,
        session: &mut Session,
        elapsed: Duration,
        ui: Option<Ui<'_>>,
        capture: bool,
    ) -> Result<Option<Frame>, String> {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            _ => {
                // Lost, outdated or timed out: reconfigure and try again next frame.
                self.surface.configure(&self.device, &self.config);
                return Ok(None);
            }
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let (width, height) = (self.config.width, self.config.height);
        session.draw_theme(&mut self.renderer.canvas(width, height), elapsed);
        if let Some(ui) = ui {
            ui.menu
                .draw(&mut self.renderer.ui_canvas(width, height), &ui.state, ui.cursor);
        }
        let hud = session.hud();
        let target = Target {
            view: &view,
            width,
            height,
        };
        let captured = if capture {
            Some(
                self.renderer
                    .draw_and_capture(&self.device, &self.queue, &target, hud.as_ref())?,
            )
        } else {
            self.renderer
                .draw(&self.device, &self.queue, &target, hud.as_ref())?;
            None
        };
        self.window.pre_present_notify();
        self.queue.present(frame);
        Ok(captured)
    }
}

struct App {
    session: Session,
    store: Option<Store>,
    shell: Shell,
    /// `--theme=<id>` pins the theme for this run: the settings file does not change it.
    theme_pinned: bool,
    start_minimized: bool,
    started: Instant,
    exit_after: Option<Duration>,
    /// `CPU_BLOOM_AUTO_SCREENSHOT=<seconds>`: take one screenshot after that long.
    auto_screenshot: Option<Duration>,
    /// `CPU_BLOOM_MEMLOG=<file>`: one line of memory use a minute.
    memlog: Option<crate::memlog::MemLog>,
    fps_since: Instant,
    fps_frames: u32,
    /// When the previous frame was drawn: the animation advances by the time in between.
    last_frame: Instant,
    menu: Menu,
    /// `(id, name)` of every theme, for the menu.
    themes: Vec<(&'static str, &'static str)>,
    /// Pointer position inside the window, in pixels.
    cursor: Option<(f32, f32)>,
    /// A tray icon exists.
    tray: Option<Tray>,
    /// For the tray's events (and later a second launch's request to show the window).
    proxy: EventLoopProxy<UserEvent>,
    /// Loading the fonts takes about 0.1 s, so it runs beside the graphics start-up.
    fonts_job: Option<std::thread::JoinHandle<crate::text::Fonts>>,
    /// What this window system needs besides winit; there as soon as the window is.
    desktop: Option<Desktop>,
    unseen: Unseen,
    /// The sampler and the theme rest because the window cannot be seen.
    resting: bool,
    /// The app was started in the tray and waits, hidden, until the tray shows its icon, or until this time.
    tray_awaited: Option<Instant>,
    /// The overlay process the tray's "Show Overlay" started. Only this one is closed when the window comes back or
    /// the app quits; an overlay started any other way is left alone.
    overlay: Option<std::process::Child>,
    /// `S` was pressed: the next frame is saved as a picture.
    screenshot_pending: bool,
    /// The start at login is on; `None` when it cannot be changed.
    startup: Option<bool>,
    gfx: Option<Gfx>,
    error: Option<String>,
}

impl App {
    fn apply_always_on_top(&mut self, on: bool) {
        self.session.always_on_top = on;
        if let Some(g) = &self.gfx {
            g.window.set_window_level(self.level());
        }
    }

    /// The overlay is always on top whatever the setting says.
    fn level(&self) -> WindowLevel {
        if self.shell.is_overlay() || self.session.always_on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        }
    }

    /// Whether there is a tray icon the user can see, so that the window may be hidden.
    fn tray_ready(&self) -> bool {
        self.tray.as_ref().is_some_and(Tray::is_ready)
    }

    /// Prints a failure message (from saving a file) to stderr.
    fn log(message: Option<String>) {
        if let Some(m) = message {
            eprintln!("petalstat: {m}");
        }
    }

    /// Saves what is pending, closes the overlay the tray started, and ends the event loop.
    fn quit(&mut self, event_loop: &ActiveEventLoop) {
        let message = self.shell.save_due(Instant::now(), true);
        Self::log(message);
        self.close_our_overlay();
        event_loop.exit();
    }

    /// "Show Overlay" in the tray: the overlay takes the window's place, as in the original's tray. It runs as its
    /// own `--overlay` process (one at a time: if one is already open, the new one leaves at once); the window waits
    /// in the tray. Showing the window again closes the overlay.
    fn show_overlay(&mut self) {
        if self.overlay_is_open() {
            self.minimize_to_tray();
            return;
        }
        // Its own output goes nowhere: holding the window's (a pipe, when a script started the window) would keep
        // whoever reads it waiting until the overlay closes.
        let started = platform::own_exe().and_then(|exe| {
            std::process::Command::new(&exe)
                .arg("--overlay")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|source| crate::error::Error::Io { path: exe, source })
        });
        match started {
            Ok(child) => {
                self.overlay = Some(child);
                self.minimize_to_tray();
            }
            Err(e) => eprintln!("petalstat: overlay: {e}"),
        }
    }

    /// Whether the overlay the tray started is still running (it may have been closed with Esc, or left at once
    /// because another overlay was open).
    fn overlay_is_open(&mut self) -> bool {
        self.overlay
            .as_mut()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
    }

    /// Asks the overlay the tray started to close (it saves its place and size first). Others are left alone.
    fn close_our_overlay(&mut self) {
        if self.overlay_is_open()
            && let Err(e) = self.session.platform.close_overlay()
        {
            eprintln!("petalstat: overlay: {e}");
        }
        if let Some(child) = self.overlay.take() {
            forget(child);
        }
    }

    /// A left press: the overlay is dragged from anywhere, the normal window has its menu and resize grip.
    fn pressed(&mut self, event_loop: &ActiveEventLoop) {
        if !self.shell.is_overlay() {
            self.menu_pressed(event_loop);
        } else if !desktop::SYSTEM_DRAG {
            self.shell.pressed();
        } else if self.shell.hold()
            && let (Some(g), Some(desktop)) = (&self.gfx, &mut self.desktop)
            && !desktop.grab(&g.window, Grip::Move)
            && let Err(e) = g.window.drag_window()
        {
            eprintln!("petalstat: overlay: {e}");
        }
    }

    /// The menu and the resize grip are the only things to click in the normal window.
    fn menu_pressed(&mut self, event_loop: &ActiveEventLoop) {
        let (Some((x, y)), Some(g)) = (self.cursor, &self.gfx) else {
            return;
        };
        let size = (g.config.width as f32, g.config.height as f32);
        let state = menu::State {
            themes: &self.themes,
            current: self.session.theme.id(),
            tray: self.tray_ready(),
            startup: self.startup,
            always_on_top: self.session.always_on_top,
        };
        let action = self.menu.press(x, y, size, &state);
        match action {
            Action::None => {}
            Action::ChooseTheme(id) => {
                // A click in the menu overrides a `--theme` pin, as in the original.
                self.theme_pinned = false;
                self.session.set_theme(&id);
                let saved = self.session.theme.id();
                self.save("theme", saved);
            }
            Action::Quit => self.quit(event_loop),
            Action::MinimizeToTray => self.minimize_to_tray(),
            Action::ToggleAlwaysOnTop => self.key('a'),
            Action::ToggleStartup => self.toggle_startup(),
            Action::StartResize => {
                if !self
                    .desktop
                    .as_mut()
                    .is_some_and(|desktop| desktop.grab(&g.window, Grip::Resize))
                {
                    let _ = g
                        .window
                        .drag_resize_window(winit::window::ResizeDirection::SouthEast);
                }
            }
        }
    }

    /// Saves a captured frame as `petalstat-YYYYMMDD-HHMMSS.png` in the folder `PetalStat` in Pictures and says where.
    /// `None` means the frame was not drawn (the surface was busy): try again with the next one.
    fn finish_screenshot(&mut self, frame: Option<Frame>) {
        let Some(frame) = frame else {
            self.screenshot_pending = true;
            return;
        };
        let platform = &self.session.platform;
        let saved = platform.screenshots_dir().and_then(|dir| {
            let name = platform.local_time()?.screenshot_name();
            std::fs::create_dir_all(&dir)
                .map_err(|e| crate::error::Error::Sensor(format!("{}: {e}", dir.display())))?;
            let path = dir.join(name);
            save_png(&frame, &path)
                .map(|()| path)
                .map_err(crate::error::Error::Sensor)
        });
        match saved {
            Ok(path) => println!("saved {}", path.display()),
            Err(e) => eprintln!("petalstat: screenshot: {e}"),
        }
    }

    /// Draws a frame now rather than at the next request for one, where that is possible.
    fn draw_early(&mut self, event_loop: &ActiveEventLoop) {
        if self.desktop.as_ref().is_some_and(Desktop::draws_any_time)
            && let Err(e) = self.draw_one_frame()
        {
            self.error = Some(e);
            event_loop.exit();
        }
    }

    /// Draws the first frame while the window is still hidden, then shows it, so there is no blank flash.
    fn show_first_frame(&mut self, event_loop: &ActiveEventLoop) {
        self.draw_early(event_loop);
        if self.error.is_some() {
            return;
        }
        crate::timing::mark("first frame drawn");
        let level = self.level();
        if let (Some(g), Some(desktop)) = (&self.gfx, &mut self.desktop) {
            desktop.show(&g.window, level);
        }
        crate::timing::mark("window shown");
    }

    /// Ends the wait of a start in the tray, once the tray is there or has taken too long.
    fn check_awaited_tray(&mut self, event_loop: &ActiveEventLoop) {
        let Some(until) = self.tray_awaited else { return };
        if self.tray_ready() {
            self.tray_awaited = None;
        } else if Instant::now() >= until {
            self.start_without_tray(event_loop);
        }
    }

    /// The app was started in the tray, but there is none: the window opens, minimised where that is not sent to the
    /// tray in turn.
    fn start_without_tray(&mut self, event_loop: &ActiveEventLoop) {
        self.tray_awaited = None;
        self.note(|unseen| unseen.in_tray = false);
        self.show_first_frame(event_loop);
        if desktop::STARTS_MINIMISED
            && let Some(g) = &self.gfx
        {
            g.window.set_minimized(true);
        }
    }

    /// Draws and presents one frame now, and saves a screenshot if one was asked for.
    fn draw_one_frame(&mut self) -> Result<(), String> {
        let capture = std::mem::take(&mut self.screenshot_pending);
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame);
        self.last_frame = now;
        let tray = self.tray_ready();
        let Some(g) = self.gfx.as_mut() else {
            return Ok(());
        };
        let state = menu::State {
            themes: &self.themes,
            current: self.session.theme.id(),
            tray,
            startup: self.startup,
            always_on_top: self.session.always_on_top,
        };
        let ui = (!self.shell.is_overlay()).then_some(Ui {
            menu: &self.menu,
            state,
            cursor: self.cursor,
        });
        let frame = g.render(&mut self.session, elapsed, ui, capture)?;
        self.count_frame();
        if capture {
            self.finish_screenshot(frame);
        }
        Ok(())
    }

    /// Turns the start at login on or off and says what happened in the menu.
    fn toggle_startup(&mut self) {
        let Some(current) = self.startup else { return };
        let platform = &self.session.platform;
        match platform.set_startup(!current) {
            Ok(()) => {
                self.startup = platform.startup_enabled().ok().or(Some(!current));
                let on = self.startup == Some(true);
                self.menu.status = String::from(menu::STARTUP[if on { 1 } else { 2 }]);
            }
            Err(e) => {
                eprintln!("petalstat: {e}");
                self.menu.status = String::from(menu::STARTUP[3]);
            }
        }
    }

    /// Hides the window; only the tray icon is left. Without a tray the window stays where it is.
    fn minimize_to_tray(&mut self) {
        if !self.tray_ready() || self.shell.is_overlay() || self.unseen.in_tray {
            return;
        }
        if let (Some(g), Some(desktop)) = (&self.gfx, &mut self.desktop) {
            desktop.hide(&g.window);
        }
        self.note(|unseen| unseen.in_tray = true);
    }

    /// Brings the window back from the tray or from being minimised, and focuses it. The overlay the tray started
    /// gives way to it.
    fn restore_window(&mut self) {
        self.close_our_overlay();
        self.tray_awaited = None;
        let level = self.level();
        let (Some(g), Some(desktop)) = (&self.gfx, &mut self.desktop) else {
            return;
        };
        g.window.set_minimized(false);
        desktop.show(&g.window, level);
        desktop.focus(&g.window);
        self.note(|unseen| *unseen = Unseen::default());
    }

    /// Moves the (overlay) window by `(dx, dy)` pixels.
    fn move_window_by(&mut self, dx: i32, dy: i32) {
        let Some(g) = &self.gfx else { return };
        if let Ok(at) = g.window.outer_position() {
            let (x, y) = (at.x + dx, at.y + dy);
            g.window
                .set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
            self.shell.overlay_moved(x, y);
        }
    }

    fn apply_settings(&mut self, settings: &Settings) {
        // The overlay is always on top whatever the setting says.
        if !self.shell.is_overlay() {
            self.apply_always_on_top(settings.always_on_top);
        }
        if !self.theme_pinned {
            self.session.set_theme(&settings.theme);
        }
    }

    fn save(&mut self, key: &str, value: &str) {
        if let Some(store) = self.store.as_mut()
            && let Err(e) = store.save(key, value)
        {
            eprintln!("petalstat: {e}");
        }
    }

    fn key(&mut self, k: char) {
        match k {
            'h' => self.session.show_hud = !self.session.show_hud,
            's' => self.screenshot_pending = true,
            'p' | ' ' => self.session.paused = !self.session.paused,
            'n' => {
                let id = self.session.next_theme();
                self.save("theme", id);
            }
            'a' => {
                let on = !self.session.always_on_top;
                self.apply_always_on_top(on);
                self.save("alwaysOnTop", if on { "true" } else { "false" });
            }
            other => self.session.theme.key(other),
        }
    }

    /// Notes why the window cannot be seen, or that it can, and lets the sampler and the theme rest meanwhile.
    fn note(&mut self, change: impl FnOnce(&mut Unseen)) {
        change(&mut self.unseen);
        let hidden = self.unseen.any();
        if self.resting == hidden {
            return;
        }
        self.resting = hidden;
        self.session.sampler.set_background(hidden);
        self.session.theme.set_suspended(hidden);
        if !hidden {
            self.session.theme.resume();
            // Do not report a frame rate averaged over the hidden time.
            self.fps_since = Instant::now();
            self.fps_frames = 0;
        }
    }

    fn count_frame(&mut self) {
        self.fps_frames += 1;
        let elapsed = self.fps_since.elapsed();
        if elapsed >= FPS_WINDOW {
            self.session.fps = self.fps_frames as f32 / elapsed.as_secs_f32();
            self.fps_since = Instant::now();
            self.fps_frames = 0;
        }
    }

    fn resized(&mut self, event_loop: &ActiveEventLoop, width: u32, height: u32) {
        if let Some(g) = self.gfx.as_mut() {
            g.resize(width, height);
        }
        self.shell.resized(width, height, Instant::now());
        // Only Windows gives a minimised window no size.
        let minimised = width == 0 || height == 0;
        self.note(|unseen| unseen.minimised = minimised);
        // Minimising the window sends it to the tray, as in the original.
        if minimised {
            self.minimize_to_tray();
        }
        // Draw at the new size at once, so a resize or a maximise is not shown stretched or blank while the
        // next regular frame is waited for.
        if !self.unseen.any() {
            self.draw_early(event_loop);
        }
    }

    fn redraw(&mut self, event_loop: &ActiveEventLoop) {
        if self
            .desktop
            .as_mut()
            .is_some_and(|desktop| desktop.frame_due(Instant::now()))
        {
            self.note(|unseen| unseen.minimised = false);
        }
        if self.unseen.any() {
            return;
        }
        if let Err(e) = self.draw_one_frame() {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        // Ask for the next frame here too, not only in `about_to_wait`: while the title bar or the resize grip
        // is held, Windows runs its own message loop and `about_to_wait` is not called until the mouse is
        // released, but paint requests still arrive, so the animation keeps moving during a drag. (Repeated
        // requests merge into one; the frame rate stays at the display's, set by vsync.)
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }
}

/// Lets a process that was asked to close go its way.
fn forget(child: std::process::Child) {
    // Unix keeps what is left of a finished process until its parent has asked how it ended.
    #[cfg(unix)]
    {
        let mut child = child;
        let _ = std::thread::Builder::new()
            .name("overlay-end".into())
            .spawn(move || child.wait());
    }
    #[cfg(not(unix))]
    drop(child);
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        // `--start-minimized` starts in the tray: the window stays hidden until we know the tray icon exists.
        let start_in_tray = self.start_minimized && !self.shell.is_overlay();
        if let Some(screen) = desktop::screen(event_loop) {
            self.shell.use_screen(screen);
        }
        // The monitor's scaling (1.0 = 100 %): a first launch opens 1280 x 820 logical units.
        let monitor = event_loop
            .primary_monitor()
            .or_else(|| event_loop.available_monitors().next());
        let dpi = monitor.map_or(1.0, |m| m.scale_factor());
        let attrs = self.shell.attributes(dpi).with_visible(false);
        crate::timing::mark("resumed: creating the window");
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(format!("window: {e}"));
                event_loop.exit();
                return;
            }
        };
        let overlay = self.shell.is_overlay();
        let desktop = Desktop::new(&window, overlay, &self.proxy);
        let can_hide = desktop.can_hide();
        self.desktop = Some(desktop);
        // The fonts were loaded on a thread of their own while the window and graphics started up.
        let fonts = self.fonts_job.take().and_then(|job| job.join().ok());
        match Gfx::new(window, fonts) {
            Ok(g) => self.gfx = Some(g),
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
                return;
            }
        }
        // The window was created hidden. It is shown only once its first frame is on it: before that, Windows
        // paints a new window white, and setting up graphics and fonts takes a moment.
        if !overlay && can_hide {
            // The tray is created now that the event loop is running. A missing tray is not fatal: the window
            // simply has no "Minimize to tray", and a `--start-minimized` start shows the window instead.
            match Tray::new(&self.themes, &self.proxy) {
                Ok(tray) => self.tray = Some(tray),
                Err(e) => eprintln!("petalstat: {e}"),
            }
        }
        if !start_in_tray {
            self.show_first_frame(event_loop);
        } else if self.tray.is_some() {
            self.note(|unseen| unseen.in_tray = true);
            self.tray_awaited = Some(Instant::now() + TRAY_PATIENCE);
        } else {
            self.start_without_tray(event_loop);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Show => self.restore_window(),
            UserEvent::ShowOverlay => self.show_overlay(),
            UserEvent::Theme(id) => {
                self.theme_pinned = false;
                self.session.set_theme(&id);
                let saved = self.session.theme.id();
                self.save("theme", saved);
                // While the overlay stands in for the window, it follows the saved theme; the window stays put.
                if !self.overlay_is_open() {
                    self.restore_window();
                }
            }
            UserEvent::Preferences => {
                self.menu.show_preferences();
                self.restore_window();
            }
            UserEvent::Minimize => self.minimize_to_tray(),
            UserEvent::Quit => self.quit(event_loop),
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => self.quit(event_loop),
            WindowEvent::Resized(size) => self.resized(event_loop, size.width, size.height),
            WindowEvent::Moved(at) => self.shell.moved(at.x, at.y, Instant::now()),
            WindowEvent::Occluded(occluded) => self.note(|unseen| unseen.covered = occluded),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some((position.x as f32, position.y as f32));
                if let Some((dx, dy)) = self.shell.cursor_moved(position.x, position.y) {
                    self.move_window_by(dx, dy);
                }
                if let (Some(g), Some(desktop)) = (&self.gfx, &mut self.desktop) {
                    desktop.follow(&g.window);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => self.pressed(event_loop),
                ElementState::Released => {
                    if let Some(desktop) = &mut self.desktop {
                        desktop.let_go();
                    }
                    if self.shell.released() {
                        Self::log(self.shell.save_overlay());
                    }
                }
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let notches = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => Shell::pixels_to_notches(p.y),
                };
                if let Some(size) = self.shell.wheel(notches) {
                    if let Some(g) = &self.gfx {
                        let _ = g
                            .window
                            .request_inner_size(winit::dpi::PhysicalSize::new(size, size));
                    }
                    Self::log(self.shell.save_overlay());
                }
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed && !event.repeat =>
            {
                match &event.logical_key {
                    // Esc closes an open menu first; otherwise it closes the window (as in the original).
                    Key::Named(NamedKey::Escape) => {
                        if !self.menu.close() {
                            self.quit(event_loop);
                        }
                    }
                    // The overlay takes focus when it opens, often mid-typing at login, so it ignores keys, except N
                    // for switching theme (a stray N changes only the theme).
                    Key::Character(text) if self.shell.is_overlay() => {
                        if let Some(c) = text.chars().next().map(|c| c.to_ascii_lowercase())
                            && Shell::overlay_accepts(c)
                        {
                            self.key(c);
                        }
                    }
                    _ if self.shell.is_overlay() => {}
                    Key::Named(NamedKey::Space) => self.key(' '),
                    Key::Character(text) => {
                        if let Some(c) = text.chars().next() {
                            self.key(c.to_ascii_lowercase());
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => self.redraw(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self
            .exit_after
            .is_some_and(|limit| self.started.elapsed() >= limit)
        {
            self.quit(event_loop);
            return;
        }
        if let Some(settings) = self.store.as_mut().and_then(|s| s.poll(Instant::now())) {
            self.apply_settings(&settings);
        }
        if let Some(log) = self.memlog.as_mut() {
            let platform = &self.session.platform;
            log.tick(Instant::now(), || platform.handle_count().ok());
        }
        // Test hook: press `S` once after this many seconds (no synthetic input is ever sent to the desktop).
        if self
            .auto_screenshot
            .is_some_and(|at| self.started.elapsed() >= at)
        {
            self.auto_screenshot = None;
            self.screenshot_pending = true;
        }
        let message = self.shell.save_due(Instant::now(), false);
        Self::log(message);
        self.check_awaited_tray(event_loop);
        if let (Some(g), Some(desktop)) = (&self.gfx, &mut self.desktop)
            && let Some(minimised) = desktop.unseen(&g.window, Instant::now())
        {
            self.note(|unseen| unseen.minimised = minimised);
        }
        // With nothing to draw it is enough to wake up a few times a second, for the settings file and the exit guard.
        let hidden = self.unseen.any();
        event_loop.set_control_flow(if hidden || desktop::FRAMES_WAKE {
            ControlFlow::WaitUntil(Instant::now() + IDLE_WAIT)
        } else {
            ControlFlow::Poll
        });
        if !hidden && let Some(g) = self.gfx.as_ref() {
            g.window.request_redraw();
        }
    }

    /// The last event, also when it was not [`App::quit`] that ended the app: Cmd+Q on macOS does it without asking.
    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        let message = self.shell.save_due(Instant::now(), true);
        Self::log(message);
        self.close_our_overlay();
    }
}

/// One try at opening the graphics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Attempt {
    backends: wgpu::Backends,
    /// Take an adapter that lets the processor do the drawing, if there is no other.
    software: bool,
}

/// The sets of graphics backends to try, in order. Probing more backends costs start-up time (OpenGL about half a
/// second), so the one that suits the system best comes first, alone, and the wider sets are only for machines where
/// it fails: Vulkan (the quickest to start) on Windows and Linux, Metal on macOS.
///
/// A single backend can be forced with `CPU_BLOOM_BACKEND` (`dx12`, `vulkan`, `metal`, `gl`, `all`).
fn backend_attempts() -> Vec<Attempt> {
    let wanted = std::env::var("CPU_BLOOM_BACKEND").ok();
    attempts_for(wanted.as_deref())
}

fn attempts_for(wanted: Option<&str>) -> Vec<Attempt> {
    use wgpu::Backends;
    let any = |backends| Attempt {
        backends,
        software: true,
    };
    let hardware = |backends| Attempt {
        backends,
        software: false,
    };
    match wanted {
        Some("dx12") => vec![any(Backends::DX12)],
        Some("vulkan") => vec![any(Backends::VULKAN)],
        Some("metal") => vec![any(Backends::METAL)],
        Some("gl") => vec![any(Backends::GL)],
        Some("all") => vec![any(Backends::all())],
        // Linux often has a Vulkan driver that draws with the processor. An older graphics card without Vulkan is
        // much faster than that with OpenGL.
        _ if cfg!(target_os = "linux") => vec![
            hardware(Backends::VULKAN),
            hardware(Backends::GL),
            any(Backends::all()),
        ],
        _ if cfg!(target_os = "macos") => vec![any(Backends::METAL), any(Backends::all())],
        _ => vec![
            any(Backends::VULKAN),
            any(Backends::PRIMARY),
            any(Backends::all()),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_seen_only_if_nothing_hides_it() {
        assert!(!Unseen::default().any());
        for unseen in [
            Unseen {
                in_tray: true,
                ..Unseen::default()
            },
            Unseen {
                minimised: true,
                ..Unseen::default()
            },
            Unseen {
                covered: true,
                ..Unseen::default()
            },
        ] {
            assert!(unseen.any(), "{unseen:?}");
        }
    }

    #[test]
    fn frames_wait_for_the_display_unless_the_desktop_asks_for_each() {
        use wgpu::PresentMode::{Fifo, Immediate, Mailbox};
        assert_eq!(present_mode(false, &[Immediate, Mailbox, Fifo]), Fifo);
        assert_eq!(present_mode(true, &[Immediate, Mailbox, Fifo]), Mailbox);
        assert_eq!(present_mode(true, &[Immediate, Fifo]), Fifo, "not supported");
    }

    #[test]
    fn a_named_backend_is_the_only_one_tried_and_otherwise_all_are_in_the_end() {
        for (name, backends) in [
            ("dx12", wgpu::Backends::DX12),
            ("vulkan", wgpu::Backends::VULKAN),
            ("metal", wgpu::Backends::METAL),
            ("gl", wgpu::Backends::GL),
        ] {
            let attempts = attempts_for(Some(name));
            assert_eq!(attempts.len(), 1, "{name}");
            assert!(attempts[0].backends == backends && attempts[0].software, "{name}");
        }
        for wanted in [None, Some("typo")] {
            let attempts = attempts_for(wanted);
            let last = attempts.last().unwrap();
            assert!(last.backends == wgpu::Backends::all() && last.software);
        }
    }
}
