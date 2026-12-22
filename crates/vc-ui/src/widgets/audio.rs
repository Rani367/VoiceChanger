//! Seeing sound: a level meter and a waveform to scrub and select in.
use crate::input::{Cursor, NamedKey as K};
use crate::prelude::*;
use std::{ops::Range, rc::Rc};

/// How loud something is, 0 to 1, with the ballistics of a good meter and a mark that holds the peak.
pub struct LevelMeter {
    label: &'static str,
    level: f32,
    height: f32,
}

impl LevelMeter {
    pub fn new(label: &'static str, level: f32) -> Self {
        Self { label, level, height: 10.0 }
    }
    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }
    pub fn show(self, ui: &mut Ui) {
        struct Meter {
            level: f32,
            peak: f32,
            held: f64,
            frame: u64,
        }
        let id = ui.id(self.label);
        let (dt, now, frame) = (ui.dt, ui.time, ui.frame_number());
        let to = self.level.clamp(0.0, 1.0);
        let (level, peak) = ui.state(
            id,
            || Meter { level: 0.0, peak: 0.0, held: now, frame: 0 },
            |_, m| {
                if m.frame != frame {
                    m.frame = frame;
                    let speed = if to > m.level { 38.0 } else { 7.0 };
                    m.level += (to - m.level) * (1.0 - (-dt * speed).exp());
                    if m.level < 0.002 && to == 0.0 {
                        m.level = 0.0
                    }
                    if m.level >= m.peak {
                        (m.peak, m.held) = (m.level, now)
                    } else if now - m.held > 0.9 {
                        m.peak = (m.peak - dt * 0.6).max(m.level)
                    }
                }
                (m.level, m.peak)
            },
        );
        if level > 0.0 || peak > 0.0 {
            ui.animate()
        }
        let t = ui.theme;
        let el = El::row().key(self.label).w_full().h(self.height).access(Role::Meter, self.label).access_with(|n| {
            n.set_numeric_value((to * 100.0) as f64);
            n.set_min_numeric_value(0.0);
            n.set_max_numeric_value(100.0);
        });
        ui.add(el.paint(move |p, r| {
            // Thin bars: each fills on its own, so the edge of the level is never a hard step.
            let n = (r.w / 6.0).floor().max(4.0);
            let pitch = r.w / n;
            let hot = |x: f32| {
                let a = t.accent.lerp(t.warn, ((x - 0.70) / 0.14).clamp(0.0, 1.0));
                a.lerp(t.bad, ((x - 0.88) / 0.06).clamp(0.0, 1.0))
            };
            for i in 0..n as usize {
                let x = (i as f32 + 0.5) / n;
                let on = ((level - x) * n + 0.5).clamp(0.0, 1.0);
                let mark = (1.0 - ((peak - x) * n).abs()).clamp(0.0, 1.0) * (peak > 0.02) as u8 as f32;
                let k = on.max(mark * 0.9);
                let h = r.h * (0.72 + 0.28 * on);
                let bar = rect(r.x + i as f32 * pitch + 1.0, r.center().y - h * 0.5, pitch - 2.0, h);
                p.quad(Quad::new(bar, WHITE.alpha(0.13).lerp(hot(x), k)).radius(1.6).smooth(0.0));
            }
        }));
    }
}

/// What the user did in a [`Waveform`]. Positions run from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub enum WaveformEvent {
    Seek(f32),
    Select(Option<Range<f32>>),
}

/// A recording: click to move the playhead, drag to select, drag the ends of a selection to trim it.
pub struct Waveform {
    label: &'static str,
    peaks: Rc<[f32]>,
    playhead: Option<f32>,
    selection: Option<Range<f32>>,
    height: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    None,
    /// Went down here; not yet known whether this is a click or a drag.
    New(f32),
    Sweep(f32),
    Start,
    End,
}

