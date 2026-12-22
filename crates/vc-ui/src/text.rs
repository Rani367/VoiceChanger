//! Text: shaping and line breaking with parley, glyphs rasterised by swash into two atlases.
//!
//! One bundled variable font (Bricolage Grotesque, with its optical-size, weight and width axes)
//! covers the interface, so both systems draw the same letters. System fonts are only loaded, once,
//! when a string needs a character the bundled font does not have.
use crate::{geom::Vec2, geom::vec2, icon::Icon};
use etagere::{BucketedAtlasAllocator, size2};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontData, FontFamily, FontFamilyName, FontVariation, FontVariations,
    GenericFamily, LayoutContext, LineHeight, OverflowWrap, PlainEditor, PositionedLayoutItem, StyleProperty,
    TextWrapMode,
    fontique::{Blob, Collection, CollectionOptions, FontInfoOverride, SourceCache},
};
use std::{borrow::Cow, collections::HashMap, ops::Range, rc::Rc, sync::Arc};
use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source, StrikeWith, image::Content},
    zeno::{Cap, Format, Join, Mask, Stroke, Transform, Vector},
};

const FAMILY: &str = "Voice UI";
static FONT: &[u8] = include_bytes!("../assets/BricolageGrotesque-VF.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// How a piece of text is set. Colour is given when it is drawn, so one layout serves any colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub weight: f32,
    /// 75 (condensed) to 100 (normal).
    pub width: f32,
    pub tracking: f32,
    /// Multiple of the size.
    pub line_height: f32,
    pub align: Align,
    pub wrap: bool,
    /// Equal-width digits, for numbers that change.
    pub tabular: bool,
}

impl TextStyle {
    pub const fn new(size: f32) -> Self {
        Self {
            size,
            weight: 420.0,
            width: 100.0,
            tracking: 0.0,
            line_height: 1.35,
            align: Align::Start,
            wrap: false,
            tabular: false,
        }
    }
    pub const fn weight(self, weight: f32) -> Self {
        Self { weight, ..self }
    }
    pub const fn width(self, width: f32) -> Self {
        Self { width, ..self }
    }
    pub const fn tracking(self, tracking: f32) -> Self {
        Self { tracking, ..self }
    }
    pub const fn line_height(self, line_height: f32) -> Self {
        Self { line_height, ..self }
    }
    pub const fn align(self, align: Align) -> Self {
        Self { align, ..self }
    }
    pub const fn wrap(self) -> Self {
        Self { wrap: true, ..self }
    }
    pub const fn tabular(self) -> Self {
        Self { tabular: true, ..self }
    }
    fn bits(&self) -> [u32; 7] {
        let flags = self.wrap as u32 | (self.tabular as u32) << 1 | (self.align as u32) << 2;
        [self.size, self.weight, self.width, self.tracking, self.line_height, 0.0, 0.0]
            .map(f32::to_bits)
            .map_last(flags)
    }
    fn axes(&self) -> [FontVariation; 3] {
        let axis = |tag: &[u8; 4], value| FontVariation { tag: parley::setting::Tag::new(tag), value };
        [
            axis(b"opsz", self.size.clamp(12.0, 96.0)),
            axis(b"wdth", self.width.clamp(75.0, 100.0)),
            axis(b"wght", self.weight.clamp(200.0, 800.0)),
        ]
    }
}

trait MapLast {
    fn map_last(self, v: u32) -> Self;
}
impl MapLast for [u32; 7] {
    fn map_last(mut self, v: u32) -> Self {
        self[6] = v;
        self
    }
}

pub(crate) struct Run {
    font: FontData,
    /// Identifies font, axes and synthesis in the glyph cache.
    key: u64,
    size: f32,
    coords: Vec<i16>,
    embolden: bool,
    skew: Option<f32>,
    pub glyphs: Vec<(u16, Vec2)>,
}

