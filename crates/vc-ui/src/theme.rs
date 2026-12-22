//! Colours and type for the whole interface, derived from one accent. The app eases the accent
//! when the voice changes and everything follows.
use crate::{
    color::{BLACK, Color, Lch, WHITE},
    scene::Glass,
    text::TextStyle,
};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub hue: f32,
    /// Bright, readable on the room.
    pub accent: Color,
    pub on_accent: Color,
    pub text: Color,
    /// Secondary text; still 4.5:1 or better on the room.
    pub soft: Color,
    /// Decoration and disabled text.
    pub faint: Color,
    /// The window's own background.
    pub room: Color,
    /// Translucent fills for controls at rest, under the pointer, and pressed or sunken.
    pub surface: Color,
    pub surface_hover: Color,
    pub well: Color,
    pub hairline: Color,
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
}

impl Theme {
    pub fn new(accent: Lch, room: Lch) -> Theme {
        let h = accent.2;
        Theme {
            hue: h,
            accent: accent.color(),
            on_accent: Color::lch(0.20, 0.045, h),
            text: Color::lch(0.975, 0.010, h),
            soft: Color::lch(0.975, 0.014, h).alpha(0.72),
            faint: Color::lch(0.975, 0.014, h).alpha(0.40),
            room: room.color(),
            surface: WHITE.alpha(0.085),
            surface_hover: WHITE.alpha(0.15),
            well: BLACK.alpha(0.30),
            hairline: WHITE.alpha(0.11),
            good: Color::lch(0.80, 0.16, 150.0),
            warn: Color::lch(0.84, 0.15, 80.0),
            bad: Color::lch(0.72, 0.18, 25.0),
        }
    }

    /// The material of panels, menus and sheets: a little lighter than the room, so that it reads
    /// as nearer even where there is nothing behind it to blur. `solid` is 0 to 1.
    pub fn glass(&self, solid: f32) -> Glass {
        let tint = Color::lch(0.345, 0.045, self.hue).alpha(0.36 + 0.5 * solid);
        Glass { blur: 24.0, tint, saturation: 1.45, refraction: 18.0, rim: 1.0 }
    }
}

impl Default for Theme {
    fn default() -> Self {
        Theme::new(Lch(0.83, 0.11, 208.0), Lch(0.19, 0.04, 208.0))
    }
}

/// Type sizes. Names are set tight and heavy; reading text is open and regular.
pub mod type_ {
    use super::TextStyle;
    pub const HERO: TextStyle = TextStyle::new(64.0).weight(720.0).width(82.0).tracking(-1.1).line_height(1.0);
    pub const TITLE: TextStyle = TextStyle::new(19.0).weight(660.0).tracking(-0.15).line_height(1.25);
    pub const NAME: TextStyle = TextStyle::new(15.5).weight(680.0).tracking(-0.05).line_height(1.2);
    pub const BODY: TextStyle = TextStyle::new(14.5).weight(430.0).line_height(1.42);
    pub const LABEL: TextStyle = TextStyle::new(13.5).weight(540.0).line_height(1.3);
    pub const BUTTON: TextStyle = TextStyle::new(13.5).weight(600.0).line_height(1.2);
    pub const SMALL: TextStyle = TextStyle::new(12.0).weight(450.0).tracking(0.06).line_height(1.3);
}
