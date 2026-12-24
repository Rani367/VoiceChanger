//! The interface itself: a tree described afresh whenever something changes, laid out with
//! flexbox, painted into a [`Scene`], and answering input from the tree that is on screen.
//!
//! ```ignore
//! # use vc_ui::prelude::*;
//! # let mut on = false;
//! # let mut app = |ui: &mut Ui| {
//! ui.with(El::col().pad(20.0).gap(12.0), |ui| {
//!     ui.add(El::text("Voices", type_::TITLE));
//!     if Button::new("Start").primary().show(ui).clicked() {
//!         on = !on;
//!     }
//! });
//! # };
//! ```
//!
//! State that belongs to the interface (springs, scroll positions, text cursors) lives in the
//! [`Ui`] under an [`Id`]; state that means something belongs to the app. When a widget reports an
//! event the tree is described once more before it is drawn, so what the user sees never lags a
//! frame behind what they did.
use crate::{
    color::{CLEAR, Color, WHITE},
    geom::{Affine, Rect, Vec2, rect, vec2},
    input::{Button, Cursor, Event, KeyPress, Mods, NamedKey},
    motion::{Motion, QUICK, SNAPPY, Scroll, ScrollPhase, SpringN},
    scene::{Fill, Glass, Painter, Quad, Radii, SQUIRCLE, Scene, Shadow},
    text::{Align, TextStyle, TextSystem, fnv},
    theme::Theme,
};
use accesskit::{Action, ActionData, Node as AxNode, NodeId, Role, Toggled};
use std::{
    any::{Any, TypeId},
    borrow::Cow,
    collections::HashMap,
    path::PathBuf,
};
use taffy::prelude::{
    AlignItems, AvailableSpace, Dimension, Display, FlexDirection, FlexWrap, JustifyContent, LengthPercentage,
    LengthPercentageAuto, Position, Size, Style, TaffyTree, TaffyZero, auto, length, percent,
};

/// Names a widget across frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub u64);

impl Id {
    pub const ROOT: Id = Id(1);
    pub fn new(key: impl Key) -> Id {
        Id::ROOT.with(key)
    }
    pub fn with(self, key: impl Key) -> Id {
        Id(key.mix(self.0) | 1 << 63)
    }
}

/// What may name a widget: strings and numbers.
pub trait Key {
    fn mix(&self, seed: u64) -> u64;
}
impl Key for &str {
    fn mix(&self, seed: u64) -> u64 {
        fnv(seed, self.as_bytes())
    }
}
impl Key for usize {
    fn mix(&self, seed: u64) -> u64 {
        fnv(seed ^ 0x55, &self.to_le_bytes())
    }
}
impl Key for (&str, usize) {
    fn mix(&self, seed: u64) -> u64 {
        self.1.mix(self.0.mix(seed))
    }
}

/// What an element listens to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sense(u8);
impl Sense {
    pub const NONE: Sense = Sense(0);
    /// Knows when the pointer is over it.
    pub const HOVER: Sense = Sense(1);
    pub const CLICK: Sense = Sense(1 | 2);
    pub const DRAG: Sense = Sense(1 | 4);
    /// Takes the wheel.
    pub const WHEEL: Sense = Sense(8);
    /// Drags the window.
    pub const WINDOW: Sense = Sense(16);
    /// Accepts files.
    pub const FILES: Sense = Sense(32);
    pub const fn and(self, o: Sense) -> Sense {
        Sense(self.0 | o.0)
    }
    pub fn has(self, o: Sense) -> bool {
        self.0 & o.0 == o.0
    }
}

/// Which keys a focused element keeps from the app's shortcuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Takes {
    #[default]
    Nothing,
    /// Space and Enter.
    Activate,
    /// Space, Enter, arrows, Home, End and Page keys.
    Arrows,
    /// Everything that edits text.
    Text,
    /// Everything, for capturing shortcuts.
    All,
}

type PaintFn = Box<dyn FnOnce(&mut Painter, Rect)>;

/// Description of one element. Build it with the chained methods, then hand it to [`Ui::add`] or
/// [`Ui::with`].
pub struct El {
    key: Option<u64>,
    pub(crate) style: Style,
    fill: Option<Fill>,
    radii: Radii,
    smooth: f32,
    border: f32,
    border_colors: [Color; 2],
    border_over: bool,
    shadows: Vec<Shadow>,
    glass: Option<Glass>,
    opacity: f32,
    layer: Option<(f32, f32)>,
    scale: f32,
    rotate: f32,
    shift: Vec2,
    origin: Vec2,
    clip: bool,
    fade: [f32; 4],
    z: i32,
    scroll: Option<Id>,
    content: Option<(Cow<'static, str>, TextStyle, Fill)>,
    truncate: bool,
    paint: Option<PaintFn>,
    paint_over: Option<PaintFn>,
    pub(crate) sense: Sense,
    focusable: bool,
    disabled: bool,
    takes: Takes,
    cursor: Option<Cursor>,
    flow: Option<Motion>,
    shared: Option<(u64, Motion)>,
    pub(crate) access: Option<Box<AxNode>>,
    ring: Option<f32>,
}

impl Default for El {
    fn default() -> Self {
        Self {
            key: None,
            // Relative, so that pinned children hang on their own parent.
            style: Style { flex_shrink: 0.0, position: Position::Relative, ..Default::default() },
            fill: None,
            radii: Radii::default(),
            smooth: SQUIRCLE,
            border: 0.0,
            border_colors: [CLEAR; 2],
            border_over: false,
            shadows: Vec::new(),
            glass: None,
            opacity: 1.0,
            layer: None,
            scale: 1.0,
            rotate: 0.0,
            shift: Vec2::ZERO,
            origin: vec2(0.5, 0.5),
            clip: false,
            fade: [0.0; 4],
            z: 0,
            scroll: None,
            content: None,
            truncate: false,
            paint: None,
            paint_over: None,
            sense: Sense::NONE,
            focusable: false,
            disabled: false,
            takes: Takes::Nothing,
            cursor: None,
            flow: None,
            shared: None,
            access: None,
            ring: None,
        }
    }
}

const fn px(v: f32) -> LengthPercentage {
    LengthPercentage::length(v)
}

impl El {
    /// Children side by side, centred vertically.
    pub fn row() -> El {
        let mut e = El::default();
        e.style.display = Display::Flex;
        e.style.align_items = AlignItems::CENTER;
        e
    }
    /// Children on top of each other, stretched to the full width.
    pub fn col() -> El {
        let mut e = El::default();
        e.style.display = Display::Flex;
        e.style.flex_direction = FlexDirection::Column;
        e
    }
    pub fn text(text: impl Into<Cow<'static, str>>, style: TextStyle) -> El {
        let mut e = El { content: Some((text.into(), style, Fill::Solid(CLEAR))), ..Default::default() };
        if style.wrap {
            e.style.flex_shrink = 1.0;
        }
        e
    }
    /// An empty box to paint in.
    pub fn canvas(w: f32, h: f32, paint: impl FnOnce(&mut Painter, Rect) + 'static) -> El {
        El::row().size(w, h).paint(paint)
    }
    pub fn icon(icon: crate::icon::Icon, size: f32, color: Color) -> El {
        El::canvas(size, size, move |p, r| p.icon(icon, r.center(), size, 2.0, color))
    }
    /// Takes all spare room.
    pub fn spacer() -> El {
        El::row().grow(1.0)
    }

    /// Names the element. Needed when siblings come and go; must be unique among them.
    pub fn key(mut self, key: impl Key) -> El {
        self.key = Some(key.mix(7));
        self
    }
    pub fn color(mut self, c: impl Into<Fill>) -> El {
        if let Some(t) = &mut self.content {
            t.2 = c.into()
        }
        self
    }
    /// Text too long for its box fades out instead of spilling.
    pub fn truncate(mut self) -> El {
        self.truncate = true;
        self.style.min_size.width = LengthPercentageAuto::ZERO;
        self.style.flex_shrink = 1.0;
        self
    }

