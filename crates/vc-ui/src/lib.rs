//! One GPU-drawn interface for macOS and Windows.
pub mod app;
pub mod color;
pub mod geom;
pub mod icon;
pub mod input;
pub mod motion;
mod platform;
pub mod render;
pub mod scene;
pub mod testing;
pub mod text;
pub mod theme;
pub mod ui;
pub mod voice;
pub mod widgets;

pub mod prelude {
    pub use crate::{
        app::{App, Options, Waker},
        color::{BLACK, CLEAR, Color, Lch, WHITE},
        geom::{Affine, Rect, Vec2, rect, vec2},
        icon,
        motion::{BOUNCY, FLUID, Motion, QUICK, SMOOTH, SNAPPY},
        render::{Gpu, Renderer},
        scene::{Fill, Glass, Painter, Quad, Shadow},
        text::{Align, TextStyle},
        theme::{Theme, type_},
        ui::{El, Id, Response, Sense, Takes, Ui},
        widgets::*,
    };
    pub use accesskit::Role;
    pub use taffy::prelude::{AlignItems, JustifyContent};
}