/// Shaped, broken and aligned text in logical pixels, origin at the top left.
pub struct TextLayout {
    pub size: Vec2,
    pub baseline: f32,
    pub lines: usize,
    pub(crate) runs: Vec<Run>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Glyph {
    /// Texel rectangle in its atlas.
    pub uv: [f32; 4],
    /// Offset of the bitmap's top left from the glyph origin, in raster pixels, y down.
    pub offset: Vec2,
    pub size: Vec2,
    pub color: bool,
}

#[derive(PartialEq, Eq, Hash)]
struct GlyphKey {
    font: u64,
    id: u16,
    size: u32,
    sub: u8,
}

/// One texture's worth of small bitmaps, kept on the CPU too so that growing is a plain upload.
pub(crate) struct Atlas {
    pub size: u32,
    pub height: u32,
    pub channels: u32,
    pub pixels: Vec<u8>,
    /// Rows changed since the last upload.
    pub dirty: Option<Range<u32>>,
    pub resized: bool,
    alloc: BucketedAtlasAllocator,
}

impl Atlas {
    const MAX: u32 = 4096;
    fn new(size: u32, height: u32, channels: u32) -> Self {
        Self {
            size,
            height,
            channels,
            pixels: vec![0; (size * height * channels) as usize],
            dirty: None,
            resized: true,
            alloc: BucketedAtlasAllocator::new(size2(size as i32, height as i32)),
        }
    }
    fn insert(&mut self, w: u32, h: u32, data: &[u8]) -> Option<[f32; 4]> {
        let want = size2(w as i32 + 2, h as i32 + 2);
        let slot = loop {
            if let Some(slot) = self.alloc.allocate(want) {
                break slot.rectangle.min;
            }
            if self.height >= Self::MAX {
                return None;
            }
            self.height *= 2;
            self.pixels.resize((self.size * self.height * self.channels) as usize, 0);
            self.alloc.grow(size2(self.size as i32, self.height as i32));
            self.resized = true;
        };
        let (x, y) = (slot.x as u32 + 1, slot.y as u32 + 1);
        let row = (w * self.channels) as usize;
        for j in 0..h {
            let to = (((y + j) * self.size + x) * self.channels) as usize;
            let from = j as usize * row;
            self.pixels[to..to + row].copy_from_slice(&data[from..from + row]);
        }
        let d = self.dirty.get_or_insert(y..y + h);
        *d = d.start.min(y)..d.end.max(y + h);
        Some([x as f32, y as f32, w as f32, h as f32])
    }
    fn clear(&mut self) {
        self.alloc.clear();
        self.pixels.fill(0);
        self.dirty = Some(0..self.height);
    }
}

type LayoutKey = (Box<str>, [u32; 7], u32);

pub struct TextSystem {
    fonts: FontContext,
    /// With the system's fonts; made when first needed because listing them costs launch time.
    all_fonts: Option<FontContext>,
    pub(crate) system_fonts: bool,
    layout_cx: LayoutContext<()>,
    layouts: HashMap<LayoutKey, (Rc<TextLayout>, u64)>,
    scaler: ScaleContext,
    glyphs: HashMap<GlyphKey, Option<Glyph>>,
    icons: HashMap<(Icon, u32, u32, u8), Option<Glyph>>,
    pub(crate) mask: Atlas,
    pub(crate) color: Atlas,
    /// An atlas ran out; start it afresh before the next frame.
    full: bool,
    frame: u64,
}

fn font_context(system_fonts: bool) -> FontContext {
    let collection = Collection::new(CollectionOptions { shared: false, system_fonts });
    let mut cx = FontContext { collection, source_cache: SourceCache::default() };
    let name = FontInfoOverride { family_name: Some(FAMILY), ..Default::default() };
    cx.collection.register_fonts(Blob::new(Arc::new(FONT)), Some(name));
    cx
}

impl Default for TextSystem {
    fn default() -> Self {
        Self::new(true)
    }
}

impl TextSystem {
    /// `system_fonts` false makes output depend on nothing but this crate, for image tests.
    pub fn new(system_fonts: bool) -> Self {
        Self {
            fonts: font_context(false),
            all_fonts: None,
            system_fonts,
            layout_cx: LayoutContext::new(),
            layouts: HashMap::new(),
            scaler: ScaleContext::new(),
            glyphs: HashMap::new(),
            icons: HashMap::new(),
            mask: Atlas::new(1024, 1024, 1),
            color: Atlas::new(512, 256, 4),
            full: false,
            frame: 0,
        }
    }

