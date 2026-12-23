//! Opens the window, feeds it input, and draws exactly as often as something moves.
use crate::geom::{Vec2, vec2};
use crate::{
    input::{Button, Event, KeyPress, Mods},
    motion::ScrollPhase,
    platform::{self, Native},
    render::{Gpu, GpuError, Output, Renderer},
    scene::Scene,
    text::TextSystem,
    ui::{Ui, WindowCommand},
};
use std::{
    sync::Arc,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy},
    keyboard::PhysicalKey,
    monitor::MonitorHandle,
    window::{Window, WindowId},
};

/// The program behind the window.
pub trait App {
    /// Describes the interface. Called when something changed or moves, never otherwise. It may
    /// run more than once for one picture, so do lasting work only in answer to events.
    fn ui(&mut self, ui: &mut Ui, gfx: &mut Renderer);
    /// What the last frame cost.
    fn frame_done(&mut self, _: &FrameInfo) {}
    /// The GPU was lost, as happens when a driver is updated, and started again. Register shaders
    /// and make images again, in the same order as the first time.
    fn graphics_reset(&mut self, _: &mut Renderer) {}
    /// Somebody called [`Waker::wake`]. Also while the window is hidden and nothing is drawn.
    fn woken(&mut self) {}
    /// The window got the keyboard or lost it. Also when it is covered and nothing is drawn: end
    /// here what must last only as long as something is held down.
    fn focused(&mut self, _: bool) {}
    /// The window was hidden or minimised, or is back. Another window in front of it does not count, because only
    /// macOS tells that. A window that starts hidden is not reported.
    fn in_sight(&mut self, _: bool) {}
    /// Return false to stay open.
    fn closing(&mut self) -> bool {
        true
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub title: String,
    pub size: (f32, f32),
    pub min_size: (f32, f32),
    /// Top left corner on the desktop; centred by the system when absent.
    pub position: Option<(f64, f64)>,
    /// Open on the first display whose description contains this. Descriptions look like
    /// `Monitor #1 3024x1964 at 120 Hz, scale 2`.
    pub display: Option<String>,
    /// Do not come to the front or show in the Dock: for measurements while someone is working.
    pub quiet: bool,
    /// Whether to show no window until [`Waker::show`], as when the app starts together with the
    /// computer. Asked when the window would open, because macOS tells the reason only then.
    pub hidden: fn() -> bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            title: "Voice Changer".into(),
            size: (1240.0, 800.0),
            min_size: (820.0, 560.0),
            position: None,
            display: None,
            quiet: false,
            hidden: || false,
        }
    }
}

/// Where the time of one frame went, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    /// On the animation clock, in seconds.
    pub time: f64,
    /// From the start of drawing to handing it to the GPU, without waiting.
    pub cpu: f32,
    /// Describing, laying out and painting the interface; part of `cpu`.
    pub ui: f32,
    /// Waiting for a free picture to draw into.
    pub wait: f32,
    pub refresh: f32,
    pub instances: usize,
    /// More frames follow at once.
    pub moving: bool,
}

enum Message {
    Wake,
    Show,
    Hide,
    Quit,
    Access(accesskit_winit::Event),
}
impl From<accesskit_winit::Event> for Message {
    fn from(e: accesskit_winit::Event) -> Self {
        Message::Access(e)
    }
}

/// Makes the window draw from any thread, for example when a voice has finished loading.
#[derive(Clone)]
pub struct Waker(EventLoopProxy<Message>);
impl Waker {
    pub fn wake(&self) {
        let _ = self.0.send_event(Message::Wake);
    }
    /// Brings the window to the front, also when it is hidden or minimised.
    pub fn show(&self) {
        let _ = self.0.send_event(Message::Show);
    }
    /// Takes the window off the screen. The app goes on, and nothing is drawn until [`Waker::show`].
    pub fn hide(&self) {
        let _ = self.0.send_event(Message::Hide);
    }
    /// Ends the app without asking [`App::closing`].
    pub fn quit(&self) {
        let _ = self.0.send_event(Message::Quit);
    }
}

