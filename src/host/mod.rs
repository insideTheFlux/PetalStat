//! The window: winit events, the wgpu surface, keys, the settings file and the HUD.

use crate::cli::Options;
use crate::offscreen::{Frame, save_png};
use crate::platform::{self, Claim};
use crate::render::{self, Renderer, Target};
use crate::session::Session;
use crate::settings::{Settings, Store};
use crate::theme;
use menu::{Action, Menu};
use shell::Shell;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tray::{Tray, UserEvent};
use watcher::Watcher;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId, WindowLevel};

mod menu;
mod shell;
mod tray;
mod watcher;

pub use crate::color::{BACKGROUND_SRGB, hsb_to_rgb};

/// The fps figure is refreshed this often.
const FPS_WINDOW: Duration = Duration::from_millis(500);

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
    let event_loop = EventLoop::<UserEvent>::with_user_event()
        .build()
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
        hidden_in_tray: false,
        overlay: None,
        screenshot_pending: false,
        startup: if options.overlay {
            None
        } else {
            platform::current().startup_enabled().ok()
        },
        hidden: false,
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

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}

impl Gfx {
    /// Opens the graphics: Vulkan first (the quickest to start), then DirectX 12, then everything, until one works.
    /// `CPU_BLOOM_BACKEND` names a single choice instead.
    fn new(window: Arc<Window>, mut fonts: Option<crate::text::Fonts>) -> Result<Self, String> {
        let mut last = String::from("no graphics backend");
        for backends in backend_attempts() {
            match Self::open(&window, backends, &mut fonts) {
                Ok(gfx) => return Ok(gfx),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn open(
        window: &Arc<Window>,
        backends: wgpu::Backends,
        fonts: &mut Option<crate::text::Fonts>,
    ) -> Result<Self, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        descriptor.backends = backends;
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
        // Wait for the display's refresh, as the original does. wgpu's default takes the first mode the driver
        // lists, which for DirectX 12 here was not one that waits: hundreds of frames a second for the same picture.
        // Fifo is the one mode every backend supports.
        config.present_mode = wgpu::PresentMode::Fifo;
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
    /// The window is hidden to the tray (not just minimised).
    hidden_in_tray: bool,
    /// The overlay process the tray's "Show Overlay" started. Only this one is closed when the window comes back or
    /// the app quits; an overlay started any other way is left alone.
    overlay: Option<std::process::Child>,
    /// `S` was pressed: the next frame is saved as a picture.
    screenshot_pending: bool,
    /// "Start with Windows" is on; `None` when it cannot be changed.
    startup: Option<bool>,
    /// Minimised or fully covered: nothing is drawn and the sampler slows down.
    hidden: bool,
    gfx: Option<Gfx>,
    error: Option<String>,
}

impl App {
    fn apply_always_on_top(&mut self, on: bool) {
        self.session.always_on_top = on;
        if let Some(g) = &self.gfx {
            g.window.set_window_level(if on {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            });
        }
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
        let started = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .arg("--overlay")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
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
        self.overlay = None;
    }

    /// A left press: the menu and the resize grip are the only things to click in the normal window.
    fn menu_pressed(&mut self, event_loop: &ActiveEventLoop) {
        if self.shell.is_overlay() {
            return;
        }
        let (Some((x, y)), Some(g)) = (self.cursor, &self.gfx) else {
            return;
        };
        let size = (g.config.width as f32, g.config.height as f32);
        let state = menu::State {
            themes: &self.themes,
            current: self.session.theme.id(),
            tray: self.tray.is_some(),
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
                let _ = g
                    .window
                    .drag_resize_window(winit::window::ResizeDirection::SouthEast);
            }
        }
    }

    /// Saves a captured frame as `Pictures\PetalStat\petalstat-YYYYMMDD-HHMMSS.png` and says where.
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

    /// Draws the first frame while the window is still hidden, then shows it, so there is no blank flash.
    fn show_first_frame(&mut self, event_loop: &ActiveEventLoop) {
        if let Err(e) = self.draw_one_frame() {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        crate::timing::mark("first frame drawn");
        if let Some(g) = &self.gfx {
            g.window.set_visible(true);
        }
        crate::timing::mark("window shown");
    }

    /// Draws and presents one frame now, and saves a screenshot if one was asked for.
    fn draw_one_frame(&mut self) -> Result<(), String> {
        let capture = std::mem::take(&mut self.screenshot_pending);
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_frame);
        self.last_frame = now;
        let Some(g) = self.gfx.as_mut() else {
            return Ok(());
        };
        let state = menu::State {
            themes: &self.themes,
            current: self.session.theme.id(),
            tray: self.tray.is_some(),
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
    /// Turns "Start with Windows" on or off and says what happened in the menu.
    fn toggle_startup(&mut self) {
        let Some(current) = self.startup else { return };
        let platform = &self.session.platform;
        match platform.set_startup(!current) {
            Ok(()) => {
                self.startup = platform.startup_enabled().ok().or(Some(!current));
                self.menu.status = String::from(if self.startup == Some(true) {
                    "Starts in tray at Windows login"
                } else {
                    "Windows startup is off"
                });
            }
            Err(e) => {
                eprintln!("petalstat: {e}");
                self.menu.status = String::from("Could not update Windows startup");
            }
        }
    }

    /// Hides the window; only the tray icon is left. Without a tray the window stays where it is.
    fn minimize_to_tray(&mut self) {
        if self.tray.is_none() || self.shell.is_overlay() || self.hidden_in_tray {
            return;
        }
        if let Some(g) = &self.gfx {
            g.window.set_visible(false);
        }
        self.hidden_in_tray = true;
        self.set_hidden(true);
    }

    /// Brings the window back from the tray or from being minimised, and focuses it. The overlay the tray started
    /// gives way to it.
    fn restore_window(&mut self) {
        self.close_our_overlay();
        let Some(g) = &self.gfx else { return };
        g.window.set_minimized(false);
        g.window.set_visible(true);
        g.window.focus_window();
        self.hidden_in_tray = false;
        self.set_hidden(false);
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

    fn set_hidden(&mut self, hidden: bool) {
        if self.hidden == hidden {
            return;
        }
        self.hidden = hidden;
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
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        // `--start-minimized` starts in the tray: the window stays hidden until we know the tray icon exists.
        let start_in_tray = self.start_minimized && !self.shell.is_overlay();
        // The monitor's Windows scaling (1.0 = 100 %): a first launch opens 1280 x 820 logical units.
        let dpi = event_loop.primary_monitor().map_or(1.0, |m| m.scale_factor());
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
        let overlay = self.shell.is_overlay();
        if !overlay {
            // The tray is created now that the event loop is running. A missing tray is not fatal: the window
            // simply has no "Minimize to tray", and a `--start-minimized` start shows the window instead.
            match Tray::new(&self.themes, &self.proxy) {
                Ok(tray) => self.tray = Some(tray),
                Err(e) => eprintln!("petalstat: {e}"),
            }
        }
        if start_in_tray && self.tray.is_some() {
            self.minimize_to_tray();
        } else {
            self.show_first_frame(event_loop);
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
            WindowEvent::Resized(size) => {
                if let Some(g) = self.gfx.as_mut() {
                    g.resize(size.width, size.height);
                }
                self.shell.resized(size.width, size.height, Instant::now());
                let minimised = size.width == 0 || size.height == 0;
                self.set_hidden(minimised);
                // Minimising the window sends it to the tray, as in the original.
                if minimised && self.tray.is_some() {
                    self.minimize_to_tray();
                }
                // Draw at the new size at once, so a resize or a maximise is not shown stretched or blank while the
                // next regular frame is waited for.
                if !minimised
                    && !self.hidden
                    && !self.hidden_in_tray
                    && self.gfx.is_some()
                    && let Err(e) = self.draw_one_frame()
                {
                    self.error = Some(e);
                    event_loop.exit();
                }
            }
            WindowEvent::Moved(_) => {}
            WindowEvent::Occluded(occluded) => self.set_hidden(occluded),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some((position.x as f32, position.y as f32));
                if let Some((dx, dy)) = self.shell.cursor_moved(position.x, position.y) {
                    self.move_window_by(dx, dy);
                }
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => match state {
                ElementState::Pressed => {
                    self.shell.pressed();
                    self.menu_pressed(event_loop);
                }
                ElementState::Released => {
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
            WindowEvent::RedrawRequested => {
                if self.hidden {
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
                if !self.hidden_in_tray
                    && let Some(g) = &self.gfx
                {
                    g.window.request_redraw();
                }
            }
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
        if self.hidden {
            // Nothing to draw: wake up a few times a second for the settings file and the exit guard.
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(250),
            ));
        } else {
            event_loop.set_control_flow(ControlFlow::Poll);
            if let Some(g) = self.gfx.as_ref() {
                g.window.request_redraw();
            }
        }
    }
}

/// The sets of graphics backends to try, in order. Probing more backends costs start-up time (OpenGL about half a
/// second), so Vulkan alone comes first and the wider sets are only for machines where it fails. A single backend
/// can be forced with `CPU_BLOOM_BACKEND` (`dx12`, `vulkan`, `gl`, `all`).
fn backend_attempts() -> Vec<wgpu::Backends> {
    match std::env::var("CPU_BLOOM_BACKEND").as_deref() {
        Ok("dx12") => vec![wgpu::Backends::DX12],
        Ok("vulkan") => vec![wgpu::Backends::VULKAN],
        Ok("gl") => vec![wgpu::Backends::GL],
        Ok("all") => vec![wgpu::Backends::all()],
        _ => vec![
            wgpu::Backends::VULKAN,
            wgpu::Backends::PRIMARY,
            wgpu::Backends::all(),
        ],
    }
}