    // Layout.
    pub fn w(mut self, w: f32) -> El {
        self.style.size.width = length(w);
        self
    }
    pub fn h(mut self, h: f32) -> El {
        self.style.size.height = length(h);
        self
    }
    pub fn size(self, w: f32, h: f32) -> El {
        self.w(w).h(h)
    }
    pub fn w_full(mut self) -> El {
        self.style.size.width = percent(1.0);
        self
    }
    pub fn h_full(mut self) -> El {
        self.style.size.height = percent(1.0);
        self
    }
    pub fn min_w(mut self, w: f32) -> El {
        self.style.min_size.width = length(w);
        self
    }
    pub fn max_w(mut self, w: f32) -> El {
        self.style.max_size.width = length(w);
        self
    }
    pub fn min_h(mut self, h: f32) -> El {
        self.style.min_size.height = length(h);
        self
    }
    pub fn max_h(mut self, h: f32) -> El {
        self.style.max_size.height = length(h);
        self
    }
    /// Shares spare room with its siblings in proportion, starting from nothing.
    pub fn grow(mut self, k: f32) -> El {
        self.style.flex_grow = k;
        self.style.flex_shrink = 1.0;
        self.style.flex_basis = Dimension::length(0.0);
        self.style.min_size.width = LengthPercentageAuto::ZERO;
        self.style.min_size.height = LengthPercentageAuto::ZERO;
        self
    }
    pub fn shrink(mut self) -> El {
        self.style.flex_shrink = 1.0;
        self.style.min_size.width = LengthPercentageAuto::ZERO;
        self
    }
    pub fn gap(mut self, g: f32) -> El {
        self.style.gap = Size { width: px(g), height: px(g) };
        self
    }
    pub fn wrap(mut self) -> El {
        self.style.flex_wrap = FlexWrap::Wrap;
        self
    }
    pub fn pad(self, p: f32) -> El {
        self.pads([p; 4])
    }
    pub fn pad_xy(self, x: f32, y: f32) -> El {
        self.pads([y, x, y, x])
    }
    /// Top, right, bottom, left.
    pub fn pads(mut self, [t, r, b, l]: [f32; 4]) -> El {
        self.style.padding = taffy::Rect { left: px(l), right: px(r), top: px(t), bottom: px(b) };
        self
    }
    /// Top, right, bottom, left.
    pub fn margins(mut self, [t, r, b, l]: [f32; 4]) -> El {
        self.style.margin = taffy::Rect { left: length(l), right: length(r), top: length(t), bottom: length(b) };
        self
    }
    /// Alignment across the direction of the children.
    pub fn items(mut self, a: AlignItems) -> El {
        self.style.align_items = a;
        self
    }
    pub fn centered(mut self) -> El {
        self.style.align_items = AlignItems::CENTER;
        self.style.justify_content = JustifyContent::CENTER;
        self
    }
    pub fn between(mut self) -> El {
        self.style.justify_content = JustifyContent::SPACE_BETWEEN;
        self
    }
    /// Out of the flow, at a position inside the parent.
    pub fn at(mut self, x: f32, y: f32) -> El {
        self.style.position = Position::Absolute;
        self.style.inset = taffy::Rect { left: length(x), top: length(y), right: auto(), bottom: auto() };
        self
    }
    /// Out of the flow, pinned to the given sides: top, right, bottom, left.
    pub fn pin(mut self, sides: [Option<f32>; 4]) -> El {
        let s = |v: Option<f32>| v.map_or(auto(), length);
        self.style.position = Position::Absolute;
        self.style.inset = taffy::Rect { top: s(sides[0]), right: s(sides[1]), bottom: s(sides[2]), left: s(sides[3]) };
        self
    }
    pub fn cover(self) -> El {
        self.pin([Some(0.0); 4])
    }

    // Look.
    pub fn bg(mut self, f: impl Into<Fill>) -> El {
        self.fill = Some(f.into());
        self
    }
    pub fn radius(mut self, r: impl Into<Radii>) -> El {
        self.radii = r.into();
        self
    }
    pub fn border(mut self, w: f32, c: Color) -> El {
        (self.border, self.border_colors) = (w, [c; 2]);
        self
    }
    /// A hairline lit from above.
    pub fn edge(mut self, top: Color, bottom: Color) -> El {
        (self.border, self.border_colors) = (1.0, [top, bottom]);
        self
    }
    /// Draws the border over the children instead of under them.
    pub fn border_over(mut self) -> El {
        self.border_over = true;
        self
    }
    pub fn shadow(mut self, s: Shadow) -> El {
        self.shadows.push(s);
        self
    }
    pub fn glass(mut self, g: Glass) -> El {
        self.glass = Some(g);
        self
    }
    /// Fades every part on its own: cheap, right for things that do not overlap themselves.
    pub fn opacity(mut self, o: f32) -> El {
        self.opacity = o;
        self
    }
    /// Fades and blurs the subtree as one picture.
    pub fn layer(mut self, opacity: f32, blur: f32) -> El {
        self.layer = (opacity < 0.999 || blur > 0.05).then_some((opacity, blur));
        self
    }
    pub fn scale(mut self, k: f32) -> El {
        self.scale = k;
        self
    }
    /// Radians, clockwise.
    pub fn rotate(mut self, a: f32) -> El {
        self.rotate = a;
        self
    }
    pub fn shift(mut self, x: f32, y: f32) -> El {
        self.shift = vec2(x, y);
        self
    }
    /// The fixed point of scale and rotation, as a fraction of the box.
    pub fn origin(mut self, x: f32, y: f32) -> El {
        self.origin = vec2(x, y);
        self
    }
    pub fn clip(mut self) -> El {
        self.clip = true;
        self
    }
    /// Clips, and softens the top, right, bottom and left edge over that many pixels.
    pub fn fade_edges(mut self, fade: [f32; 4]) -> El {
        (self.clip, self.fade) = (true, fade);
        self
    }
    /// Drawn above siblings with a smaller number.
    pub fn z(mut self, z: i32) -> El {
        self.z = z;
        self
    }
    /// Paints over the background and under the children.
    pub fn paint(mut self, f: impl FnOnce(&mut Painter, Rect) + 'static) -> El {
        self.paint = Some(Box::new(f));
        self
    }
    /// Paints over the children.
    pub fn paint_over(mut self, f: impl FnOnce(&mut Painter, Rect) + 'static) -> El {
        self.paint_over = Some(Box::new(f));
        self
    }

    // Motion.
    /// Glides to its new place when the layout moves it.
    pub fn flow(mut self, m: Motion) -> El {
        self.flow = Some(m);
        self
    }
    /// Elements with the same key are one thing: when it turns up elsewhere it travels there.
    pub fn shared(mut self, key: impl Key, m: Motion) -> El {
        self.shared = Some((key.mix(3), m));
        self
    }

    // Behaviour.
    pub fn sense(mut self, s: Sense) -> El {
        self.sense = self.sense.and(s);
        self
    }
    pub fn focusable(mut self, takes: Takes) -> El {
        (self.focusable, self.takes) = (true, takes);
        self
    }
    pub fn disabled(mut self, d: bool) -> El {
        self.disabled = d;
        self
    }
    pub fn cursor(mut self, c: Cursor) -> El {
        self.cursor = Some(c);
        self
    }
    /// How far outside the box the focus ring sits. Negative hides it.
    pub fn ring(mut self, outset: f32) -> El {
        self.ring = Some(outset);
        self
    }
    /// Describes the element to screen readers.
    pub fn access(mut self, role: Role, label: impl Into<String>) -> El {
        let node = self.access.get_or_insert_with(|| Box::new(AxNode::new(role)));
        node.set_role(role);
        let label = label.into();
        if !label.is_empty() {
            node.set_label(label);
        }
        self
    }
    pub fn access_with(mut self, f: impl FnOnce(&mut AxNode)) -> El {
        f(self.access.get_or_insert_with(|| Box::new(AxNode::new(Role::GenericContainer))));
        self
    }
    pub fn access_toggled(self, on: bool) -> El {
        self.access_with(|n| n.set_toggled(if on { Toggled::True } else { Toggled::False }))
    }
}

/// What happened to one element since the last frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct Signal {
    pub clicks: u32,
    pub double: bool,
    pub secondary: bool,
    pub pressed: bool,
    pub released: bool,
    pub drag: Vec2,
    pub wheel: Vec2,
    pub keys: Vec<KeyPress>,
    pub commits: Vec<String>,
    pub preedit: Option<(String, Option<(usize, usize)>)>,
    pub files: Vec<PathBuf>,
    pub access: Vec<(Action, Option<ActionData>)>,
    pub blurred: bool,
}

/// How an element is being used right now.
#[derive(Clone, Copy, Debug)]
pub struct Response {
    pub id: Id,
    /// Where it was drawn last, in window coordinates; empty at first.
    pub rect: Rect,
    pub hovered: bool,
    /// The pointer went down on it and is still down.
    pub pressed: bool,
    pub focused: bool,
    /// Focused, and the user is on the keyboard.
    pub focus_visible: bool,
    pub(crate) clicked: bool,
    pub(crate) double: bool,
    pub(crate) secondary: bool,
    /// Moved while pressed, since the last frame.
    pub drag: Vec2,
    /// The press began or ended just now.
    pub down: bool,
    pub up: bool,
}