type Build<P, A> = Box<dyn FnOnce(P, &mut Renderer, Waker) -> A>;

/// Runs the app until its window closes. `prepare` compiles shaders on another thread while the
/// window is being made; `build` then makes the app.
pub fn run<P: Send + 'static, A: App>(
    options: Options,
    prepare: impl FnOnce(&mut Gpu) -> P + Send + 'static,
    build: impl FnOnce(P, &mut Renderer, Waker) -> A + 'static,
) -> Result<(), Box<dyn std::error::Error>> {
    let gpu = std::thread::spawn(move || {
        Gpu::headless().map(|mut gpu| {
            let p = prepare(&mut gpu);
            (gpu, p)
        })
    });
    let event_loop = platform::loop_builder::<Message>(options.quiet).build()?;
    let mut runner = Runner {
        proxy: event_loop.create_proxy(),
        options,
        start: Some((gpu, Box::new(build))),
        live: None,
        began: Instant::now(),
        error: None,
    };
    event_loop.run_app(&mut runner)?;
    match runner.error {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

type Start<P, A> = (JoinHandle<Result<(Gpu, P), GpuError>>, Build<P, A>);

struct Runner<P, A> {
    proxy: EventLoopProxy<Message>,
    options: Options,
    start: Option<Start<P, A>>,
    live: Option<Live<A>>,
    began: Instant,
    error: Option<Box<dyn std::error::Error>>,
}

struct Live<A> {
    // Dropped in this order: the surface before the window it draws on.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    output: Output,
    native: Option<Native>,
    access: accesskit_winit::Adapter,
    window: Arc<Window>,
    renderer: Renderer,
    ui: Ui,
    scene: Scene,
    app: A,
    clipboard: Option<arboard::Clipboard>,
    title: String,
    began: Instant,
    last: f64,
    mods: Mods,
    files: Vec<std::path::PathBuf>,
    hidden: bool,
    start_hidden: bool,
    shown: bool,
    /// As last told to the app.
    in_sight: bool,
    wake_at: Option<f64>,
    ime: bool,
    border: Option<crate::color::Color>,
    quit: bool,
    place: Option<LogicalPosition<f64>>,
    zoom: f64,
    min_size: (f32, f32),
    /// When the last frame was meant to be seen.
    aimed: f64,
    /// How often in a row drawing had to wait for a free picture.
    waits: u32,
    /// How often that was so lately.
    starved: f32,
}

impl<P, A: App> ApplicationHandler<Message> for Runner<P, A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((gpu, build)) = self.start.take() {
            match self.open(event_loop, gpu, build) {
                Ok(live) => {
                    self.live = Some(live);
                    if let Some(live) = &mut self.live {
                        live.draw(event_loop);
                    }
                }
                Err(e) => {
                    self.error = Some(e);
                    event_loop.exit();
                }
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, m: Message) {
        let Some(live) = &mut self.live else { return };
        match m {
            Message::Wake => {
                live.app.woken();
                live.redraw()
            }
            Message::Show => live.show(true),
            Message::Hide => live.show(false),
            Message::Quit => live.quit = true,
            Message::Access(e) => match e.window_event {
                accesskit_winit::WindowEvent::InitialTreeRequested => {
                    live.ui.set_access(true);
                    live.redraw();
                }
                accesskit_winit::WindowEvent::ActionRequested(r) => live.input(Event::Access(r)),
                accesskit_winit::WindowEvent::AccessibilityDeactivated => live.ui.set_access(false),
            },
        }
        // Here and not only in `about_to_wait`: on Windows the loop goes on waiting after that one, until the next message.
        // A hidden window gets none, and the app would never end.
        if live.quit {
            event_loop.exit()
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let Some(live) = &mut self.live {
            live.window_event(event_loop, event);
            if live.quit {
                event_loop.exit()
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some(live) = &mut self.live else { return };
        if live.quit {
            return event_loop.exit();
        }
        live.look_for_window();
        let now = live.now();
        event_loop.set_control_flow(match live.wake_at {
            Some(at) if at <= now => {
                live.wake_at = None;
                live.redraw();
                ControlFlow::Wait
            }
            Some(at) => ControlFlow::WaitUntil(Instant::now() + Duration::from_secs_f64(at - now)),
            None => ControlFlow::Wait,
        });
    }
}

impl<P, A: App> Runner<P, A> {
    fn open(
        &mut self,
        event_loop: &ActiveEventLoop,
        gpu: JoinHandle<Result<(Gpu, P), GpuError>>,
        build: Build<P, A>,
    ) -> Result<Live<A>, Box<dyn std::error::Error>> {
        let o = &self.options;
        let mut a = Window::default_attributes()
            .with_title(o.title.clone())
            .with_inner_size(LogicalSize::new(o.size.0, o.size.1))
            .with_min_inner_size(LogicalSize::new(o.min_size.0, o.min_size.1))
            // Shown once there is something in it.
            .with_visible(false)
            .with_active(!o.quiet);
        let wanted = |m: &MonitorHandle| o.display.as_ref().is_some_and(|d| describe(m).contains(d.as_str()));
        let found = event_loop.available_monitors().find(wanted);
        if found.is_none() && o.display.is_some() {
            let names: Vec<_> = event_loop.available_monitors().map(|m| describe(&m)).collect();
            log::warn!("no display like {:?} among {names:?}", o.display);
        }
        let mut place = o.position.map(|(x, y)| LogicalPosition::new(x, y));
        if let Some(m) = found {
            let (at, size, k) = (m.position().to_logical::<f64>(m.scale_factor()), m.size(), m.scale_factor());
            let left = (size.width as f64 / k - o.size.0 as f64) * 0.5;
            let top = (size.height as f64 / k - o.size.1 as f64) * 0.5;
            place = Some(LogicalPosition::new(at.x + left.max(0.0), at.y + top.max(0.0)));
        }
        if place.is_none()
            && let Some(m) = event_loop.primary_monitor()
        {
            let room = m.size().to_logical::<f64>(m.scale_factor());
            if let Some((size, at)) = fitting(o.size, o.min_size, (room.width, room.height)) {
                let corner = m.position().to_logical::<f64>(m.scale_factor());
                a = a.with_inner_size(LogicalSize::new(size.0, size.1));
                place = Some(LogicalPosition::new(corner.x + at.0, corner.y + at.1));
            }
        }
        if let Some(at) = place {
            a = a.with_position(at);
        }
        let window = Arc::new(event_loop.create_window(platform::window_attributes(a))?);
        let access = accesskit_winit::Adapter::with_event_loop_proxy(event_loop, &window, self.proxy.clone());
        let native = Native::new(&window);
        let (gpu, prepared) = gpu.join().map_err(|_| "the graphics thread stopped")??;
        let surface = gpu.instance.create_surface(window.clone())?;
        let (config, output) = configure(&surface, &gpu, window.inner_size())?;
        surface.configure(&gpu.device, &config);
        let mut renderer = Renderer::new(gpu);
        let app = build(prepared, &mut renderer, Waker(self.proxy.clone()));
        let mut ui = Ui::new(TextSystem::default());
        ui.reduced_motion = native.as_ref().is_some_and(Native::reduced_motion);
        let start_hidden = (o.hidden)();
        Ok(Live {
            surface,
            config,
            output,
            native,
            access,
            window,
            renderer,
            ui,
            scene: Scene::default(),
            app,
            clipboard: None,
            title: o.title.clone(),
            began: self.began,
            last: 0.0,
            mods: Mods::default(),
            files: Vec::new(),
            hidden: false,
            start_hidden,
            shown: false,
            in_sight: !start_hidden,
            wake_at: None,
            ime: false,
            border: None,
            quit: false,
            place,
            zoom: 1.0,
            min_size: o.min_size,
            aimed: -1.0,
            waits: 0,
            starved: 0.0,
        })
    }
}

/// Size and place of the first window on a display with less room than it wants, for example a laptop with 1920 x 1080 at
/// 150 %. The system would put it there all the same, with the lowest buttons behind the taskbar. `None`: there is room.
fn fitting(wanted: (f32, f32), min: (f32, f32), display: (f64, f64)) -> Option<((f64, f64), (f64, f64))> {
    // For the bar of the system, below or above, and a little air on all sides.
    const BAR: f64 = 48.0;
    const AIR: f64 = 16.0;
    let room = (display.0 - 2.0 * AIR, display.1 - BAR - 2.0 * AIR);
    if f64::from(wanted.0) <= room.0 && f64::from(wanted.1) <= room.1 {
        return None;
    }
    let size = (f64::from(wanted.0).min(room.0).max(min.0.into()), f64::from(wanted.1).min(room.1).max(min.1.into()));
    Some((size, (((display.0 - size.0) * 0.5).max(0.0), ((display.1 - BAR - size.1) * 0.5).max(0.0))))
}

/// How a display is named for [`Options::display`].
pub fn describe(m: &MonitorHandle) -> String {
    let (n, s, hz) = (m.name().unwrap_or_default(), m.size(), m.refresh_rate_millihertz().unwrap_or(0) / 1000);
    format!("{n} {}x{} at {hz} Hz, scale {}", s.width, s.height, m.scale_factor())
}

/// Picks the widest colours the window and its display can show.
fn configure(
    surface: &wgpu::Surface<'_>,
    gpu: &Gpu,
    size: PhysicalSize<u32>,
) -> Result<(wgpu::SurfaceConfiguration, Output), Box<dyn std::error::Error>> {
    use wgpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces, TextureFormat as F};
    let caps = surface.get_capabilities(&gpu.adapter);
    let mut config = surface
        .get_default_config(&gpu.adapter, size.width.max(1), size.height.max(1))
        .ok_or("no way to draw in this window")?;
    config.present_mode = wgpu::PresentMode::Fifo;
    config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
    // One frame ahead on Windows, where the swap chain itself paces us. Metal needs a spare.
    config.desired_maximum_frame_latency = if cfg!(windows) { 1 } else { 2 };
    let eight = [F::Bgra8Unorm, F::Rgba8Unorm].into_iter().find(|f| caps.formats.contains(f));
    if let Some(f) = eight.filter(|f| caps.color_spaces(*f).contains(Spaces::DISPLAY_P3)) {
        (config.format, config.color_space) = (f, Space::DisplayP3);
        return Ok((config, Output::DisplayP3));
    }
    // Windows in HDR mode composes in linear scRGB, where white has to be placed by hand.
    let hdr = surface.display_hdr_info(&gpu.adapter);
    let white = hdr.luminance.and_then(|l| l.sdr_white_nits);
    if hdr.coarse.and_then(|c| c.high_dynamic_range) == Some(true)
        && let Some(white) = white
        && caps.color_spaces(F::Rgba16Float).contains(Spaces::EXTENDED_SRGB_LINEAR)
    {
        (config.format, config.color_space) = (F::Rgba16Float, Space::ExtendedSrgbLinear);
        return Ok((config, Output::ScRgb(white / 80.0)));
    }
    config.format = eight.unwrap_or(config.format.remove_srgb_suffix());
    Ok((config, Output::Srgb))
}

impl<A: App> Live<A> {
    fn now(&self) -> f64 {
        self.began.elapsed().as_secs_f64()
    }
    /// Device pixels per pixel of the interface.
    fn scale(&self) -> f64 {
        self.window.scale_factor() * self.zoom
    }
    /// The window grows with its content if it would become too small for it.
    fn zoom(&mut self, k: f64) {
        self.zoom = k;
        let min = LogicalSize::new(self.min_size.0 as f64 * k, self.min_size.1 as f64 * k);
        self.window.set_min_inner_size(Some(min));
        let now = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        if now.width < min.width || now.height < min.height {
            let _ = self.window.request_inner_size(LogicalSize::new(now.width.max(min.width), now.height.max(min.height)));
        }
        self.redraw()
    }
    fn redraw(&mut self) {
        if !self.hidden {
            self.window.request_redraw()
        }
    }
    fn input(&mut self, e: Event) {
        let now = self.now();
        self.ui.tick(now);
        if self.ui.event(e) && !self.ui_running() {
            self.redraw()
        }
        if let Some(n) = &self.native {
            n.over_control(self.ui.over_control())
        }
        self.commands()
    }
    fn show(&mut self, on: bool) {
        self.hidden = !on;
        self.window.set_visible(on);
        if on {
            self.window.set_minimized(false);
            self.window.focus_window();
            self.redraw()
        } else if let Some(n) = &mut self.native {
            n.run(false)
        }
    }
    /// Neither system reports every way in which a window goes and comes, so this asks.
    fn look_for_window(&mut self) {
        let there = self.window.is_visible() != Some(false) && self.window.is_minimized() != Some(true);
        // Before the first picture it is not there yet.
        if self.shown && there != self.in_sight {
            self.in_sight = there;
            self.app.in_sight(there)
        }
    }
    /// The display's clock is already asking for frames.
    fn ui_running(&self) -> bool {
        cfg!(target_os = "macos") && self.ui.is_moving()
    }

    fn resize(&mut self) {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        if (self.config.width, self.config.height) != (size.width, size.height) {
            (self.config.width, self.config.height) = (size.width, size.height);
            self.surface.configure(&self.renderer.gpu.device, &self.config);
        }
    }

    /// Starts over with a new device after the old one was lost.
    fn restart_graphics(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let gpu = Gpu::headless()?;
        let surface = gpu.instance.create_surface(self.window.clone())?;
        (self.config, self.output) = configure(&surface, &gpu, self.window.inner_size())?;
        surface.configure(&gpu.device, &self.config);
        self.surface = surface;
        self.renderer = Renderer::new(gpu);
        self.app.graphics_reset(&mut self.renderer);
        Ok(())
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, e: WindowEvent) {
        self.access.process_event(&self.window, &e);
        let k = self.scale();
        let at = |p: PhysicalPosition<f64>| vec2((p.x / k) as f32, (p.y / k) as f32);
        match e {
            WindowEvent::RedrawRequested => self.draw(event_loop),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                self.resize();
                if let Some(n) = &self.native {
                    n.screen_changed();
                    if n.resizing() {
                        // Draw inside the system's own step, so edge and content move together.
                        n.sync_with_window(&self.surface, true);
                        return self.draw(event_loop);
                    }
                }
                self.redraw()
            }
            WindowEvent::Moved(_) => {
                if let Some(n) = &self.native {
                    n.screen_changed()
                }
            }
            WindowEvent::CloseRequested => {
                if self.app.closing() {
                    event_loop.exit()
                }
            }
            WindowEvent::Occluded(hidden) => {
                self.hidden = hidden;
                if hidden {
                    if let Some(n) = &mut self.native {
                        n.run(false)
                    }
                } else {
                    self.redraw()
                }
            }
            WindowEvent::Focused(on) => {
                if let Some(n) = &self.native {
                    self.ui.reduced_motion = n.reduced_motion()
                }
                self.app.focused(on);
                self.input(Event::WindowFocus(on))
            }
            WindowEvent::ThemeChanged(_) => self.redraw(),
            WindowEvent::CursorMoved { position, .. } => self.input(Event::Move(at(position))),
            WindowEvent::CursorLeft { .. } => self.input(Event::Leave),
            WindowEvent::MouseInput { state, button, .. } => {
                let b = match button {
                    MouseButton::Left => Button::Primary,
                    MouseButton::Right => Button::Secondary,
                    MouseButton::Middle => Button::Middle,
                    _ => return,
                };
                self.input(if state == ElementState::Pressed { Event::Down(b) } else { Event::Up(b) })
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                let phase = match phase {
                    TouchPhase::Started => ScrollPhase::Begin,
                    TouchPhase::Moved => ScrollPhase::Move,
                    TouchPhase::Ended | TouchPhase::Cancelled => ScrollPhase::End,
                };
                self.input(match delta {
                    MouseScrollDelta::PixelDelta(d) => Event::Scroll(-at(d), phase),
                    MouseScrollDelta::LineDelta(x, y) => Event::Wheel(vec2(-x, -y)),
                })
            }
            WindowEvent::Touch(t) => {
                self.input(Event::Move(at(t.location)));
                match t.phase {
                    TouchPhase::Started => self.input(Event::Down(Button::Primary)),
                    TouchPhase::Moved => {}
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        self.input(Event::Up(Button::Primary));
                        self.input(Event::Leave)
                    }
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.mods = Mods { shift: s.shift_key(), ctrl: s.control_key(), alt: s.alt_key(), logo: s.super_key() };
                self.input(Event::Mods(self.mods));
                self.redraw();
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                let code = if let PhysicalKey::Code(c) = event.physical_key { Some(c) } else { None };
                let text = event.text.map(|t| t.to_string());
                let k = KeyPress { key: event.logical_key, code, mods: self.mods, repeat: event.repeat, text };
                self.input(if event.state == ElementState::Pressed { Event::Key(k) } else { Event::KeyUp(k) })
            }
            WindowEvent::Ime(Ime::Preedit(s, c)) => self.input(Event::Preedit(s, c)),
            WindowEvent::Ime(Ime::Commit(s)) => self.input(Event::Commit(s)),
            WindowEvent::HoveredFile(f) => {
                self.files.push(f);
                self.locate_pointer();
                self.input(Event::FilesOver(self.files.clone()));
            }
            WindowEvent::HoveredFileCancelled => {
                self.files.clear();
                self.input(Event::FilesGone)
            }
            WindowEvent::DroppedFile(f) => {
                self.locate_pointer();
                self.files.clear();
                self.input(Event::FileDrop(f))
            }
            _ => {}
        }
    }

    /// No pointer events arrive while another program drags files over us.
    fn locate_pointer(&mut self) {
        if let Some(p) = self.native.as_ref().and_then(Native::pointer) {
            self.ui.event(Event::Move(p * (1.0 / self.zoom as f32)));
        }
    }

    fn commands(&mut self) {
        for c in self.ui.take_commands() {
            match c {
                WindowCommand::Minimize => self.window.set_minimized(true),
                WindowCommand::ToggleMaximize => self.window.set_maximized(!self.window.is_maximized()),
                WindowCommand::Close => self.quit = self.app.closing(),
                WindowCommand::Drag => {
                    let _ = self.window.drag_window();
                }
                WindowCommand::Zoom(k) => self.zoom(k as f64),
                WindowCommand::Title(t) => {
                    self.window.set_title(&t);
                    self.title = t;
                }
                WindowCommand::Copy(s) => {
                    if self.clipboard.is_none() {
                        self.clipboard = arboard::Clipboard::new().ok()
                    }
                    if let Some(c) = &mut self.clipboard {
                        let _ = c.set_text(s);
                    }
                }
                WindowCommand::Paste => {
                    if self.clipboard.is_none() {
                        self.clipboard = arboard::Clipboard::new().ok()
                    }
                    if let Some(s) = self.clipboard.as_mut().and_then(|c| c.get_text().ok()) {
                        self.ui.event(Event::Commit(s));
                        self.redraw();
                    }
                }
            }
        }
    }

    /// The moment the frame about to be drawn will be seen, and the time between refreshes.
    fn clock(&mut self) -> (f64, f64) {
        let now = self.now();
        let native = self.native.as_ref();
        let (now, period) = match native.and_then(Native::frame_time) {
            Some((ahead, period)) if !native.is_some_and(Native::capped) => {
                self.last = (now + ahead).max(self.last);
                return (self.last, period);
            }
            Some((ahead, period)) => (now + ahead, period),
            None => {
                let hz = self.window.current_monitor().and_then(|m| m.refresh_rate_millihertz()).unwrap_or(60_000);
                (now, 1000.0 / hz as f64)
            }
        };
        // Snap to whole refreshes, so that scheduling noise does not reach the motion, and drift
        // slowly towards the real time.
        let next = self.last + ((now - self.last) / period).round().max(1.0) * period;
        self.last = if (next - now).abs() < 1.5 * period { next + (now - next) * 0.08 } else { now };
        (self.last, period)
    }

    fn draw(&mut self, _: &ActiveEventLoop) {
        let size = self.window.inner_size();
        if (self.hidden && self.shown) || size.width == 0 || size.height == 0 {
            // Minimised or covered. Becoming visible again brings an event, and with it a frame.
            return;
        }
        let begin = Instant::now();
        let now = self.now();
        self.resize();
        let (time, period) = self.clock();
        // The display clock ticks once per refresh, but the first frame of a movement does not
        // wait for it. Two pictures for one refresh would leave one queued for as long as the
        // movement lasts, showing everything a refresh late, so one of them is left out. The same
        // cure drains a queue that built up because the GPU was busy: the display has pictures in
        // hand, so nothing is seen of it.
        let ticking = self.native.as_ref().is_some_and(|n| n.frame_time().is_some() && !n.resizing());
        let target = if ticking { time } else { now + period };
        self.starved *= 0.98;
        if ticking && (target - self.aimed < 0.5 * period || self.waits >= 2) {
            if self.waits >= 2 {
                self.starved += 1.0;
            }
            self.waits = 0;
            // Over and over, on a display faster than 120 Hz: the system is not passing on every
            // refresh to windows. An even 120 looks better than two frames out of three.
            if self.starved > 8.0
                && let Some(n) = &mut self.native
            {
                self.starved = 0.0;
                n.cap(120.0);
            }
            return;
        }
        self.aimed = target;
        if self.renderer.gpu.is_lost()
            && let Err(e) = self.restart_graphics()
        {
            // The new driver may not be ready yet.
            log::error!("could not start the graphics again: {e}");
            self.wake_at = Some(now + 0.5);
            return;
        }
        let k = self.scale();
        let ui = &mut self.ui;
        ui.period = period as f32;
        (ui.scale, ui.zoom) = (k as f32, self.zoom as f32);
        ui.size = vec2(self.config.width as f32 / k as f32, self.config.height as f32 / k as f32);
        if let Some(n) = &self.native {
            let c = n.chrome(k);
            let z = self.zoom as f32;
            ui.chrome = crate::ui::Chrome { leading: c.leading / z, trailing: c.trailing / z, height: c.height / z, ..c };
            if !ui.files_over.is_empty() {
                // Keep following the drag; the system does not report its position.
                let p = n.pointer().map(|p| p * (1.0 / z));
                if p != ui.pointer {
                    ui.pointer = p
                }
                ui.animate()
            }
        }
        let (app, renderer) = (&mut self.app, &mut self.renderer);
        let wants = ui.run(time, &mut self.scene, &mut |ui| app.ui(ui, renderer));
        let built = Instant::now();
        self.wake_at = wants.at;

        use wgpu::CurrentSurfaceTexture as T;
        let mut frame = self.surface.get_current_texture();
        if matches!(frame, T::Outdated | T::Lost) {
            self.surface.configure(&self.renderer.gpu.device, &self.config);
            frame = self.surface.get_current_texture();
        }
        let waited = built.elapsed();
        self.waits = if waited.as_secs_f64() > 0.6 * period { self.waits + 1 } else { 0 };
        let presented = match frame {
            T::Success(f) | T::Suboptimal(f) => {
                let text = self.ui.text_system();
                self.renderer.render(&mut self.scene, text, time as f32 % 3600.0, &f.texture, self.output);
                self.window.pre_present_notify();
                self.renderer.gpu.queue.present(f);
                true
            }
            // Out of sight: the system says when we are back.
            _ => false,
        };
        let info = FrameInfo {
            time,
            cpu: (begin.elapsed() - waited).as_secs_f32() * 1e3,
            ui: (built - begin).as_secs_f32() * 1e3,
            wait: waited.as_secs_f32() * 1e3,
            refresh: period as f32 * 1e3,
            instances: self.scene.stats().0,
            moving: wants.frame,
        };
        if !self.shown {
            self.shown = true;
            log::info!("the first picture took {} ms", self.began.elapsed().as_millis());
            self.hidden = self.start_hidden;
            self.window.set_visible(!self.start_hidden);
            // macOS may bring a new window to the display in use; put it where it was asked to be.
            if let Some(at) = self.place.take() {
                self.window.set_outer_position(at)
            }
        }
        if let Some(n) = &mut self.native {
            if !n.resizing() {
                n.sync_with_window(&self.surface, false)
            }
            n.run(wants.frame && !self.hidden && (presented || cfg!(target_os = "macos")));
            if cfg!(windows) {
                n.set_drag_regions(&self.ui, k);
                let c = self.ui.theme.room;
                if self.border.is_none_or(|b| b != c) {
                    self.border = Some(c);
                    n.set_border(c)
                }
            }
        } else if wants.frame {
            self.window.request_redraw()
        }
        if wants.frame {
            self.scene.detail = self.renderer.govern(info.refresh)
        }
        if let Some(n) = &self.native {
            n.over_control(self.ui.over_control())
        }
        self.window.set_cursor(wants.cursor);
        if self.ime != wants.ime.is_some() {
            self.ime = wants.ime.is_some();
            self.window.set_ime_allowed(self.ime);
        }
        if let Some(r) = wants.ime {
            let size = Vec2 { x: r.w.max(1.0), y: r.h };
            self.window.set_ime_cursor_area(LogicalPosition::new(r.x, r.y), LogicalSize::new(size.x, size.y));
        }
        let (ui, title) = (&self.ui, &self.title);
        self.access.update_if_active(|| ui.access_tree(title));
        self.commands();
        self.app.frame_done(&info);
    }
}

#[cfg(test)]
mod tests {
    use super::fitting;

    #[test]
    fn the_first_window_fits_on_small_displays() {
        let (wanted, min) = ((1180.0, 760.0), (820.0, 560.0));
        assert_eq!(fitting(wanted, min, (1920.0, 1080.0)), None);
        assert_eq!(fitting(wanted, min, (1440.0, 900.0)), None);
        // 1920 x 1080 at 150 %, the usual laptop with Windows, and 1366 x 768.
        for display in [(1280.0, 720.0), (1366.0, 768.0), (1024.0, 768.0)] {
            let ((w, h), (x, y)) = fitting(wanted, min, display).expect("too large");
            assert!(x >= 0.0 && y >= 0.0 && x + w <= display.0 && y + h <= display.1 - 48.0, "{display:?}: {w} x {h} at {x}, {y}");
            assert!(w >= 820.0 && h >= 560.0);
        }
        // Never smaller than the content needs, even if it does not fit.
        assert_eq!(fitting(wanted, min, (800.0, 600.0)), Some(((820.0, 560.0), (0.0, 0.0))));
    }
}