impl Waveform {
    /// `peaks` are loudness values from 0 to 1, evenly spaced over the recording.
    pub fn new(label: &'static str, peaks: Rc<[f32]>) -> Self {
        Self { label, peaks, playhead: None, selection: None, height: 84.0 }
    }
    pub fn playhead(mut self, at: f32) -> Self {
        self.playhead = Some(at);
        self
    }
    pub fn selection(mut self, s: Option<Range<f32>>) -> Self {
        self.selection = s;
        self
    }
    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }
    pub fn show(self, ui: &mut Ui) -> Option<WaveformEvent> {
        let id = ui.id(self.label);
        let r = ui.response(id);
        let at = |x: f32| ((x - r.rect.x) / r.rect.w.max(1.0)).clamp(0.0, 1.0);
        let pointer = ui.pointer.map(|p| p.x);
        let near = |x: f32| {
            let s = self.selection.as_ref()?;
            let d = |f: f32| (r.rect.x + f * r.rect.w - x).abs();
            let (a, b) = (d(s.start), d(s.end));
            (a.min(b) < 9.0).then_some(if a <= b { Grab::Start } else { Grab::End })
        };
        let mut event = None;
        let mut grab = ui.state(id, || Grab::None, |_, g| *g);
        if let Some(x) = pointer {
            if r.down {
                grab = near(x).unwrap_or(Grab::New(x))
            }
            if r.pressed && r.drag != Vec2::ZERO {
                if let Grab::New(from) = grab
                    && (x - from).abs() > 4.0
                {
                    grab = Grab::Sweep(at(from))
                }
                let span = |a: f32, b: f32| Some(a.min(b)..a.max(b));
                let s = self.selection.clone().unwrap_or(0.0..0.0);
                let next = match grab {
                    Grab::Sweep(from) => span(from, at(x)),
                    Grab::Start => {
                        if at(x) > s.end {
                            grab = Grab::End
                        }
                        span(at(x), s.end)
                    }
                    Grab::End => {
                        if at(x) < s.start {
                            grab = Grab::Start
                        }
                        span(s.start, at(x))
                    }
                    _ => None,
                };
                event = next.map(|s| WaveformEvent::Select(Some(s)));
            }
            if r.up {
                if let Grab::New(from) = grab {
                    event = Some(if self.selection.is_some() {
                        WaveformEvent::Select(None)
                    } else {
                        WaveformEvent::Seek(at(from))
                    })
                }
                grab = Grab::None
            }
        }
        for k in ui.keys(id) {
            let step = if k.mods.shift { 0.10 } else { 0.02 };
            let now = self.playhead.unwrap_or(0.0);
            event = match () {
                _ if k.is(K::ArrowLeft) => Some(WaveformEvent::Seek((now - step).max(0.0))),
                _ if k.is(K::ArrowRight) => Some(WaveformEvent::Seek((now + step).min(1.0))),
                _ if k.is(K::Home) => Some(WaveformEvent::Seek(0.0)),
                _ if k.is(K::End) => Some(WaveformEvent::Seek(1.0)),
                _ => event,
            }
        }
        ui.state(id, || Grab::None, |_, g| *g = grab);

        let over = pointer.filter(|_| r.hovered);
        let handle = over.and_then(near).is_some() || matches!(grab, Grab::Start | Grab::End);
        let hover = ui.ease(id.with("hover"), over.is_some(), QUICK);
        let some = ui.ease(id.with("some"), self.selection.is_some(), SNAPPY);
        let grow = ui.spring_from(id.with("grow"), 0.0, 1.0, Motion::new(0.7, 0.8));
        let (a, b) = self.selection.clone().map_or((0.0, 1.0), |s| (s.start, s.end));
        let t = ui.theme;
        let el =
            El::row().key(self.label).w_full().h(self.height).radius(18.0).bg(t.well).border(1.0, WHITE.alpha(0.05));
        let el = el.sense(Sense::CLICK.and(Sense::DRAG)).focusable(Takes::Arrows).ring(3.0).clip();
        let el = el.cursor(if handle { Cursor::ColResize } else { Cursor::Text });
        let head = self.playhead;
        let el = el.access(Role::Slider, self.label).access_with(|n| {
            n.set_numeric_value(head.unwrap_or(0.0) as f64);
            n.set_min_numeric_value(0.0);
            n.set_max_numeric_value(1.0);
        });
        let peaks = self.peaks;
        ui.add(el.paint(move |p, r| {
            let inner = rect(r.x, r.y + 10.0, r.w, r.h - 20.0);
            let x = |f: f32| r.x + f * r.w;
            if some > 0.01 {
                let s = rect(x(a), r.y, x(b) - x(a), r.h);
                p.quad(Quad::new(s, t.accent.alpha(0.14 * some)));
            }
            let n = (r.w / 4.0).floor().max(1.0) as usize;
            for i in 0..n {
                let (f0, f1) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
                let (from, to) = ((f0 * peaks.len() as f32) as usize, (f1 * peaks.len() as f32).ceil() as usize);
                let peak = peaks[from.min(peaks.len())..to.min(peaks.len())].iter().fold(0.0f32, |a, b| a.max(*b));
                // Bars rise from left to right the first time.
                let rise = (grow * 1.8 - f0 * 0.8).clamp(0.0, 1.1);
                let h = (peak.powf(0.8) * inner.h * rise).max(2.0);
                let f = (f0 + f1) * 0.5;
                let inside = if (a..=b).contains(&f) { 1.0 } else { 1.0 - 0.75 * some };
                let played = head.map_or(1.0, |h| if f <= h { 1.0 } else { 0.0 });
                let c = WHITE.alpha(0.40).lerp(t.accent, played).fade(inside);
                p.quad(Quad::new(rect(x(f) - 1.25, inner.center().y - h * 0.5, 2.5, h), c).radius(1.25).smooth(0.0));
            }
            if some > 0.01 {
                for f in [a, b] {
                    let c = t.accent.fade(some);
                    p.quad(Quad::new(rect(x(f) - 1.0, r.y, 2.0, r.h), c));
                    p.quad(Quad::new(rect(x(f) - 3.5, r.center().y - 11.0, 7.0, 22.0), c).radius(3.5));
                }
            }
            if let (Some(px), true) = (over, hover > 0.01 && !handle) {
                p.quad(Quad::new(rect(px - 0.5, r.y, 1.0, r.h), WHITE.alpha(0.35 * hover)));
            }
            if let Some(h) = head {
                let line = rect(x(h) - 1.0, r.y + 4.0, 2.0, r.h - 8.0);
                p.shadow(line, 1.0.into(), Shadow::new(WHITE.alpha(0.5), 5.0, 0.0));
                p.quad(Quad::new(line, WHITE).radius(1.0));
            }
        }));
        event
    }
}
