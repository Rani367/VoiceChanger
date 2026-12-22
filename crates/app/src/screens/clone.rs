//! A voice from a recording. Somebody says yes aloud, with words that are new every time, then reads a little
//! more or adds recordings of themselves. The pearl in the middle takes on their colour as it learns.

use super::{
    Cx,
    flow::{self, Form, pearl},
    guide::point,
    stage::loudness,
    welcome::{in_the_way, title},
};
use crate::{
    platform::Pick,
    widgets::{coaching, swap_text, trouble, unread, words_lit},
    words,
};
use vc_core::{
    Command, State,
    coach::Hint,
    state::{CloneStage, Cloning, ReadFor, Whose},
};
use vc_ui::{
    prelude::*,
    voice::{Look, Traits, look},
};
use vc_voice::VoiceId;

/// More speech than this no longer helps, seconds.
const PLENTY: f32 = 30.0;

#[derive(Default)]
pub struct Copy {
    name: String,
    theirs: bool,
    form: Option<Form>,
    /// The pitch of whoever reads, for the colour.
    hz: f32,
    line: String,
    /// What stands above it, and how much of it was read: both stay while it leaves.
    label: &'static str,
    read: f32,
    /// Voices there were when this one was started.
    before: usize,
    asked: bool,
}

/// What the amount of speech means.
fn enough(c: &Cloning) -> (&'static str, &'static str) {
    match c.speech {
        x if x < c.needed => ("A little more", "Read another line, so that there is enough to learn from."),
        x if x < 10.0 => ("That is enough", "Another line or two brings the voice closer."),
        x if x < 20.0 => ("That sounds good", "More speech still makes it a little better."),
        _ => ("That is plenty", "More would hardly change anything."),
    }
}

impl Copy {
    pub fn start(&mut self, s: &State) {
        *self = Self { before: s.library.voices.len(), name: free_name(s), ..Default::default() }
    }

    /// Somebody turned to another place: the microphone must not stay open.
    pub fn away(&self, cx: &Cx) {
        if cx.state.reading.as_ref().is_some_and(|r| r.purpose != ReadFor::Welcome) {
            cx.send(Command::StopReading)
        }
    }

    fn form(&mut self, ui: &mut Ui, cx: &Cx, area: Rect) {
        let s = cx.state;
        let features = cx.core.meters().mic();
        let listens = s.reading.as_ref().is_some_and(|r| r.purpose != ReadFor::Welcome);
        if listens && features.voiced && features.pitch > 50.0 {
            let k = if self.hz == 0.0 { 1.0 } else { 0.08 };
            self.hz += (features.pitch - self.hz) * k
        }
        let c = s.cloning.as_ref();
        let making = c.is_some_and(|c| c.stage == CloneStage::Making);
        let read = s.reading.as_ref().filter(|_| listens).map_or(0.0, |r| r.progress);
        let learnt = c.map_or(0.0, |c| (c.speech / 14.0).min(1.0)).max(read * 0.35);
        let hz = if self.hz > 0.0 { self.hz } else { 165.0 };
        let own = look(&Traits { hz, breath: 0.3, grit: 0.1, bright: 0.6 }, 20, 0.0);
        let mut mix = pearl(own).pack();
        mix.iter_mut().zip(own.pack()).for_each(|(a, b)| *a += (b - *a) * if making { 1.0 } else { learnt });
        let small = area.h < 480.0;
        let (at, r) = (vec2(area.x + area.w * 0.215, area.y + area.h * 0.47), (area.h * 0.26).min(area.w * 0.15));
        let form = self.form.get_or_insert_with(|| Form::new(&Look::unpack(&mix), at + vec2(0.0, 40.0), r * 0.7).arriving());
        form.become_(&Look::unpack(&mix));
        form.go(at, r * if making { 0.86 } else { 1.0 } * if small { 0.95 } else { 1.0 });
        if making {
            form.stir(ui.time)
        }
        if listens {
            ui.wake_in(1.0 / 15.0)
        }
        form.step(ui, if listens { loudness(features.level_db) } else { 0.0 });
    }

