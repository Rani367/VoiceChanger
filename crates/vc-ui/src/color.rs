//! Colour. One rule for the whole app: hue is pitch, so low voices are red and high ones violet.
//!
//! Everything is picked in OKLCH and carried as gamma-encoded Display P3. The renderer blends in
//! that space, and converts to the window's own space (P3 on macOS, sRGB or scRGB on Windows) in
//! its last pass, so both systems show the same colours within what the display can reach.

/// OKLCH: lightness 0..1, chroma 0..0.37 or so, hue in degrees.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lch(pub f32, pub f32, pub f32);

/// Gamma-encoded Display P3 with straight alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Lch {
    pub fn lab(self) -> [f32; 3] {
        let h = self.2.to_radians();
        [self.0, self.1 * h.cos(), self.1 * h.sin()]
    }
    pub fn lerp(self, o: Lch, t: f32) -> Lch {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Lch(f(self.0, o.0), f(self.1, o.1), f(self.2, o.2))
    }
    pub fn color(self) -> Color {
        let [r, g, b] = lab_to_linear_p3(self.lab()).map(encode);
        Color { r, g, b, a: 1.0 }
    }
    /// Linear Display P3 with a spare fourth lane, ready for a shader parameter.
    pub fn linear(self) -> [f32; 4] {
        let [r, g, b] = lab_to_linear_p3(self.lab());
        [r, g, b, 0.0]
    }
}

impl From<Lch> for Color {
    fn from(c: Lch) -> Color {
        c.color()
    }
}

pub const WHITE: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
pub const BLACK: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };
pub const CLEAR: Color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };

impl Color {
    pub fn lch(l: f32, c: f32, h: f32) -> Color {
        Lch(l, c, h).color()
    }
    /// From an sRGB hex value such as `0xff8800`.
    pub fn hex(v: u32) -> Color {
        let f = |s: u32| decode(((v >> s) & 255) as f32 / 255.0);
        let [r, g, b] = srgb_to_p3([f(16), f(8), f(0)]).map(encode);
        Color { r, g, b, a: 1.0 }
    }
    pub fn alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }
    pub fn fade(self, k: f32) -> Color {
        Color { a: self.a * k, ..self }
    }
    pub fn lerp(self, o: Color, t: f32) -> Color {
        let f = |a: f32, b: f32| a + (b - a) * t;
        Color { r: f(self.r, o.r), g: f(self.g, o.g), b: f(self.b, o.b), a: f(self.a, o.a) }
    }
    pub fn array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
    /// OKLab plus alpha: gradients are mixed there, so they never pass through grey.
    pub(crate) fn oklab(self) -> [f32; 4] {
        let [r, g, b] = [self.r, self.g, self.b].map(decode);
        // Linear P3 straight to LMS (the sRGB matrix of OKLab multiplied by P3 -> sRGB).
        let l = (0.481_379_9 * r + 0.462_122_3 * g + 0.056_497_8 * b).max(0.0).cbrt();
        let m = (0.228_832_1 * r + 0.653_213_7 * g + 0.117_954_2 * b).max(0.0).cbrt();
        let s = (0.083_944_8 * r + 0.224_165_6 * g + 0.691_889_6 * b).max(0.0).cbrt();
        [
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
            self.a,
        ]
    }
    /// WCAG relative luminance.
    pub fn luminance(self) -> f32 {
        let [r, g, b] = [self.r, self.g, self.b].map(decode);
        0.2289 * r + 0.6917 * g + 0.0793 * b
    }
    /// WCAG contrast ratio, 1 to 21.
    pub fn contrast(self, other: Color) -> f32 {
        let (a, b) = (self.luminance() + 0.05, other.luminance() + 0.05);
        if a > b { a / b } else { b / a }
    }
}

fn srgb_to_p3([r, g, b]: [f32; 3]) -> [f32; 3] {
    [
        (0.822_461_96 * r + 0.177_538_04 * g).clamp(0.0, 1.0),
        (0.033_194_2 * r + 0.966_805_8 * g).clamp(0.0, 1.0),
        (0.017_082_63 * r + 0.072_397_44 * g + 0.910_519_96 * b).clamp(0.0, 1.0),
    ]
}

/// OKLab to linear Display P3, clipped to the gamut.
pub fn lab_to_linear_p3([l, a, b]: [f32; 3]) -> [f32; 3] {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_35 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    srgb_to_p3([
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_4 * s_,
        -0.004_196_086 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ])
}

pub fn encode(x: f32) -> f32 {
    if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}
pub fn decode(x: f32) -> f32 {
    if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

/// Pitch in 0..1 (75 Hz to 300 Hz, logarithmic) to hue in OKLCH degrees.
/// Piecewise so that the muddy yellow-green stretch goes by quickly.
pub fn hue_of_pitch(t: f32) -> f32 {
    const STOPS: [(f32, f32); 8] = [
        (0.00, 10.0),
        (0.16, 32.0),
        (0.32, 58.0),
        (0.43, 84.0),
        (0.50, 150.0),
        (0.66, 208.0),
        (0.84, 266.0),
        (1.00, 322.0),
    ];
    let t = t.clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        let ((a, ha), (b, hb)) = (w[0], w[1]);
        if t <= b {
            return ha + (hb - ha) * (t - a) / (b - a);
        }
    }
    STOPS[7].1
}

pub fn pitch_of_hz(hz: f32) -> f32 {
    ((hz / 75.0).ln() / (300.0f32 / 75.0).ln()).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trips_through_p3() {
        for c in [Color::lch(0.6, 0.12, 40.0), Color::lch(0.3, 0.05, 250.0), WHITE] {
            let [l, a, b, _] = c.oklab();
            let back = lab_to_linear_p3([l, a, b]).map(encode);
            for (x, y) in back.iter().zip([c.r, c.g, c.b]) {
                assert!((x - y).abs() < 0.004, "{back:?} {c:?}");
            }
        }
    }

    #[test]
    fn contrast_of_black_and_white() {
        assert!((WHITE.contrast(BLACK) - 21.0).abs() < 0.01);
    }
}
