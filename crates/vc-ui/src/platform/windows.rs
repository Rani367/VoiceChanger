//! Windows: the client area takes over the title bar while the window stays an ordinary one, so
//! shadows, rounded corners, resize borders, Aero Snap and Snap Layouts are all the system's own.
//!
//! This module has been compiled against the Windows target but has never run on Windows.
use crate::{
    color::Color,
    geom::{Vec2, rect, vec2},
    ui::{Chrome, Sense, Ui},
    widgets::CAPTION,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, ptr::null, rc::Rc, sync::Arc};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        Gdi::{RDW_INTERNALPAINT, RedrawWindow, ScreenToClient},
    },
    UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetClientRect, GetCursorPos, GetWindowRect, HTCAPTION, HTCLIENT, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, HTTOP,
            IsZoomed, NCCALCSIZE_PARAMS, PostMessageW, SM_CXPADDEDBORDER, SM_CYSIZEFRAME, SPI_GETCLIENTAREAANIMATION,
            SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
            SetWindowPos, ShowWindow, SystemParametersInfoW, WM_CLOSE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST,
            WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE,
        },
    },
};
use winit::{
    event_loop::{EventLoop, EventLoopBuilder},
    platform::windows::WindowAttributesExtWindows,
    window::{Window, WindowAttributes},
};

const SUBCLASS: usize = 0x7663_7569;

pub fn loop_builder<T: 'static>(_quiet: bool) -> EventLoopBuilder<T> {
    EventLoop::with_user_event()
}

pub fn window_attributes(a: WindowAttributes) -> WindowAttributes {
    // The swap chain covers the whole window; a redirection bitmap would only flash and cost memory.
    a.with_no_redirection_bitmap(true).with_drag_and_drop(true)
}

/// Shared with the window procedure, which runs on the same thread.
#[derive(Default)]
struct Frame {
    /// Where the window can be dragged, and where something in the way wants the pointer. Physical.
    drag: Vec<RECT>,
    keep: Vec<RECT>,
    hover: Option<u8>,
    down: Option<u8>,
}

pub struct Native {
    window: Arc<Window>,
    hwnd: HWND,
    frame: Rc<RefCell<Frame>>,
    running: bool,
}

impl Native {
    pub fn new(window: &Arc<Window>) -> Option<Native> {
        let RawWindowHandle::Win32(h) = window.window_handle().ok()?.as_raw() else { return None };
        let hwnd = h.hwnd.get() as HWND;
        let size = window.inner_size();
        let frame = Rc::new(RefCell::new(Frame::default()));
        // SAFETY: a live window of this thread. The leaked count of `frame` is given back in
        // WM_NCDESTROY or in Drop, whichever removes the subclass.
        unsafe {
            SetWindowSubclass(hwnd, Some(procedure), SUBCLASS, Rc::into_raw(frame.clone()) as usize);
            let dark: i32 = 1;
            DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&raw const dark).cast(), 4);
            // Have the frame computed again, now without a title bar, and keep the asked-for size.
            SetWindowPos(hwnd, null::<()>() as _, 0, 0, 0, 0, FLAGS | SWP_NOMOVE | 1);
            let (mut outer, mut inner) = (RECT::default(), RECT::default());
            GetWindowRect(hwnd, &mut outer);
            GetClientRect(hwnd, &mut inner);
            let w = size.width as i32 + (outer.right - outer.left) - inner.right;
            let h = size.height as i32 + (outer.bottom - outer.top) - inner.bottom;
            SetWindowPos(hwnd, null::<()>() as _, 0, 0, w, h, FLAGS | SWP_NOMOVE);
        }
        Some(Native { window: window.clone(), hwnd, frame, running: false })
    }

    pub fn screen_changed(&self) {}
    pub fn cap(&mut self, _: f32) {}
    pub fn capped(&self) -> bool {
        false
    }
    pub fn over_control(&self, _: bool) {}

    /// Frames follow one another while `on`: each waits for the swap chain, which waits for the
    /// display.
    pub fn run(&mut self, on: bool) {
        self.running = on;
        if on {
            self.window.request_redraw()
        }
    }
    pub fn frame_time(&self) -> Option<(f64, f64)> {
        None
    }
    pub fn resizing(&self) -> bool {
        false
    }
    pub fn sync_with_window(&self, _: &wgpu::Surface<'_>, _: bool) {}

    pub fn chrome(&self, _scale: f64) -> Chrome {
        let f = self.frame.borrow();
        let full = self.window.fullscreen().is_some();
        Chrome {
            leading: 0.0,
            trailing: if full { 0.0 } else { CAPTION.0 * 3.0 },
            height: 48.0,
            maximized: self.window.is_maximized(),
            hover: f.hover.map(|h| (h, f.down == Some(h))),
        }
    }

    pub fn reduced_motion(&self) -> bool {
        let mut on: i32 = 1;
        // SAFETY: writes one BOOL.
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
        on == 0
    }

    pub fn pointer(&self) -> Option<Vec2> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: plain queries about a live window.
        unsafe {
            if GetCursorPos(&mut p) == 0 || ScreenToClient(self.hwnd, &mut p) == 0 {
                return None;
            }
        }
        let k = self.window.scale_factor() as f32;
        Some(vec2(p.x as f32 / k, p.y as f32 / k))
    }

    /// Tells the window procedure which parts of the picture are title bar.
    pub fn set_drag_regions(&self, ui: &Ui, scale: f64) {
        let mut f = self.frame.borrow_mut();
        (f.drag, f.keep) = (Vec::new(), Vec::new());
        for (r, sense, _) in ui.hit_rects() {
            let k = scale as f32;
            let r = rect(r.x * k, r.y * k, r.w * k, r.h * k);
            let r = RECT { left: r.x as i32, top: r.y as i32, right: r.right() as i32, bottom: r.bottom() as i32 };
            if sense.has(Sense::WINDOW) {
                f.drag.push(r)
            } else if sense.has(Sense::HOVER) {
                f.keep.push(r)
            }
        }
    }

    /// The one-pixel line the system draws around the window takes the room's colour.
    pub fn set_border(&self, c: Color) {
        let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u32;
        let rgb = b(c.r) | b(c.g) << 8 | b(c.b) << 16;
        // SAFETY: writes four bytes of a documented attribute; older systems refuse it harmlessly.
        unsafe { DwmSetWindowAttribute(self.hwnd, DWMWA_BORDER_COLOR as u32, (&raw const rgb).cast(), 4) };
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        // SAFETY: gives back the count leaked in `new`, once, if the subclass was still there.
        unsafe {
            if RemoveWindowSubclass(self.hwnd, Some(procedure), SUBCLASS) != 0 {
                drop(Rc::from_raw(Rc::as_ptr(&self.frame)))
            }
        }
    }
}