    /// Returns the voice when it is made, and the form that has become it.
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect, k: f32) -> Option<(VoiceId, Form)> {
        let s = cx.state;
        self.form(ui, cx, area);
        if let Some(f) = &self.form {
            let mut blob = f.blob();
            blob.pose.presence *= k;
            flow::paint(ui, "copy-form", cx.art.shaders, vec![blob], 10.0);
        }
        if s.cloning.is_some() {
            self.asked = false
        } else if s.library.voices.len() > self.before
            && let Some(v) = s.library.voices.last()
            && let Some(f) = self.form.take()
        {
            return Some((v.info.id.clone(), f));
        }
        let x = area.x + area.w * 0.43;
        let at = rect(x, area.y, (area.right() - x - 40.0).min(600.0), area.h);
        // The steps take each other's place; what they have in common stays where it is.
        let step = match (&s.cloning, &s.reading) {
            (None, _) if self.asked => 1,
            (None, _) => 0,
            (Some(c), r) => match &c.stage {
                CloneStage::Refused(_) => 4,
                CloneStage::Making => 3,
                _ if r.is_some() => 1,
                CloneStage::Consent { .. } => 5,
                CloneStage::Samples => 2,
            },
        };
        for n in 0..6 {
            let Some(p) = ui.presence(Id::new("copy-step").with(n), n == step, Motion::new(0.5, 1.0)) else { continue };
            let o = ((p - 0.4) / 0.6).clamp(0.0, 1.0);
            let el = El::col().key(("step", n)).at(at.x, at.y).size(at.w, at.h).centered().items(AlignItems::START).gap(11.0);
            ui.with(el.opacity(o).shift(0.0, if n == step { 22.0 } else { -16.0 } * (1.0 - o)), |ui| match (n, &s.cloning) {
                (0, _) => self.begin(ui, cx),
                (1, _) => self.reading(ui, cx),
                (2, Some(c)) => self.samples(ui, cx, c),
                (3, Some(c)) => making(ui, cx, c),
                (4, Some(c)) => refused(ui, cx, c),
                (5, Some(_)) => {
                    title(ui, "One sentence first".into());
                    ui.add(El::text("The sentence was not finished. Read it aloud to go on.", type_::BODY.wrap()).color(ui.theme.soft));
                    ui.with(El::row().pads([6.0, 0.0, 0.0, 0.0]), |ui| {
                        if Button::new("Read the sentence").icon(icon::MIC).primary().height(42.0).show(ui).clicked() {
                            cx.send(Command::CloneMore)
                        }
                    });
                }
                _ => {}
            });
        }
        None
    }

    fn begin(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let t = ui.theme;
        title(ui, "A voice from a recording".into());
        ui.add(El::text("Ten seconds of speech are enough for a voice of its own.", type_::BODY.wrap()).color(t.soft));
        ui.with(El::col().w_full().max_w(420.0).gap(10.0).pads([4.0, 0.0, 0.0, 0.0]), |ui| {
            TextField::new("Name of the voice").placeholder("Give it a name").show(ui, &mut self.name);
            let mut whose = self.theirs as usize;
            if Segmented::new("Whose voice", &["My own voice", "Someone here with me"]).show(ui, &mut whose) {
                self.theirs = whose == 1
            }
        });
        let who = if self.theirs { "They say" } else { "You say" };
        point(ui, 0, format!("{who} yes aloud, in one sentence. Its words are new every time."));
        point(ui, 1, if self.theirs { "They read a few more lines, or you add recordings of them.".into() } else { "You read a few more lines, or add recordings of yourself.".into() });
        honest(ui);
        let mut go = false;
        ui.with(El::row().pads([6.0, 0.0, 0.0, 0.0]).gap(9.0), |ui| {
            let ready = !self.name.trim().is_empty();
            go = Button::new("Start with the sentence").icon(icon::MIC).primary().height(42.0).disabled(!ready).show(ui).clicked();
        });
        if go {
            (self.asked, self.before) = (true, cx.state.library.voices.len());
            cx.platform.ask_microphone();
            cx.send(Command::CloneStart { name: self.name.trim().into(), whose: if self.theirs { Whose::TheirsWithConsent } else { Whose::Mine } });
        }
    }

    fn reading(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let (s, t) = (cx.state, ui.theme);
        if let Some(r) = &s.reading {
            self.line.clone_from(&r.line);
            self.read = r.progress
        }
        let consent = s.cloning.as_ref().is_none_or(|c| matches!(c.stage, CloneStage::Consent { .. }));
        let stop = s.notices.iter().find(|n| in_the_way(n));
        let read = ui.spring(Id::new("copy-read"), self.read, Motion::new(0.35, 1.0).eps(0.0005));
        let theirs = s.cloning.as_ref().is_some_and(|c| c.whose == Whose::TheirsWithConsent);
        let label = match (consent, theirs) {
            (true, true) => "Let them read this aloud",
            (true, false) => "Read this aloud",
            _ => "One more line",
        };
        if s.reading.is_some() || self.label.is_empty() {
            self.label = label
        }
        let label = self.label;
        ui.add(El::text(label, type_::LABEL).color(t.soft).access(Role::Heading, label));
        let style = TextStyle::new(if ui.size.x < 1000.0 { 21.0 } else { 26.0 }).weight(640.0).tracking(-0.25).line_height(1.36);
        let dim = ui.ease(Id::new("copy-dim"), stop.is_some(), SMOOTH);
        ui.with(El::col().w_full().opacity(1.0 - 0.6 * dim), |ui| words_lit(ui, &self.line, read, style, unread(&t), false));
        ui.with(El::col().key("below").w_full().max_w(440.0).gap(12.0).pads([4.0, 0.0, 0.0, 0.0]), |ui| {
            match stop {
                Some(n) => trouble(ui, cx, n, false),
                None => {
                    let (hint, calm) = match &s.reading {
                        Some(r) if r.hint == Hint::Good && r.progress < 0.02 => ("Start when you like. It stops by itself.", true),
                        Some(r) => coaching(r.hint),
                        None => ("One moment.", true),
                    };
                    swap_text(ui, "copy-coach", hint.into(), type_::BODY.weight(500.0), if calm { t.soft } else { t.warn }, 420.0);
                }
            }
            ui.with(El::row(), |ui| {
                if Button::new("Stop").height(38.0).show(ui).clicked() {
                    cx.send(if consent { Command::CloneCancel } else { Command::StopReading })
                }
            });
        });
    }

    fn samples(&mut self, ui: &mut Ui, cx: &mut Cx, c: &Cloning) {
        let t = ui.theme;
        let (head, line) = enough(c);
        title(ui, head.into());
        ui.add(El::text(line, type_::BODY.wrap()).color(t.soft));
        meter(ui, c);
        let (mut more, mut files) = (false, Vec::new());
        ui.with(El::row().w_full().gap(9.0).wrap(), |ui| {
            more = Button::new("Read another line").icon(icon::MIC).height(42.0).show(ui).clicked();
            if Button::new("Make the voice").primary().height(42.0).disabled(c.speech < c.needed).show(ui).clicked() {
                cx.send(Command::CloneFinish)
            }
        });
        let small = ui.size.y < 640.0;
        ui.with(El::col().w_full().max_w(480.0), |ui| {
            let (r, dropped) = DropZone::new("Add a recording", "Drop files here or click. Only this person, without music.").height(if small { 78.0 } else { 104.0 }).show(ui);
            files = dropped;
            if r.clicked() {
                cx.pick(Pick::Speech, |files| files.into_iter().map(Command::CloneAddFile).collect())
            }
        });
        if more {
            cx.send(Command::CloneMore)
        }
        files.into_iter().for_each(|f| cx.send(Command::CloneAddFile(f)));
        honest(ui);
    }
}