impl Response {
    pub fn clicked(&self) -> bool {
        self.clicked
    }
    pub fn double_clicked(&self) -> bool {
        self.double
    }
    pub fn right_clicked(&self) -> bool {
        self.secondary
    }
}

struct Node {
    el: El,
    id: Id,
    children: Vec<usize>,
    layout: taffy::NodeId,
    count: usize,
}

struct Hit {
    id: Id,
    parent: Option<usize>,
    rect: Rect,
    /// Window to local.
    inverse: Affine,
    clip: Rect,
    sense: Sense,
    cursor: Option<Cursor>,
    modal: bool,
}

struct Focusable {
    id: Id,
    takes: Takes,
    /// Which overlay it is in; 0 is the page.
    root: usize,
}

struct Slot {
    value: Box<dyn Any>,
    used: u64,
}

struct Live<const N: usize> {
    spring: SpringN<N>,
    frame: u64,
}

struct Tip {
    id: Id,
    text: String,
    since: f64,
}

/// What the window should do after a frame.
#[derive(Clone, Debug, PartialEq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
    Drag,
    Copy(String),
    /// Ask for the clipboard; it comes back as [`Event::Commit`].
    Paste,
    Title(String),
    /// Draws everything this much larger than the system asks for.
    Zoom(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wants {
    /// Something is still moving: draw again at the next refresh.
    pub frame: bool,
    /// Or at this time.
    pub at: Option<f64>,
    pub cursor: Cursor,
    /// Where text is being typed, if it is.
    pub ime: Option<Rect>,
}

/// The parts of a window's title bar the system draws or must know about, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Chrome {
    /// Room taken by the traffic lights.
    pub leading: f32,
    /// Room taken by the caption buttons, which [`crate::widgets::caption_buttons`] draws.
    pub trailing: f32,
    pub height: f32,
    pub maximized: bool,
    /// The caption button under the pointer (0 minimise, 1 maximise, 2 close) and whether it is
    /// down. Windows owns these events, because Snap Layouts hang off them.
    pub hover: Option<(u8, bool)>,
}

pub struct Ui {
    /// The window in logical pixels, and device pixels per logical pixel.
    pub size: Vec2,
    pub scale: f32,
    /// How much of `scale` is the user's wish, see [`WindowCommand::Zoom`]. What the system draws is not larger.
    pub zoom: f32,
    /// Seconds on the animation clock, and since the last frame.
    pub time: f64,
    pub dt: f32,
    /// Seconds between refreshes of the display.
    pub period: f32,
    /// The time of the input being handled, which may be later than the last frame.
    clock: f64,
    /// The last frame asked for another, so the clock did not stop in between.
    rolling: bool,
    /// Turns movement into short fades.
    pub reduced_motion: bool,
    pub theme: Theme,
    pub chrome: Chrome,
    /// The window has the keyboard.
    pub active_window: bool,
    pub mods: Mods,
    pub pointer: Option<Vec2>,
    /// Files being dragged over the window.
    pub files_over: Vec<PathBuf>,
    /// Toasts gather at the bottom of this part of the window; the whole window when absent.
    pub toast_area: Option<Rect>,

    pub(crate) text: Option<Box<TextSystem>>,
    tree: TaffyTree<usize>,
    nodes: Vec<Node>,
    stack: Vec<usize>,
    roots: Vec<(usize, bool)>,
    states: HashMap<(Id, TypeId), Slot>,
    /// Where things were drawn, and where they were the frame before.
    visual: HashMap<Id, Rect>,
    before: HashMap<Id, Rect>,
    hits: Vec<Hit>,
    order: Vec<Focusable>,
    signals: HashMap<Id, Signal>,
    free_keys: Vec<KeyPress>,
    /// Keys that nobody had the focus to take and that are still down.
    held: Vec<crate::input::Key>,
    hovered: Vec<Id>,
    pressed: Option<(Id, Vec2)>,
    /// How far the pointer went since it was pressed.
    travel: f32,
    last_click: (Id, f64, u32),
    focus: Option<Id>,
    keyboard: bool,
    wheel_target: Option<(Id, f64)>,
    pub(crate) toasts: Vec<crate::widgets::ToastState>,
    tip: Option<Tip>,
    tip_shown: f64,
    /// Pressed while the pointer stays on it: it has said enough.
    tip_spent: Option<Id>,
    again: bool,
    moving: bool,
    wake: Option<f64>,
    frame: u64,
    cursor: Cursor,
    pub(crate) ime: Option<Rect>,
    commands: Vec<WindowCommand>,
    access: Vec<(NodeId, AxNode)>,
    access_on: bool,
    /// Every line of text of the last frame and where it was drawn, for checks of what can be read.
    /// Only kept together with the accessibility tree.
    runs: Vec<(String, Rect)>,
    last_focus: Option<Id>,
}

impl Ui {
    pub fn new(text: TextSystem) -> Ui {
        Ui {
            size: vec2(800.0, 600.0),
            scale: 1.0,
            zoom: 1.0,
            time: 0.0,
            dt: 0.0,
            period: 1.0 / 60.0,
            clock: 0.0,
            rolling: false,
            reduced_motion: false,
            theme: Theme::default(),
            chrome: Chrome::default(),
            active_window: true,
            mods: Mods::default(),
            pointer: None,
            files_over: Vec::new(),
            toast_area: None,
            held: Vec::new(),
            text: Some(Box::new(text)),
            tree: TaffyTree::with_capacity(512),
            nodes: Vec::new(),
            stack: Vec::new(),
            roots: Vec::new(),
            states: HashMap::new(),
            visual: HashMap::new(),
            before: HashMap::new(),
            hits: Vec::new(),
            order: Vec::new(),
            signals: HashMap::new(),
            free_keys: Vec::new(),
            hovered: Vec::new(),
            pressed: None,
            travel: 0.0,
            last_click: (Id::ROOT, -1.0, 0),
            focus: None,
            keyboard: false,
            wheel_target: None,
            toasts: Vec::new(),
            tip: None,
            tip_shown: -10.0,
            tip_spent: None,
            again: false,
            moving: false,
            wake: None,
            frame: 0,
            cursor: Cursor::Default,
            ime: None,
            commands: Vec::new(),
            access: Vec::new(),
            access_on: false,
            runs: Vec::new(),
            last_focus: None,
        }
    }

    // ---- Building ----------------------------------------------------------------------------

    fn push(&mut self, mut el: El) -> usize {
        let parent = self.stack.last().copied();
        let id = match (el.key, parent) {
            (Some(key), Some(p)) => self.nodes[p].id.with(key as usize),
            (None, Some(p)) => self.nodes[p].id.with(("#", self.nodes[p].count)),
            (key, None) => Id(key.unwrap_or(1)),
        };
        if el.disabled {
            el.sense = Sense(el.sense.0 & (Sense::HOVER.0 | Sense::WINDOW.0));
            el.focusable = false;
            if let Some(a) = &mut el.access {
                a.set_disabled()
            }
        }
        let index = self.nodes.len();
        let layout = self.tree.new_leaf_with_context(el.style.clone(), index).expect("layout node");
        if let Some(p) = parent {
            self.nodes[p].children.push(index);
            self.nodes[p].count += 1;
            self.tree.add_child(self.nodes[p].layout, layout).expect("layout child");
        }
        self.nodes.push(Node { el, id, children: Vec::new(), layout, count: 0 });
        index
    }

    /// Adds an element without children.
    pub fn add(&mut self, el: El) -> Response {
        let i = self.push(el);
        self.response(self.nodes[i].id)
    }

    /// Adds an element under an id made elsewhere, for widgets that need it before they can say
    /// where they sit.
    pub fn add_as(&mut self, id: Id, el: El) -> Response {
        let i = self.push(el);
        self.nodes[i].id = id;
        self.response(id)
    }

    /// Adds an element and whatever `f` puts inside it.
    pub fn with<R>(&mut self, el: El, f: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
        let i = self.push(el);
        self.stack.push(i);
        let out = f(self);
        self.stack.pop();
        (self.response(self.nodes[i].id), out)
    }

    /// [`Ui::with`] under an id made elsewhere.
    pub fn with_as<R>(&mut self, id: Id, el: El, f: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
        let i = self.push(el);
        self.nodes[i].id = id;
        self.stack.push(i);
        let out = f(self);
        self.stack.pop();
        (self.response(id), out)
    }

    /// Counts frames since the start.
    pub fn frame_number(&self) -> u64 {
        self.frame
    }

    /// The id the next child with this key will get, to read its state before describing it.
    pub fn id(&self, key: impl Key) -> Id {
        let parent = self.stack.last().map_or(Id::ROOT, |&p| self.nodes[p].id);
        parent.with(key.mix(7) as usize)
    }