    /// Call once per frame: drops layouts nobody used lately and resets a full atlas.
    /// Returns true if the previous frame may have missed glyphs.
    pub(crate) fn begin_frame(&mut self) -> bool {
        self.frame += 1;
        let frame = self.frame;
        if self.layouts.len() > 600 {
            self.layouts.retain(|_, v| frame - v.1 < 120)
        }
        if std::mem::take(&mut self.full) {
            self.glyphs.clear();
            self.icons.clear();
            self.mask.clear();
            self.color.clear();
            return true;
        }
        false
    }

    pub fn layout(&mut self, text: &str, style: &TextStyle, max_width: Option<f32>) -> Rc<TextLayout> {
        let width = if style.wrap || style.align != Align::Start { max_width } else { None };
        // Widths are compared at an eighth of a pixel, so layout noise does not cause reshaping.
        let key = (Box::from(text), style.bits(), width.map_or(u32::MAX, |w| (w * 8.0).ceil() as u32));
        let frame = self.frame;
        if let Some(hit) = self.layouts.get_mut(&key) {
            hit.1 = frame;
            return hit.0.clone();
        }
        let mut layout = shape(&mut self.fonts, &mut self.layout_cx, text, style, width);
        if self.system_fonts && layout.runs.iter().any(|r| r.glyphs.iter().any(|g| g.0 == 0)) {
            let fonts = self.all_fonts.get_or_insert_with(|| font_context(true));
            layout = shape(fonts, &mut self.layout_cx, text, style, width);
        }
        let layout = Rc::new(layout);
        self.layouts.insert(key, (layout.clone(), frame));
        layout
    }

    /// Finds or rasterises a glyph at `scale` pixels per logical pixel, `sub` quarters of a pixel to the right.
    pub(crate) fn glyph(&mut self, run: &Run, id: u16, scale: f32, sub: u8) -> Option<Glyph> {
        let size = run.size * scale;
        let key = GlyphKey { font: run.key, id, size: size.to_bits(), sub };
        if let Some(hit) = self.glyphs.get(&key) {
            return *hit;
        }
        let font = FontRef::from_index(run.font.data.as_ref(), run.font.index as usize)?;
        let mut scaler = self.scaler.builder(font).size(size).hint(false).normalized_coords(&run.coords).build();
        let mut render =
            Render::new(&[Source::ColorOutline(0), Source::ColorBitmap(StrikeWith::BestFit), Source::Outline]);
        render.format(Format::Alpha).offset(Vector::new(sub as f32 / 4.0, 0.0));
        if run.embolden {
            render.embolden(size / 48.0);
        }
        if let Some(angle) = run.skew {
            let skew = swash::zeno::Angle::from_degrees(angle);
            render.transform(Some(Transform::skew(skew, swash::zeno::Angle::ZERO)));
        }
        let image = render.render(&mut scaler, id);
        let glyph = image.and_then(|image| {
            let p = image.placement;
            if p.width == 0 || p.height == 0 {
                return None;
            }
            let color = image.content == Content::Color;
            let atlas = if color { &mut self.color } else { &mut self.mask };
            let Some(uv) = atlas.insert(p.width, p.height, &image.data) else {
                self.full = true;
                return None;
            };
            let offset = vec2(p.left as f32, -p.top as f32);
            Some(Glyph { uv, offset, size: vec2(p.width as f32, p.height as f32), color })
        });
        if !self.full {
            self.glyphs.insert(key, glyph);
        }
        glyph
    }