/// How close a copy gets: said before it is made, and again on its page.
pub fn honest(ui: &mut Ui) {
    let t = ui.theme;
    ui.with(El::row().key("honest").w_full().gap(10.0).items(AlignItems::START).pads([2.0, 0.0, 0.0, 0.0]), |ui| {
        ui.with(El::row().w(23.0).h(18.0).centered(), |ui| ui.add(El::icon(icon::INFO, 15.0, t.soft)));
        ui.add(El::text(words::COPIES, type_::SMALL.wrap()).color(t.soft).shrink().max_w(470.0).access(Role::Paragraph, words::COPIES));
    });
}

/// Seconds of speech, with a mark where it is enough.
fn meter(ui: &mut Ui, c: &Cloning) {
    let t = ui.theme;
    let x = ui.spring(Id::new("copy-speech"), (c.speech / PLENTY).min(1.0), Motion::new(0.7, 0.85));
    let mark = c.needed / PLENTY;
    let line = format!("{:.0} seconds of speech", c.speech.floor());
    ui.with(El::col().key("meter").w_full().max_w(480.0).gap(7.0).pads([2.0, 0.0, 4.0, 0.0]), |ui| {
        let el = El::row().w_full().h(12.0).access(Role::Meter, line.as_str()).access_with(|n| {
            n.set_numeric_value(c.speech as f64);
            n.set_min_numeric_value(0.0);
            n.set_max_numeric_value(PLENTY as f64);
        });
        ui.add(el.paint(move |p, r| {
            p.quad(Quad::new(r, WHITE.alpha(0.12)).radius(6.0));
            let w = (r.w * x).max(12.0);
            p.quad(Quad::new(rect(r.x, r.y, w, r.h), t.accent).radius(6.0));
            let at = r.x + r.w * mark;
            p.quad(Quad::new(rect(at - 1.0, r.y - 3.0, 2.0, r.h + 6.0), WHITE.alpha(0.75)).radius(1.0));
        }));
        ui.with(El::row().w_full().between(), |ui| {
            ui.add(El::text(line.clone(), type_::SMALL.tabular()).color(t.soft));
            ui.add(El::text("30 is the most that helps", type_::SMALL).color(t.soft));
        });
    });
}