const FLAGS: u32 = SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOZORDER;

/// How far the resize border reaches at the top, where it lies inside the client area.
unsafe fn border(hwnd: HWND) -> i32 {
    // SAFETY: plain queries about a live window.
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, _id: usize, data: usize) -> LRESULT {
    let frame = data as *const RefCell<Frame>;
    // SAFETY: `data` is the Rc leaked in `Native::new`, valid until the subclass is removed. The
    // borrows below never span a call that can re-enter this procedure.
    unsafe {
        let redraw = || RedrawWindow(hwnd, null(), null::<()>() as _, RDW_INTERNALPAINT);
        let default = || DefSubclassProc(hwnd, msg, w, l);
        let button = |code: usize| match code as u32 {
            HTMINBUTTON => Some(0u8),
            HTMAXBUTTON => Some(1),
            HTCLOSE => Some(2),
            _ => None,
        };
        match msg {
            WM_NCCALCSIZE if w != 0 => {
                // Let the system inset the frame as usual, then take the title bar back.
                let p = l as *mut NCCALCSIZE_PARAMS;
                let top = (*p).rgrc[0].top;
                let out = default();
                if out != 0 {
                    return out;
                }
                // Maximised windows hang over the screen's edge by the width of their border.
                (*p).rgrc[0].top = if IsZoomed(hwnd) != 0 { top + border(hwnd) } else { top };
                0
            }
            WM_NCHITTEST => {
                let hit = default();
                // Left, right, bottom and corners are still the system's.
                if hit != HTCLIENT as isize
                    && hit != HTCAPTION as isize
                    && hit != HTTOP as isize
                    && button(hit as usize).is_none()
                {
                    return hit;
                }
                let mut p = POINT { x: (l & 0xffff) as i16 as i32, y: (l >> 16 & 0xffff) as i16 as i32 };
                ScreenToClient(hwnd, &mut p);
                if IsZoomed(hwnd) == 0 && p.y < border(hwnd) {
                    return HTTOP as isize;
                }
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let k = GetDpiForWindow(hwnd) as f32 / 96.0;
                let (bw, bh) = ((CAPTION.0 * k) as i32, (CAPTION.1 * k) as i32);
                if p.y < bh && p.x >= r.right - 3 * bw {
                    let i = ((p.x - (r.right - 3 * bw)) / bw.max(1)).clamp(0, 2);
                    return [HTMINBUTTON, HTMAXBUTTON, HTCLOSE][i as usize] as isize;
                }
                let inside = |r: &RECT| p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom;
                let f = (*frame).borrow();
                let title = f.drag.iter().any(inside) && !f.keep.iter().any(inside);
                if title { HTCAPTION as isize } else { HTCLIENT as isize }
            }
            WM_NCMOUSEMOVE => {
                let over = button(w);
                let changed = {
                    let mut f = (*frame).borrow_mut();
                    std::mem::replace(&mut f.hover, over) != over
                };
                if changed {
                    redraw();
                }
                if over.is_none() {
                    return default();
                }
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut t);
                0
            }
            WM_NCMOUSELEAVE => {
                {
                    let mut f = (*frame).borrow_mut();
                    (f.hover, f.down) = (None, None);
                }
                redraw();
                default()
            }
            // The default would draw buttons from another decade here.
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if button(w).is_some() => {
                (*frame).borrow_mut().down = button(w);
                redraw();
                0
            }
            WM_NCLBUTTONUP if button(w).is_some() => {
                let down = (*frame).borrow_mut().down.take();
                if down == button(w) {
                    match down {
                        Some(0) => {
                            ShowWindow(hwnd, SW_MINIMIZE);
                        }
                        Some(1) => {
                            ShowWindow(hwnd, if IsZoomed(hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE });
                        }
                        _ => {
                            PostMessageW(hwnd, WM_CLOSE, 0, 0);
                        }
                    }
                }
                redraw();
                0
            }
            WM_NCDESTROY => {
                if RemoveWindowSubclass(hwnd, Some(procedure), SUBCLASS) != 0 {
                    drop(std::rc::Rc::from_raw(frame))
                }
                default()
            }
            _ => default(),
        }
    }
}
