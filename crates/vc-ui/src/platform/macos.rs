//! macOS: the display's own clock drives frames, the traffic lights stay native, and resizing is
//! kept in step with the window's edge.
use crate::{geom::Vec2, geom::vec2, ui::Chrome};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::NSObject, sel,
};
use objc2_app_kit::{NSToolbar, NSView, NSWindow, NSWindowToolbarStyle, NSWorkspace};
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes, ns_string};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink, CAFrameRateRange};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::sync::Arc;
use winit::{
    event_loop::{EventLoop, EventLoopBuilder},
    platform::macos::{EventLoopBuilderExtMacOS, WindowAttributesExtMacOS},
    window::{Window, WindowAttributes},
};

pub fn loop_builder<T: 'static>(quiet: bool) -> EventLoopBuilder<T> {
    let mut b = EventLoop::with_user_event();
    if quiet {
        b.with_activate_ignoring_other_apps(false);
        b.with_activation_policy(winit::platform::macos::ActivationPolicy::Accessory);
    }
    b
}

pub fn window_attributes(a: WindowAttributes) -> WindowAttributes {
    a.with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
        .with_accepts_first_mouse(true)
}

struct Ticker {
    window: Arc<Window>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Ticker does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VcUiTicker"]
    #[ivars = Ticker]
    struct Tick;

    impl Tick {
        #[unsafe(method(tick:))]
        fn tick(&self, _link: &CADisplayLink) {
            self.ivars().window.request_redraw();
        }
    }
);

pub struct Native {
    window: Arc<Window>,
    view: Retained<NSView>,
    link: Retained<CADisplayLink>,
    running: bool,
    /// The most this display turned out to show, and the rate it claims.
    limit: Option<(f32, f32)>,
}

impl Native {
    pub fn new(window: &Arc<Window>) -> Option<Native> {
        let mtm = MainThreadMarker::new()?;
        let RawWindowHandle::AppKit(h) = window.window_handle().ok()?.as_raw() else { return None };
        // SAFETY: winit's view, alive as long as `window`, on the main thread.
        let view: Retained<NSView> = unsafe { Retained::retain(h.ns_view.as_ptr().cast()) }?;
        if let Some(w) = view.window() {
            // An empty toolbar makes the title bar tall and lets the system centre the traffic
            // lights in it, in every state of the window.
            let bar = NSToolbar::initWithIdentifier(NSToolbar::alloc(mtm), ns_string!("vc-ui"));
            w.setToolbar(Some(&bar));
            w.setToolbarStyle(NSWindowToolbarStyle::Unified);
        }
        let tick = Tick::alloc(mtm).set_ivars(Ticker { window: window.clone() });
        // SAFETY: plain NSObject initialiser.
        let tick: Retained<Tick> = unsafe { msg_send![super(tick), init] };
        // SAFETY: `tick:` exists on the target and takes the link. The link retains its target.
        let link = unsafe { view.displayLinkWithTarget_selector(&tick, sel!(tick:)) };
        link.setPaused(true);
        // SAFETY: the main run loop, in all its modes, so that menus and resizing do not stop it.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        let this = Native { window: window.clone(), view, link, running: false, limit: None };
        this.screen_changed();
        Some(this)
    }

    fn ns_window(&self) -> Option<Retained<NSWindow>> {
        self.view.window()
    }

    /// Ask for the display's full rate; without this ProMotion settles lower.
    pub fn screen_changed(&self) {
        let hz = self.ns_window().and_then(|w| w.screen()).map_or(60, |s| s.maximumFramesPerSecond()) as f32;
        let hz = match self.limit {
            Some((limit, of)) if of == hz => limit.min(hz),
            _ => hz,
        };
        if self.link.preferredFrameRateRange().maximum != hz {
            self.link.setPreferredFrameRateRange(CAFrameRateRange {
                minimum: hz.min(80.0),
                maximum: hz,
                preferred: hz,
            });
        }
    }

    /// Stay at or below this many frames a second for as long as the window is on this display.
    pub fn cap(&mut self, limit: f32) {
        let hz = self.ns_window().and_then(|w| w.screen()).map_or(60, |s| s.maximumFramesPerSecond()) as f32;
        self.limit = Some((limit, hz));
        self.screen_changed();
    }

    pub fn capped(&self) -> bool {
        self.limit.is_some_and(|(limit, of)| limit < of)
    }

    /// Frames follow the display while `on`; otherwise nothing runs at all.
    pub fn run(&mut self, on: bool) {
        if on && !self.running {
            self.screen_changed();
            // The link's first tick is up to a frame away. Do not make a click wait for it.
            self.window.request_redraw();
        }
        self.running = on;
        self.link.setPaused(!on);
    }

    /// How many seconds from now the frame being drawn will be seen, and the time between refreshes.
    pub fn frame_time(&self) -> Option<(f64, f64)> {
        let (at, d) = (self.link.targetTimestamp() - CACurrentMediaTime(), self.link.duration());
        // Held back, the clock still ticks on whole refreshes, now one apart and now two.
        let d = if self.capped() { d.max(1.0 / 120.0) } else { d };
        (self.running && at > -d && at < 0.1 && d > 0.0).then_some((at, d))
    }

    /// True while the user drags the window's edge.
    pub fn resizing(&self) -> bool {
        self.view.inLiveResize()
    }

    /// Ties the next presents to the window's own size change, so content never lags the frame.
    pub fn sync_with_window(&self, surface: &wgpu::Surface<'_>, on: bool) {
        // SAFETY: only a property of the layer is set, on the main thread; nothing is destroyed.
        if let Some(s) = unsafe { surface.as_hal::<wgpu::hal::api::Metal>() } {
            let layer = s.render_layer().lock();
            if layer.presentsWithTransaction() != on {
                layer.setPresentsWithTransaction(on)
            }
        }
    }

    pub fn chrome(&self, _scale: f64) -> Chrome {
        let full = self.window.fullscreen().is_some();
        Chrome { leading: if full { 0.0 } else { 92.0 }, height: 52.0, ..Default::default() }
    }

    pub fn reduced_motion(&self) -> bool {
        NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
    }

    /// The pointer in logical pixels, for the moments when no pointer events arrive.
    pub fn pointer(&self) -> Option<Vec2> {
        let w = self.ns_window()?;
        let p = self.view.convertPoint_fromView(w.mouseLocationOutsideOfEventStream(), None);
        Some(vec2(p.x as f32, p.y as f32))
    }

    /// The system takes every press in the title bar for itself, to move the window, unless the
    /// window cannot be moved. So it cannot while the pointer is on a control; on empty title bar
    /// everything is native, down to what a double click does.
    pub fn over_control(&self, on: bool) {
        if let Some(w) = self.ns_window()
            && w.isMovable() == on
        {
            w.setMovable(!on)
        }
    }

    pub fn set_drag_regions(&self, _: &crate::ui::Ui, _: f64) {}
    pub fn set_border(&self, _: crate::color::Color) {}
}

impl Drop for Native {
    fn drop(&mut self) {
        self.link.invalidate()
    }
}