fn making(ui: &mut Ui, cx: &Cx, c: &Cloning) {
    title(ui, format!("Making {}", c.name));
    ui.add(El::text("The app listens closely to the recording and looks for the nearest voice. That can take a minute.", type_::BODY.wrap()).color(ui.theme.soft));
    ui.with(El::col().w_full().max_w(420.0).pads([8.0, 0.0, 6.0, 0.0]), |ui| {
        // It may have to wait until a conversion lets it go first.
        Progress::new("Making the voice", (c.made > 0.0).then_some(c.made)).show(ui)
    });
    ui.with(El::row().w_full().gap(12.0), |ui| {
        if Button::new("Stop").height(38.0).show(ui).clicked() {
            cx.send(Command::CloneStop)
        }
        ui.add(El::text("What was recorded stays, so you can make it again.", type_::SMALL.wrap()).color(ui.theme.soft).shrink());
    });
}

fn refused(ui: &mut Ui, cx: &mut Cx, c: &Cloning) {
    let CloneStage::Refused(why) = &c.stage else { return };
    title(ui, "That did not work".into());
    ui.add(El::text(why.clone(), type_::BODY.wrap()).color(ui.theme.soft).access(Role::Alert, why.as_str()));
    ui.with(El::row().gap(9.0).pads([8.0, 0.0, 0.0, 0.0]), |ui| {
        if Button::new("Try again").icon(icon::MIC).primary().height(42.0).show(ui).clicked() {
            cx.send(Command::CloneMore)
        }
        if Button::new("Cancel").height(42.0).show(ui).clicked() {
            cx.send(Command::CloneCancel)
        }
    });
}

/// "My voice", or the next name that is free.
fn free_name(s: &State) -> String {
    let taken = |n: &str| s.library.voices.iter().any(|v| v.info.name == n);
    (1..).map(|n| if n == 1 { "My voice".to_string() } else { format!("My voice {n}") }).find(|n| !taken(n)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::words::tests::plain;

    #[test]
    fn more_speech_is_better_up_to_a_point() {
        let c = |speech| Cloning { name: String::new(), whose: Whose::Mine, stage: CloneStage::Samples, speech, needed: 5.0, made: 0.0 };
        let said: Vec<_> = [2.0, 7.0, 15.0, 28.0].map(|s| enough(&c(s))).to_vec();
        for (i, (head, line)) in said.iter().enumerate() {
            plain(head);
            plain(line);
            assert!(!said[..i].contains(&(head, line)));
        }
    }
}
