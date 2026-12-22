//! The minimise, maximise and close buttons on Windows. They are drawn here, but the system owns
//! their clicks (see `platform/windows.rs`), because that is what makes Snap Layouts appear.
use crate::prelude::*;

/// Width and height of one button, as in Windows 11 above a title bar of this height. With the lower ones (32), the
/// buttons sat visibly higher than the words beside them.
pub(crate) const CAPTION: (f32, f32) = (46.0, 48.0);

/// Draws the caption buttons in the top right corner. Does nothing where the system draws its own.
pub fn caption_buttons(ui: &mut Ui) {
    let c = ui.chrome;
    if c.trailing <= 0.0 {
        return;
    }
    let t = ui.theme;
    let active = ui.active_window;
    // The system hits them where it always does, however large the rest is.
    let (w, h, small) = (CAPTION.0 / ui.zoom, CAPTION.1 / ui.zoom, 15.0 / ui.zoom);
    let x = ui.size.x - 3.0 * w;
    ui.overlay("caption", false, |ui| {
        ui.with(El::row().at(x, 0.0).size(3.0 * w, h), |ui| {
            let middle = if c.maximized { icon::WIN_RESTORE } else { icon::WIN_MAXIMIZE };
            let names = ["Minimize", if c.maximized { "Restore" } else { "Maximize" }, "Close"];
            for (i, icon) in [icon::WIN_MINIMIZE, middle, icon::CLOSE].into_iter().enumerate() {
                let id = ui.id(("caption", i));
                let over = c.hover.is_some_and(|h| h.0 as usize == i);
                let down = over && c.hover.is_some_and(|h| h.1);
                let k = ui.ease(id.with("hover"), over, Motion::new(0.12, 1.0));
                let ink = if active || over { t.text } else { t.faint };
                let bg = if i == 2 { Color::hex(0xc42b1c) } else { WHITE.alpha(0.10) };
                let el = El::canvas(w, h, move |p, r| p.icon(icon, r.center(), small, 1.6, ink));
                let el = el.key(("caption", i)).bg(bg.fade(k * if down { 0.7 } else { 1.0 }));
                ui.add(el.access(Role::Button, names[i]));
            }
        });
    });
}