    /// An icon `px` pixels wide with a stroke of `stroke` grid units.
    pub(crate) fn icon(&mut self, icon: Icon, px: f32, stroke: f32, sub: (u8, u8)) -> Option<Glyph> {
        let key = (icon, px.to_bits(), stroke.to_bits(), sub.0 | sub.1 << 4);
        if let Some(hit) = self.icons.get(&key) {
            return *hit;
        }
        let mut mask = Mask::new(icon.path);
        if !icon.filled {
            mask.style(*Stroke::new(stroke).cap(Cap::Round).join(Join::Round));
        }
        let k = px / 24.0;
        let shift = Transform::translation(sub.0 as f32 / 4.0, sub.1 as f32 / 4.0);
        let (data, p) = mask.transform(Some(Transform::scale(k, k).then(&shift))).render();
        let glyph = if p.width == 0 || p.height == 0 {
            None
        } else {
            match self.mask.insert(p.width, p.height, &data) {
                Some(uv) => Some(Glyph {
                    uv,
                    offset: vec2(p.left as f32, p.top as f32),
                    size: vec2(p.width as f32, p.height as f32),
                    color: false,
                }),
                None => {
                    self.full = true;
                    return None;
                }
            }
        };
        self.icons.insert(key, glyph);
        glyph
    }

    /// Gives a text editor the contexts it needs.
    pub(crate) fn edit<R>(
        &mut self,
        editor: &mut PlainEditor<()>,
        f: impl FnOnce(&mut parley::PlainEditorDriver<'_, ()>) -> R,
    ) -> R {
        // Typing may bring any script, so editors see the system's fonts once text is not plain Latin.
        let plain = !self.system_fonts || editor.raw_text().chars().all(|c| (c as u32) < 0x250);
        let fonts = if plain { &mut self.fonts } else { self.all_fonts.get_or_insert_with(|| font_context(true)) };
        f(&mut editor.driver(fonts, &mut self.layout_cx))
    }
}

pub(crate) fn editor(style: &TextStyle) -> PlainEditor<()> {
    let mut e = PlainEditor::new(style.size);
    e.set_quantize(false);
    let s = e.edit_styles();
    for p in properties(style) {
        s.insert(p);
    }
    e
}

fn properties(style: &TextStyle) -> Vec<StyleProperty<'static, ()>> {
    let family = FontFamily::List(Cow::Owned(vec![
        FontFamilyName::Named(Cow::Borrowed(FAMILY)),
        FontFamilyName::Generic(GenericFamily::SystemUi),
    ]));
    let mut out = vec![
        StyleProperty::FontFamily(family),
        StyleProperty::FontSize(style.size),
        StyleProperty::FontWeight(parley::FontWeight::new(style.weight)),
        StyleProperty::FontVariations(FontVariations::List(Cow::Owned(style.axes().to_vec()))),
        StyleProperty::LetterSpacing(style.tracking),
        StyleProperty::LineHeight(LineHeight::FontSizeRelative(style.line_height)),
        StyleProperty::OverflowWrap(OverflowWrap::Anywhere),
    ];
    if style.tabular {
        out.push(StyleProperty::FontFeatures(parley::FontFeatures::from("\"tnum\" 1")));
    }
    if !style.wrap {
        out.push(StyleProperty::TextWrapMode(TextWrapMode::NoWrap));
    }
    out
}

fn shape(
    fonts: &mut FontContext,
    cx: &mut LayoutContext<()>,
    text: &str,
    style: &TextStyle,
    max_width: Option<f32>,
) -> TextLayout {
    let mut builder = cx.ranged_builder(fonts, text, 1.0, false);
    for p in properties(style) {
        builder.push_default(p);
    }
    let mut layout = builder.build(text);
    let align = match style.align {
        Align::Start => Alignment::Start,
        Align::Center => Alignment::Center,
        Align::End => Alignment::End,
    };
    // Counts for the lines that are broken after it.
    layout.set_alignment(align, AlignmentOptions::default());
    layout.break_all_lines(max_width);
    TextLayout {
        size: vec2(layout.width(), layout.height()),
        baseline: layout.first_baseline().unwrap_or(0.0),
        lines: layout.len(),
        runs: runs(&layout),
    }
}

pub(crate) fn runs(layout: &parley::Layout<()>) -> Vec<Run> {
    let mut out = Vec::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(glyphs) = item else { continue };
            let run = glyphs.run();
            let synth = run.synthesis();
            let coords: Vec<i16> = run.normalized_coords().iter().map(|c| c.to_bits()).collect();
            let font = run.font().clone();
            let mut key = fnv(0, &font.data.id().to_le_bytes());
            key = fnv(key, &font.index.to_le_bytes());
            key = fnv(key, bytemuck::cast_slice(&coords));
            let (embolden, skew) = (synth.embolden(), synth.skew());
            key = fnv(key, &[embolden as u8, skew.unwrap_or(0.0) as i8 as u8]);
            out.push(Run {
                font,
                key,
                size: run.font_size(),
                coords,
                embolden,
                skew,
                glyphs: glyphs.positioned_glyphs().map(|g| (g.id as u16, vec2(g.x, g.y))).collect(),
            });
        }
    }
    out
}