    /// Something above the page. A modal one keeps the pointer and the keyboard to itself.
    pub fn overlay<R>(&mut self, key: impl Key, modal: bool, f: impl FnOnce(&mut Ui) -> R) -> R {
        let id = Id::new("overlay").with(key);
        let stack = std::mem::take(&mut self.stack);
        let mut root = El::row().w_full().h_full().items(AlignItems::FLEX_START);
        root.key = Some(id.0);
        if modal {
            root = root.sense(Sense::HOVER);
        }
        let i = self.push(root);
        self.roots.push((i, modal));
        self.stack.push(i);
        let out = f(self);
        self.stack = stack;
        out
    }

    /// Changes the style of the element being filled, for what is only known after its children.
    pub fn restyle(&mut self, f: impl FnOnce(El) -> El) {
        if let Some(&i) = self.stack.last() {
            let el = f(std::mem::take(&mut self.nodes[i].el));
            let _ = self.tree.set_style(self.nodes[i].layout, el.style.clone());
            self.nodes[i].el = el;
        }
    }

    // ---- State -------------------------------------------------------------------------------

    /// Interface state of any type, kept while something asks for it.
    pub fn state<T: 'static, R>(&mut self, id: Id, new: impl FnOnce() -> T, f: impl FnOnce(&mut Ui, &mut T) -> R) -> R {
        let key = (id, TypeId::of::<T>());
        let mut slot = self.states.remove(&key).unwrap_or_else(|| Slot { value: Box::new(new()), used: 0 });
        slot.used = self.frame;
        let out = match slot.value.downcast_mut::<T>() {
            Some(v) => f(self, v),
            None => unreachable!("state is stored under its own type"),
        };
        self.states.insert(key, slot);
        out
    }

    /// A number that springs towards `to`. It starts there the first time.
    pub fn spring(&mut self, id: Id, to: f32, m: Motion) -> f32 {
        self.springs(id, [to], [to], m)[0]
    }
    /// Like [`Ui::spring`], but starts at `from` the first time: an entrance.
    pub fn spring_from(&mut self, id: Id, from: f32, to: f32, m: Motion) -> f32 {
        self.springs(id, [from], [to], m)[0]
    }
    /// 0 to 1 as a condition turns true.
    pub fn ease(&mut self, id: Id, on: bool, m: Motion) -> f32 {
        self.spring(id, on as u8 as f32, m)
    }
    pub fn springs<const N: usize>(&mut self, id: Id, from: [f32; N], to: [f32; N], m: Motion) -> [f32; N] {
        let (dt, frame, calm) = (self.dt, self.frame, self.reduced_motion && m.damping < 1.0);
        let new = || Live { spring: SpringN::at(from, m), frame };
        let (x, moving) = self.state(id, new, |_, s: &mut Live<N>| {
            s.spring.motion = m;
            s.spring.to = to;
            let mut moving = !s.spring.settled();
            if calm {
                s.spring.snap(to);
                moving = false;
            } else if s.frame != frame {
                s.frame = frame;
                moving = s.spring.step(dt);
            }
            (s.spring.x, moving)
        });
        self.moving |= moving;
        x
    }
    /// Puts a spring somewhere at once, for example under a finger.
    pub fn snap_spring<const N: usize>(&mut self, id: Id, x: [f32; N], m: Motion) {
        let frame = self.frame;
        self.state(id, || Live { spring: SpringN::at(x, m), frame }, |_, s: &mut Live<N>| s.spring.snap(x));
    }

    /// Runs something in and out. Keep describing it while this returns a number; 1 is fully in.
    pub fn presence(&mut self, id: Id, shown: bool, m: Motion) -> Option<f32> {
        let known = self.states.contains_key(&(id, TypeId::of::<Live<1>>()));
        if !shown && !known {
            return None;
        }
        let t = self.spring_from(id, 0.0, shown as u8 as f32, m);
        if !shown && t <= 0.001 {
            self.states.remove(&(id, TypeId::of::<Live<1>>()));
            return None;
        }
        Some(t)
    }

    /// Whether the last frame asked for another.
    pub fn is_moving(&self) -> bool {
        self.rolling
    }
    /// Draws another frame at the next refresh.
    pub fn animate(&mut self) {
        self.moving = true
    }
    /// Draws another frame in `seconds`, for carets and delays.
    pub fn wake_in(&mut self, seconds: f64) {
        let at = self.time + seconds;
        self.wake = Some(self.wake.map_or(at, |w| w.min(at)))
    }

    /// The scroll state of a region, to read it or move it from outside.
    pub fn scroll<R>(&mut self, id: Id, f: impl FnOnce(&mut Scroll) -> R) -> R {
        self.state(id, Scroll::default, |_, s| f(s))
    }

    /// Makes `el` a vertical scroll region and fills it. Returns where it is scrolled to.
    pub fn scroll_y(&mut self, el: El, f: impl FnOnce(&mut Ui)) -> (Response, f32) {
        let mut el = el.clip().sense(Sense::WHEEL);
        el.style.overflow.y = taffy::Overflow::Hidden;
        let i = self.push(el);
        let id = self.nodes[i].id;
        self.nodes[i].el.scroll = Some(id);
        let (dt, now, frame) = (self.dt, self.time, self.frame);
        struct Stepped(u64);
        let fresh = self.state(id, || Stepped(0), |_, s| std::mem::replace(&mut s.0, frame) != frame);
        let (offset, moving) = self.scroll(id, |s| {
            let moving = fresh && s.step(dt, now);
            (s.offset(), moving)
        });
        self.moving |= moving;
        self.stack.push(i);
        f(self);
        self.stack.pop();
        (self.response(id), offset)
    }

    // ---- Asking ------------------------------------------------------------------------------

    pub fn response(&mut self, id: Id) -> Response {
        let s = self.signals.get(&id);
        let (clicked, double, secondary, drag, down, up) = s
            .map_or((false, false, false, Vec2::ZERO, false, false), |s| {
                (s.clicks > 0, s.double, s.secondary, s.drag, s.pressed, s.released)
            });
        self.again |= clicked || double || secondary || down || up || drag != Vec2::ZERO;
        let focused = self.focus == Some(id) && self.active_window;
        let pressed = self.pressed.is_some_and(|p| p.0 == id);
        Response {
            id,
            rect: self.rect(id),
            hovered: self.hovered.contains(&id) && (self.pressed.is_none() || pressed),
            pressed,
            focused,
            focus_visible: focused && self.keyboard,
            clicked,
            double,
            secondary,
            drag,
            down,
            up,
        }
    }
    /// Where an element was drawn last, in window coordinates.
    pub fn rect(&self, id: Id) -> Rect {
        self.visual.get(&id).copied().unwrap_or_default()
    }
    pub(crate) fn take_signal(&mut self, id: Id) -> Option<Signal> {
        let s = self.signals.remove(&id);
        self.again |= s.is_some();
        s
    }
    /// Wheel movement over an element that listens to it.
    pub fn wheel(&mut self, id: Id) -> Vec2 {
        let d = self.signals.get_mut(&id).map_or(Vec2::ZERO, |s| std::mem::take(&mut s.wheel));
        self.again |= d != Vec2::ZERO;
        d
    }
    /// Keys pressed while the element had the focus.
    pub fn keys(&mut self, id: Id) -> Vec<KeyPress> {
        let k = self.signals.get_mut(&id).map_or_else(Vec::new, |s| std::mem::take(&mut s.keys));
        self.again |= !k.is_empty();
        k
    }
    /// What a screen reader asked the element to do.
    pub fn access_actions(&mut self, id: Id) -> Vec<(Action, Option<ActionData>)> {
        let k = self.signals.get_mut(&id).map_or_else(Vec::new, |s| std::mem::take(&mut s.access));
        self.again |= !k.is_empty();
        k
    }
    pub fn files(&mut self, id: Id) -> Vec<PathBuf> {
        let k = self.signals.get_mut(&id).map_or_else(Vec::new, |s| std::mem::take(&mut s.files));
        self.again |= !k.is_empty();
        k
    }
    /// A key nobody had the focus to take. True once per press.
    pub fn shortcut(&mut self, matches: impl Fn(&KeyPress) -> bool) -> bool {
        let Some(i) = self.free_keys.iter().position(matches) else { return false };
        self.free_keys.remove(i);
        self.again = true;
        true
    }
    /// Whether a letter nobody had the focus to take is still down, for things that last as long
    /// as a key is held.
    pub fn holds(&self, c: char) -> bool {
        self.held
            .iter()
            .any(|k| matches!(k, crate::input::Key::Character(s) if s.chars().flat_map(char::to_lowercase).eq([c])))
    }
    /// The same for a key with a name, such as Space.
    pub fn holds_key(&self, key: crate::input::NamedKey) -> bool {
        self.held.contains(&crate::input::Key::Named(key))
    }
    pub fn focused(&self) -> Option<Id> {
        self.focus
    }
    pub fn set_focus(&mut self, id: Option<Id>) {
        if self.focus != id {
            if let Some(old) = self.focus {
                self.signals.entry(old).or_default().blurred = true;
            }
            self.focus = id;
            self.moving = true;
        }
    }
    /// Whether a sheet or a menu is open: it has the pointer and the keyboard to itself.
    pub fn covered(&self) -> bool {
        self.hits.iter().any(|h| h.modal)
    }
    /// Whether the last input came from the keyboard.
    pub fn on_keyboard(&self) -> bool {
        self.keyboard
    }
    pub fn command(&mut self, c: WindowCommand) {
        self.commands.push(c)
    }
    pub fn take_commands(&mut self) -> Vec<WindowCommand> {
        std::mem::take(&mut self.commands)
    }
    /// For drawing a scene by hand.
    pub fn text_mut(&mut self) -> &mut TextSystem {
        self.text_system()
    }
    pub(crate) fn text_system(&mut self) -> &mut TextSystem {
        self.text.get_or_insert_with(Default::default)
    }
    /// How wide a line of text will be.
    pub fn measure(&mut self, text: &str, style: &TextStyle) -> Vec2 {
        self.text_system().layout(text, style, None).size
    }

    /// Shows `text` near the element when the pointer rests on it or the keyboard reaches it.
    pub fn tooltip(&mut self, r: &Response, text: impl Into<String>) {
        if r.pressed || r.clicked {
            self.tip_spent = Some(r.id)
        } else if !r.hovered && self.tip_spent == Some(r.id) {
            self.tip_spent = None
        }
        let wanted = (r.hovered || r.focus_visible) && self.tip_spent != Some(r.id);
        let known = self.tip.as_ref().is_some_and(|t| t.id == r.id);
        if wanted && !known {
            self.tip = Some(Tip { id: r.id, text: text.into(), since: self.time });
        } else if wanted && let Some(t) = &mut self.tip {
            t.text = text.into();
        } else if !wanted && known {
            self.tip = None
        }
    }

    // ---- Input -------------------------------------------------------------------------------

    fn signal(&mut self, id: Id) -> &mut Signal {
        self.signals.entry(id).or_default()
    }

    /// The topmost element at a point, then its ancestors.
    fn under(&self, p: Vec2) -> Vec<usize> {
        let modal = self.hits.iter().rposition(|h| h.modal).unwrap_or(0);
        let inside = |h: &Hit| h.clip.contains(p) && h.rect.contains(h.inverse.apply(p));
        let mut at = (modal..self.hits.len()).rev().find(|&i| inside(&self.hits[i]));
        let mut out = Vec::new();
        while let Some(i) = at {
            out.push(i);
            at = self.hits[i].parent;
        }
        out
    }

    fn hover(&mut self) -> bool {
        let over = self.pointer.map_or_else(Vec::new, |p| self.under(p));
        let ids: Vec<Id> =
            over.iter().filter(|&&i| self.hits[i].sense.has(Sense::HOVER)).map(|&i| self.hits[i].id).collect();
        self.cursor = over.iter().find_map(|&i| self.hits[i].cursor).unwrap_or(Cursor::Default);
        let changed = ids != self.hovered;
        self.hovered = ids;
        changed
    }

    /// Whether a press right now would go to a control rather than to the window.
    pub fn over_control(&self) -> bool {
        let over = self.pointer.map_or_else(Vec::new, |p| self.under(p));
        self.pressed.is_some() || over.iter().any(|&i| self.hits[i].sense.0 & (2 | 4) != 0)
    }

    /// Every listening area in paint order with whether it belongs to a modal layer.
    pub fn hit_rects(&self) -> impl Iterator<Item = (Rect, Sense, bool)> {
        self.hits.iter().map(|h| (h.clip.intersect(self.rect(h.id)), h.sense, h.modal))
    }

    /// Tells the interface what time it is before handing it events.
    pub fn tick(&mut self, now: f64) {
        self.clock = now.max(self.clock)
    }

    /// Takes one input event. Returns true if it calls for a frame.
    pub fn event(&mut self, e: Event) -> bool {
        match e {
            Event::Move(p) => {
                let before = self.pointer.replace(p);
                if let Some((id, last)) = self.pressed {
                    self.pressed = Some((id, p));
                    self.travel += (p - last).length();
                    self.signal(id).drag += p - last;
                    return true;
                }
                self.hover() || before.is_none() || !self.files_over.is_empty()
            }
            Event::Leave => {
                self.pointer = None;
                self.pressed.is_none() && self.hover()
            }
            Event::Down(button) => {
                self.keyboard = false;
                self.travel = 0.0;
                self.hover();
                let Some(p) = self.pointer else { return false };
                let over = self.under(p);
                let find = |s: Sense| over.iter().map(|&i| &self.hits[i]).find(|h| h.sense.has(s)).map(|h| h.id);
                if button == Button::Secondary {
                    if let Some(id) = find(Sense::CLICK) {
                        self.signal(id).secondary = true;
                    }
                    return true;
                }
                if button != Button::Primary {
                    return false;
                }
                let target = over.iter().map(|&i| &self.hits[i]);
                let target = target.clone().find(|h| h.sense.0 & (2 | 4) != 0).map(|h| h.id);
                let focus = over.iter().map(|&i| self.hits[i].id).find(|id| self.order.iter().any(|f| f.id == *id));
                let window = find(Sense::WINDOW);
                self.set_focus(focus);
                match target {
                    Some(id) => {
                        self.pressed = Some((id, p));
                        self.signal(id).pressed = true;
                    }
                    None if window.is_some() => {
                        let again = self.last_click.0 == Id(0) && self.clock - self.last_click.1 < 0.4;
                        self.last_click = (Id(0), if again { -1.0 } else { self.clock }, 0);
                        self.command(if again { WindowCommand::ToggleMaximize } else { WindowCommand::Drag });
                    }
                    None => {}
                }
                true
            }
            Event::Up(button) => {
                if button != Button::Primary {
                    return false;
                }
                let Some((id, p)) = self.pressed.take() else { return false };
                self.hover();
                let over = self.under(p).iter().any(|&i| self.hits[i].id == id && self.hits[i].sense.has(Sense::CLICK));
                let (last, at, count) = self.last_click;
                let (time, still) = (self.clock, self.travel < 5.0);
                let s = self.signal(id);
                s.released = true;
                if over {
                    let again = still && last == id && time - at < 0.4;
                    s.clicks += 1;
                    s.double |= again && count % 2 == 1;
                    // Two quick drags are not a double click.
                    self.last_click = (id, if still { time } else { -1.0 }, if again { count + 1 } else { 1 });
                }
                true
            }
            Event::Scroll(d, phase) => {
                if phase == ScrollPhase::Begin {
                    self.wheel_target = None
                }
                self.wheel_event(d, Some(phase))
            }
            Event::Wheel(d) => self.wheel_event(d, None),
            Event::Mods(m) => {
                self.mods = m;
                false
            }
            Event::Key(k) => {
                self.mods = k.mods;
                self.key(k);
                true
            }
            Event::KeyUp(k) => {
                let same = |h: &crate::input::Key| match (h, &k.key) {
                    // Shift may have been let go in between.
                    (crate::input::Key::Character(a), crate::input::Key::Character(b)) => a.eq_ignore_ascii_case(b),
                    (a, b) => a == b,
                };
                let before = self.held.len();
                self.held.retain(|h| !same(h));
                self.held.len() != before
            }
            Event::Preedit(text, cursor) => {
                let Some(id) = self.focus else { return false };
                self.signal(id).preedit = Some((text, cursor));
                true
            }
            Event::Commit(text) => {
                let Some(id) = self.focus else { return false };
                self.signal(id).commits.push(text);
                true
            }
            Event::FilesOver(files) => {
                self.files_over = files;
                true
            }
            Event::FilesGone => {
                self.files_over.clear();
                true
            }
            Event::FileDrop(file) => {
                self.files_over.clear();
                let over = self.pointer.map_or_else(Vec::new, |p| self.under(p));
                let target = over.iter().map(|&i| &self.hits[i]).find(|h| h.sense.has(Sense::FILES));
                // Dropped beside the target: if there is only one it was surely meant.
                let any = || self.hits.iter().rev().find(|h| h.sense.has(Sense::FILES));
                if let Some(id) = target.or_else(any).map(|h| h.id) {
                    self.signal(id).files.push(file);
                }
                true
            }
            Event::WindowFocus(on) => {
                self.active_window = on;
                if !on {
                    self.pressed = None;
                    self.held.clear();
                    self.mods = Mods::default();
                }
                true
            }
            Event::Access(r) => {
                let id = Id(r.target_node.0);
                match r.action {
                    Action::Click => self.signal(id).clicks += 1,
                    Action::Focus => {
                        self.keyboard = true;
                        self.set_focus(Some(id))
                    }
                    Action::Blur => self.set_focus(None),
                    Action::ScrollIntoView => self.reveal(id),
                    action => self.signal(id).access.push((action, r.data)),
                }
                true
            }
        }
    }

    fn wheel_event(&mut self, d: Vec2, phase: Option<ScrollPhase>) -> bool {
        // One gesture stays with the thing it started on. Above all its end: without it a list that was pulled past its edge
        // would stay there.
        let (last, ends) = (self.wheel_target, phase == Some(ScrollPhase::End));
        let latched = last.filter(|t| ends || self.clock - t.1 < 0.35).map(|t| t.0);
        let target = latched.or_else(|| {
            let over = self.under(self.pointer?).into_iter().map(|i| &self.hits[i]);
            let wheel: Vec<Id> = over.filter(|h| h.sense.has(Sense::WHEEL)).map(|h| h.id).collect();
            wheel.into_iter().find(|&id| !self.is_scroll(id) || self.can_scroll(id))
        });
        let Some(id) = target else { return false };
        self.wheel_target = Some((id, self.clock));
        // After a rest it went on somewhere else.
        if let Some((old, _)) = last.filter(|l| l.0 != id && self.is_scroll(l.0)) {
            let now = self.clock;
            self.scroll(old, |s| s.wheel_pixels(0.0, ScrollPhase::End, now))
        }
        if !self.is_scroll(id) {
            self.signal(id).wheel += if phase.is_some() { d } else { d * 40.0 };
            return true;
        }
        let now = self.clock;
        self.scroll(id, |s| match phase {
            Some(phase) => s.wheel_pixels(d.y, phase, now),
            None => s.wheel_lines(d.y, now),
        });
        self.tip = None;
        true
    }

    fn is_scroll(&self, id: Id) -> bool {
        self.states.contains_key(&(id, TypeId::of::<Scroll>()))
    }
    fn can_scroll(&mut self, id: Id) -> bool {
        self.scroll(id, |s| s.max > 0.5)
    }

    fn key(&mut self, k: KeyPress) {
        let named = |n: NamedKey| k.is(n);
        let takes =
            self.focus.and_then(|id| self.order.iter().find(|f| f.id == id)).map_or(Takes::Nothing, |f| f.takes);
        let activate = named(NamedKey::Enter) || named(NamedKey::Space);
        let arrows = [
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
            NamedKey::ArrowUp,
            NamedKey::ArrowDown,
            NamedKey::Home,
            NamedKey::End,
            NamedKey::PageUp,
            NamedKey::PageDown,
        ]
        .into_iter()
        .any(named);
        if named(NamedKey::Tab) && takes != Takes::All {
            self.keyboard = true;
            return self.tab(k.mods.shift);
        }
        self.keyboard |= arrows || activate;
        let plain = !k.mods.ctrl && !k.mods.logo;
        let editing = plain
            || arrows
            || ["a", "c", "v", "x", "z", "y"]
                .iter()
                .any(|c| k.mods.command() && k.is_char(c.chars().next().unwrap_or(' ')))
            || named(NamedKey::Backspace)
            || named(NamedKey::Delete);
        let mine = match takes {
            Takes::Nothing => false,
            Takes::Activate => activate && plain,
            Takes::Arrows => (activate || arrows) && plain,
            Takes::Text => editing && !named(NamedKey::Escape),
            Takes::All => true,
        };
        match self.focus {
            Some(id) if mine => {
                if activate && !k.repeat && matches!(takes, Takes::Activate | Takes::Arrows) {
                    self.signal(id).clicks += 1
                }
                self.signal(id).keys.push(k)
            }
            _ => {
                if !k.repeat {
                    self.held.push(k.key.clone())
                }
                self.free_keys.push(k)
            }
        }
    }

    fn tab(&mut self, back: bool) {
        let top = self.order.iter().map(|f| f.root).max().unwrap_or(0);
        let modal = self.hits.iter().any(|h| h.modal);
        let ring: Vec<Id> = self.order.iter().filter(|f| !modal || f.root == top).map(|f| f.id).collect();
        if ring.is_empty() {
            return;
        }
        let at = self.focus.and_then(|id| ring.iter().position(|r| *r == id));
        let n = ring.len();
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.set_focus(Some(ring[next]));
        self.reveal(ring[next]);
    }

    /// Scrolls whatever holds the element until it can be seen.
    pub fn reveal(&mut self, id: Id) {
        let Some(mut i) = self.hits.iter().position(|h| h.id == id) else { return };
        let r = self.rect(id);
        while let Some(p) = self.hits[i].parent {
            i = p;
            let (sid, view) = (self.hits[i].id, self.rect(self.hits[i].id));
            if self.is_scroll(sid) {
                self.scroll(sid, |s| {
                    // Judge by where a glide that is under way will end.
                    let y = r.y - (s.target() - s.offset());
                    let (above, below) = (view.y + 60.0 - y, y + r.h - view.bottom() + 50.0);
                    if above > 0.0 {
                        s.glide_to(s.target() - above, crate::motion::FLUID)
                    } else if below > 0.0 {
                        s.glide_to(s.target() + below, crate::motion::FLUID)
                    }
                });
                self.moving = true;
            }
        }
    }

    // ---- One frame ---------------------------------------------------------------------------

    /// Describes, lays out and paints the interface at `time`. Returns what is needed next.
    pub fn run(&mut self, time: f64, scene: &mut Scene, app: &mut dyn FnMut(&mut Ui)) -> Wants {
        // After a rest things start from a standstill, one ordinary frame in.
        self.dt = match (self.frame, self.rolling) {
            (0, _) => 0.0,
            (_, false) => self.period,
            _ => (time - self.time).clamp(0.0, 0.05) as f32,
        };
        self.time = time;
        self.tick(time);
        self.frame += 1;
        self.moving = self.text_system().begin_frame();
        self.wake = None;
        for pass in 0..4 {
            self.again = false;
            self.ime = None;
            self.tree.clear();
            self.nodes.clear();
            self.stack.clear();
            self.roots.clear();
            self.push(El::col().w_full().h_full());
            self.roots.push((0, false));
            self.stack.push(0);
            app(self);
            self.stack.truncate(1);
            crate::widgets::toasts(self);
            self.tip_layer();
            // Whoever wanted this frame's events has read them by now.
            self.signals.clear();
            self.free_keys.clear();
            if !self.again || pass == 3 {
                break;
            }
        }
        self.layout();
        self.place(scene);
        self.moving |= self.hover() || scene.unsnapped;
        // Springs live while they are used; scroll positions and the like for a while longer.
        let frame = self.frame;
        if frame.is_multiple_of(64) {
            self.states.retain(|_, s| frame - s.used < 512);
        }
        self.rolling = self.moving;
        Wants { frame: self.moving, at: self.wake, cursor: self.cursor, ime: self.ime }
    }

    fn layout(&mut self) {
        let mut text = self.text.take().unwrap_or_default();
        let (nodes, size) = (&self.nodes, self.size);
        for &(root, _) in &self.roots {
            let space = Size { width: AvailableSpace::Definite(size.x), height: AvailableSpace::Definite(size.y) };
            let _ = self.tree.compute_layout_with_measure(self.nodes[root].layout, space, |input, _, index, style| {
                taffy::compute_leaf_layout(
                    input,
                    style,
                    |_, _| 0.0,
                    |known, space| {
                        let Some((s, style, _)) = index.and_then(|i| nodes[*i].el.content.as_ref()) else {
                            return Size::ZERO;
                        };
                        let width = known.width.or(match space.width {
                            AvailableSpace::Definite(w) => Some(w),
                            AvailableSpace::MinContent => Some(0.0),
                            AvailableSpace::MaxContent => None,
                        });
                        let l = text.layout(s, style, if style.wrap { width } else { None });
                        Size { width: known.width.unwrap_or(l.size.x.ceil()), height: known.height.unwrap_or(l.size.y) }
                    },
                )
            });
        }
        self.text = Some(text);
    }

    fn place(&mut self, scene: &mut Scene) {
        self.hits.clear();
        self.order.clear();
        self.access.clear();
        self.runs.clear();
        self.before = std::mem::take(&mut self.visual);
        scene.begin((self.size.x * self.scale).round() as u32, (self.size.y * self.scale).round() as u32, self.scale);
        let mut text = self.text.take().unwrap_or_default();
        let mut nodes: Vec<Option<Node>> = std::mem::take(&mut self.nodes).into_iter().map(Some).collect();
        let mut p = Painter::new(scene, &mut text);
        let window = rect(0.0, 0.0, self.size.x, self.size.y);
        let mut top = Vec::new();
        for (index, (root, modal)) in std::mem::take(&mut self.roots).into_iter().enumerate() {
            if modal {
                // What lies behind it is out of reach for the pointer, and so it is for a screen reader.
                top.clear()
            }
            let at = Place { origin: Vec2::ZERO, hit: None, clip: window, root: index, modal };
            self.place_node(&mut nodes, root, at, &mut p, &mut top);
        }
        self.focus_ring(&mut p);
        self.text = Some(text);
        if self.access_on {
            let mut root = AxNode::new(Role::Window);
            root.set_children(top);
            self.access.push((NodeId(0), root));
        }
        // Things that left the screen lose the focus.
        if let Some(id) = self.focus
            && !self.order.iter().any(|f| f.id == id)
            && !self.states.contains_key(&(id, TypeId::of::<KeepFocus>()))
        {
            self.focus = None;
        }
    }

    fn place_node(
        &mut self,
        nodes: &mut Vec<Option<Node>>,
        index: usize,
        at: Place,
        p: &mut Painter,
        access: &mut Vec<NodeId>,
    ) {
        let Some(mut node) = nodes[index].take() else { return };
        let (id, frame) = (node.id, self.frame);
        let l = *self.tree.layout(node.layout).expect("layout");
        let mut r = rect(at.origin.x + l.location.x, at.origin.y + l.location.y, l.size.width, l.size.height);
        let el = &mut node.el;

        if let Some(m) = el.flow {
            let to = [l.location.x, l.location.y];
            let [x, y] = self.springs(id.with("flow"), to, to, m.px());
            r = r.at(at.origin.x + x, at.origin.y + y);
        }
        let mut inner = Affine::IDENTITY;
        let mut own = r;
        if let Some((key, m)) = el.shared {
            own = self.travel(Id(key), id, r, p, m);
            let k = (own.w / r.w.max(1.0)).min(own.h / r.h.max(1.0));
            inner = Affine::translate(own.center()) * Affine::scale(k, k) * Affine::translate(-r.center());
        }
        let mut m = Affine::IDENTITY;
        if el.scale != 1.0 || el.rotate != 0.0 {
            let c = vec2(own.x + own.w * el.origin.x, own.y + own.h * el.origin.y);
            m = (Affine::rotate(el.rotate) * Affine::scale(el.scale, el.scale)).around(c);
        }
        if el.shift != Vec2::ZERO {
            m = Affine::translate(el.shift) * m;
        }

        // Remember where it lands in the window.
        let to_window = Affine::scale(1.0 / self.scale, 1.0 / self.scale) * p.matrix() * m;
        let visual = to_window.bounds(own);
        self.visual.insert(id, visual);
        let still = self.before.get(&id).is_none_or(|b| (b.origin() - visual.origin()).length() < 0.002);

        let mut hit = at.hit;
        if (el.sense != Sense::NONE || el.focusable) && p.opacity() * el.opacity > 0.01 {
            self.hits.push(Hit {
                id,
                parent: at.hit,
                rect: own,
                inverse: to_window.inverse(),
                clip: at.clip,
                sense: el.sense,
                cursor: el.cursor,
                modal: at.modal,
            });
            hit = Some(self.hits.len() - 1);
        }
        if el.focusable {
            self.order.push(Focusable { id, takes: el.takes, root: at.root });
            if self.focus == Some(id)
                && let Some(ring) = el.ring
            {
                self.state(id, || RingShape(0.0, Radii::default()), |_, s| *s = RingShape(ring, el.radii));
            }
        }
        let mut below = Vec::new();
        let here = Place {
            origin: r.origin(),
            hit,
            clip: if el.clip { at.clip.intersect(visual) } else { at.clip },
            modal: false,
            ..at
        };

        let (opacity, layer, clip, fade, radii) = (el.opacity, el.layer, el.clip, el.fade, el.radii);
        let old_snap = std::mem::replace(&mut p.snap, still);
        p.with_transform(m, |p| {
            p.with_opacity(opacity, |p| {
                let mut body = |p: &mut Painter| {
                    let el = &mut node.el;
                    for s in &el.shadows {
                        p.shadow(own, el.radii, *s)
                    }
                    if let Some(g) = el.glass {
                        p.glass(own, el.radii, g)
                    }
                    let border = Quad {
                        rect: own,
                        radii: el.radii,
                        smooth: el.smooth,
                        fill: Fill::Solid(CLEAR),
                        border: el.border,
                        border_colors: el.border_colors,
                    };
                    match el.fill {
                        Some(fill) if el.border_over => p.quad(Quad { fill, border: 0.0, ..border }),
                        Some(fill) => p.quad(Quad { fill, ..border }),
                        None if el.border > 0.0 && !el.border_over => p.quad(border),
                        None => {}
                    }
                    if let Some(f) = el.paint.take() {
                        f(p, own)
                    }
                    if let Some((s, style, fill)) = el.content.take() {
                        let truncate = el.truncate;
                        if self.access_on && p.opacity() > 0.0 && at.clip.contains(visual.origin()) && at.clip.contains(vec2(visual.right(), visual.bottom())) {
                            self.runs.push((s.to_string(), visual))
                        }
                        self.place_text(p, &s, &style, fill, own, truncate);
                    }
                    let mut kids = std::mem::take(&mut node.children);
                    if !kids.is_empty() {
                        let z = |i: &usize| nodes[*i].as_ref().map_or(0, |n| n.el.z);
                        if kids.iter().any(|i| z(i) != 0) {
                            kids.sort_by_key(z)
                        }
                        let mut here = here;
                        if let Some(sid) = node.el.scroll {
                            let content = l.scrollable_overflow_rect.bottom().max(l.size.height);
                            let offset = self.scroll(sid, |s| {
                                (s.view, s.max) = (r.h, (content - r.h).max(0.0));
                                s.offset()
                            });
                            // Whole device pixels keep hairlines and text sharp while scrolling.
                            here.origin.y -= (offset * self.scale).round() / self.scale;
                        }
                        let mut inside = |p: &mut Painter| {
                            for &k in &kids {
                                self.place_node(nodes, k, here, p, &mut below)
                            }
                        };
                        p.with_transform(inner, |p| if clip { p.with_clip(r, radii, fade, inside) } else { inside(p) });
                    }
                    let el = &mut node.el;
                    if let Some(f) = el.paint_over.take() {
                        f(p, own)
                    }
                    if el.border_over && el.border > 0.0 {
                        p.quad(border)
                    }
                };
                match layer {
                    Some((o, blur)) => p.layer(own.inset(-60.0), o, blur, body),
                    None => body(p),
                }
            })
        });
        p.snap = old_snap;

        if self.access_on
            && let Some(mut a) = node.el.access.take()
        {
            let s = visual;
            let k = self.scale as f64;
            a.set_bounds(accesskit::Rect {
                x0: s.x as f64 * k,
                y0: s.y as f64 * k,
                x1: s.right() as f64 * k,
                y1: s.bottom() as f64 * k,
            });
            if node.el.focusable {
                a.add_action(Action::Focus);
            }
            if node.el.sense.has(Sense::CLICK) {
                a.add_action(Action::Click);
            }
            if at.modal {
                a.set_modal();
            }
            a.set_children(below);
            let nid = NodeId(id.0);
            self.access.push((nid, *a));
            access.push(nid);
        } else {
            access.append(&mut below)
        }
        let _ = frame;
    }

    fn place_text(&mut self, p: &mut Painter, s: &str, style: &TextStyle, fill: Fill, r: Rect, truncate: bool) {
        let fill = if fill == Fill::Solid(CLEAR) { Fill::Solid(self.theme.text) } else { fill };
        let l = p.text.layout(s, style, Some(r.w));
        if truncate && l.size.x > r.w + 0.5 {
            return p.with_clip(r.inset(-0.5), Radii::default(), [0.0, 18.0, 0.0, 0.0], |p| {
                p.text_layout(&l, r.origin(), fill)
            });
        }
        let y = r.y + (r.h - l.size.y).max(0.0) * 0.5;
        p.text_layout(&l, vec2(r.x, y), fill)
    }

    /// The window rectangle of a shared element, on its way from where it last was.
    fn travel(&mut self, key: Id, owner: Id, r: Rect, p: &Painter, m: Motion) -> Rect {
        struct Trip {
            owner: Id,
            seen: u64,
            spring: SpringN<4>,
            travelling: bool,
        }
        let local = Affine::scale(1.0 / self.scale, 1.0 / self.scale) * p.matrix();
        let to = local.bounds(r);
        let to_a = [to.x, to.y, to.w, to.h];
        let (dt, frame, calm) = (self.dt, self.frame, self.reduced_motion);
        let new = || Trip { owner, seen: frame, spring: SpringN::at(to_a, m.px()), travelling: false };
        let (x, moving) = self.state(key, new, |_, t: &mut Trip| {
            if t.owner != owner {
                t.owner = owner;
                // Only something that was on screen a moment ago can travel.
                t.travelling = frame - t.seen <= 2 && !calm;
            }
            t.spring.to = to_a;
            if t.travelling && t.seen != frame {
                t.travelling = t.spring.step(dt);
            } else if !t.travelling {
                t.spring.snap(to_a);
            }
            t.seen = frame;
            (t.spring.x, t.travelling)
        });
        self.moving |= moving;
        if !moving {
            return r;
        }
        local.inverse().bounds(rect(x[0], x[1], x[2], x[3]))
    }

    /// One ring for the whole window: it glides from control to control.
    fn focus_ring(&mut self, p: &mut Painter) {
        let id = Id::new("focus-ring");
        let on = self.keyboard && self.active_window && self.focus.is_some();
        let target = self.focus.map(|f| {
            let shape = self.state(f, || RingShape(3.0, Radii::from(8.0)), |_, s| *s);
            (self.rect(f), shape)
        });
        let was = self.last_focus;
        let shown = self.ease(id, on && target.is_some_and(|t| t.1.0 >= 0.0), QUICK);
        if let Some((r, RingShape(outset, radii))) = target {
            let r = r.inset(-outset);
            let to = [r.x, r.y, r.w, r.h, (radii.0[0] + outset).min(r.h * 0.5)];
            let far = id.with("rect");
            if was.is_none() || shown < 0.05 {
                self.snap_spring(far, to, SNAPPY.px());
            }
            let [x, y, w, h, radius] = self.springs(far, to, to, SNAPPY.px());
            if was == self.focus && !self.moving {
                self.snap_spring(far, to, SNAPPY.px());
            }
            let c = self.theme.accent;
            p.with_opacity(shown, |p| {
                p.quad(Quad::new(rect(x, y, w, h), CLEAR).radius(radius).border(2.0, c));
            });
        }
        self.last_focus = self.focus;
    }

    fn tip_layer(&mut self) {
        let id = Id::new("tooltip");
        // The second tip in a row needs no patience.
        let delay = if self.time - self.tip_shown < 0.35 { 0.05 } else { 0.55 };
        let due = self.tip.as_ref().map(|t| t.since + delay);
        let show = due.is_some_and(|d| self.time >= d);
        if let Some(d) = due
            && !show
        {
            self.wake_in(d - self.time)
        }
        struct Last(String, Rect);
        if let (true, Some(t)) = (show, &self.tip) {
            self.tip_shown = self.time;
            let last = Last(t.text.clone(), self.rect(t.id));
            self.state(id, || Last(String::new(), Rect::default()), |_, s| *s = last);
        }
        let Some(k) = self.presence(id.with("in"), show, QUICK) else { return };
        let (text, r) = self.state(id, || Last(String::new(), Rect::default()), |_, s| (s.0.clone(), s.1));
        let style = crate::theme::type_::SMALL.weight(560.0);
        let size = self.measure(&text, &style) + vec2(22.0, 13.0);
        let below = r.y < size.y + 16.0;
        let y = if below { r.bottom() + 9.0 } else { r.y - size.y - 9.0 };
        let x = (r.center().x - size.x * 0.5).clamp(8.0, (self.size.x - size.x - 8.0).max(8.0));
        let hue = self.theme.hue;
        self.overlay("tooltip", false, |ui| {
            let el = El::row().at(x, y).size(size.x, size.y).centered().radius(size.y * 0.5);
            let el = el.bg(Color::lch(0.95, 0.018, hue)).shadow(Shadow::new(
                Color::lch(0.1, 0.02, hue).alpha(0.45),
                10.0,
                5.0,
            ));
            let el = el.opacity(k).scale(0.9 + 0.1 * k).origin(0.5, if below { 0.0 } else { 1.0 });
            ui.with(el, |ui| ui.add(El::text(text, style).color(Color::lch(0.24, 0.04, hue))));
        });
    }

    // ---- Accessibility -----------------------------------------------------------------------

    /// Builds the accessibility tree from the next frame on.
    pub fn set_access(&mut self, on: bool) {
        self.access_on = on;
    }
    /// The whole tree as of the last frame.
    pub fn access_tree(&self, title: &str) -> accesskit::TreeUpdate {
        let mut nodes = self.access.clone();
        match nodes.last_mut() {
            Some((_, root)) => root.set_label(title),
            None => nodes.push((NodeId(0), AxNode::new(Role::Window))),
        }
        // Children come before their parent. Without what lies behind a sheet.
        let mut known: std::collections::HashSet<NodeId> = [NodeId(0)].into();
        let mut kept = Vec::with_capacity(nodes.len());
        for (id, n) in nodes.into_iter().rev() {
            if known.contains(&id) {
                known.extend(n.children().iter().copied());
                kept.push((id, n))
            }
        }
        kept.reverse();
        let nodes = kept;
        let focus = self.focus.map(|f| NodeId(f.0)).filter(|f| nodes.iter().any(|n| n.0 == *f));
        accesskit::TreeUpdate {
            nodes,
            tree: Some(accesskit::TreeInfo::new(NodeId(0))),
            tree_id: accesskit::TreeId::ROOT,
            focus: focus.unwrap_or(NodeId(0)),
        }
    }
    /// Finds an element by its accessible name, as tests and screen readers do.
    pub fn find(&self, label: &str) -> Option<Rect> {
        self.access.iter().find(|n| n.1.label() == Some(label)).map(|n| self.rect(Id(n.0.0)))
    }

    /// Every element with this accessible name.
    pub fn rects(&self, label: &str) -> Vec<Rect> {
        self.access.iter().filter(|n| n.1.label() == Some(label)).map(|n| self.rect(Id(n.0.0))).collect()
    }

    /// Every line of text on screen, and where it is.
    pub fn texts(&self) -> &[(String, Rect)] {
        &self.runs
    }

    /// Every accessible name on screen.
    pub fn names(&self) -> Vec<&str> {
        self.access.iter().filter_map(|n| n.1.label()).collect()
    }

    // ---- Small helpers -----------------------------------------------------------------------

    /// A line of text in the default colour.
    pub fn label(&mut self, text: impl Into<Cow<'static, str>>, style: TextStyle) -> Response {
        let text = text.into();
        let el = El::text(text.clone(), style).access(Role::Label, &*text);
        self.add(el.access_with(|n| n.set_value(&*text)))
    }
    /// Text that reads as a paragraph and wraps.
    pub fn paragraph(&mut self, text: impl Into<Cow<'static, str>>) -> Response {
        let (text, color) = (text.into(), self.theme.soft);
        let el = El::text(text.clone(), crate::theme::type_::BODY.wrap().align(Align::Start)).color(color);
        self.add(el.access(Role::Paragraph, "").access_with(|n| n.set_value(&*text)))
    }
    /// Where the title bar would be: drag to move the window, double-click to zoom it.
    pub fn title_bar(&mut self, f: impl FnOnce(&mut Ui)) {
        let c = self.chrome;
        let el = El::row().pads([0.0, c.trailing + 12.0, 0.0, c.leading.max(16.0)]).h(c.height.max(40.0)).w_full();
        self.with(el.sense(Sense::WINDOW).key("title-bar"), f);
    }
    /// A translucent lift for things under the pointer.
    pub fn lift(&self, t: f32) -> Color {
        self.theme.surface.lerp(self.theme.surface_hover, t)
    }
    /// White at a strength, for lines and sheens.
    pub fn sheen(&self, a: f32) -> Color {
        WHITE.alpha(a)
    }
}

#[derive(Clone, Copy)]
struct Place {
    origin: Vec2,
    hit: Option<usize>,
    clip: Rect,
    root: usize,
    modal: bool,
}

#[derive(Clone, Copy)]
struct RingShape(f32, Radii);

/// Marks a focused element that may be scrolled out of a virtual list without losing the focus.
pub(crate) struct KeepFocus;