pub(crate) fn fnv(seed: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(seed ^ 0xcbf2_9ce4_8422_2325, |h, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_wraps_and_caches() {
        let mut t = TextSystem::new(false);
        let s = TextStyle::new(14.0).wrap();
        let one = t.layout("Reads the small print aloud", &s, None);
        let two = t.layout("Reads the small print aloud", &s, Some(80.0));
        assert_eq!(one.lines, 1);
        assert!(two.lines >= 2 && two.size.x <= 80.5);
        assert!(Rc::ptr_eq(&one, &t.layout("Reads the small print aloud", &s, None)));
    }

    #[test]
    fn kerning_and_axes_change_the_advance() {
        let mut t = TextSystem::new(false);
        let w = |t: &mut TextSystem, s: &str, st: TextStyle| t.layout(s, &st, None).size.x;
        let st = TextStyle::new(40.0);
        let apart = w(&mut t, "A", st) + w(&mut t, "V", st);
        assert!(w(&mut t, "AV", st) < apart);
        assert!(w(&mut t, "Anselm", st.width(75.0)) < 0.9 * w(&mut t, "Anselm", st));
        assert!(w(&mut t, "Anselm", st.weight(800.0)) > w(&mut t, "Anselm", st.weight(300.0)));
    }

    #[test]
    fn every_icon_rasterises() {
        let mut t = TextSystem::new(false);
        use crate::icon::*;
        for i in [
            STOP,
            PLAY,
            PAUSE,
            HEADPHONES,
            SLIDERS,
            MIC,
            MIC_OFF,
            CLOSE,
            SEARCH,
            CHECK,
            PLUS,
            CHEVRON_DOWN,
            CHEVRON_RIGHT,
            HEART,
            HEART_FILLED,
            UPLOAD,
            DOWNLOAD,
            POWER,
            VOLUME,
            RESET,
            INFO,
            WARNING,
            FILE_AUDIO,
            KEYBOARD,
            WIN_MINIMIZE,
            WIN_MAXIMIZE,
            WIN_RESTORE,
        ] {
            let g = t.icon(i, 32.0, 2.0, (0, 0)).unwrap_or_else(|| panic!("{i:?}"));
            assert!(g.size.x <= 34.0 && g.size.y <= 34.0, "{i:?} {g:?}");
        }
    }

    #[test]
    fn a_full_atlas_grows_then_starts_over() {
        let mut a = Atlas::new(64, 64, 1);
        let bits = vec![255; 30 * 30];
        for _ in 0..20 {
            a.insert(30, 30, &bits).unwrap();
        }
        assert!(a.height > 64);
    }
}
