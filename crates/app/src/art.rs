//! What every voice looks like: its form from measured traits, and its portraits, made once and kept.

use std::{collections::HashMap, sync::Arc};
use vc_core::state::List;
use vc_ui::{
    prelude::*,
    scene::ImageId,
    voice::{Look, Traits, VoiceArt, look},
};
use vc_voice::{Voice, VoiceId, VoiceInfo};

/// Portraits kept at most. About four screens full.
const KEEP: usize = 160;
/// Portraits made in one frame at most, so that scrolling never waits.
const FRESH: usize = 5;

/// How a voice looks. `seed` gives neighbours of the same pitch different builds.
#[derive(Clone, Copy, Debug)]
pub struct Form {
    pub look: Look,
    pub seed: u32,
}

impl Form {
    pub fn of(v: &VoiceInfo) -> Self {
        // The same voice looks the same on every computer and after every update.
        let seed = v.id.0.bytes().fold(0x811C_9DC5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193)) & 0xFFFF;
        Self { look: look(&traits(v, [0.0; 3]), seed, 0.0), seed }
    }
}

/// Measured traits, with the user's adjustments to breath, grit and brightness.
pub fn traits(v: &VoiceInfo, [breath, grit, bright]: [f32; 3]) -> Traits {
    let add = |x: f32, d: f32| (x + d).clamp(0.0, 1.0);
    Traits { hz: v.pitch.median, breath: add(v.traits.breath, breath), grit: add(v.traits.grit, grit), bright: add(v.traits.brightness, bright) }
}

struct Portrait {
    image: ImageId,
    w: u32,
    used: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Card,
    /// Of this many device pixels: two lists may show the same voice in two sizes.
    Chip(u32),
}

pub struct Art {
    pub shaders: VoiceArt,
    voices: List<Arc<Voice>>,
    index: HashMap<VoiceId, usize>,
    forms: Vec<Form>,
    portraits: HashMap<(VoiceId, Kind), Portrait>,
    /// The frame that is being made, and how many portraits it has cost so far.
    frame: (u64, usize),
}

impl Art {
    pub fn new(shaders: VoiceArt) -> Self {
        Self { shaders, voices: List::default(), index: HashMap::new(), forms: Vec::new(), portraits: HashMap::new(), frame: (0, 0) }
    }

    /// The graphics device was replaced: everything on it is gone.
    pub fn reset(&mut self, gfx: &mut Renderer) {
        self.shaders = VoiceArt::new(&mut gfx.gpu);
        self.portraits.clear();
    }

    /// Learns the voices there are. Costs nothing while they stay the same.
    pub fn follow(&mut self, voices: &List<Arc<Voice>>) {
        if self.voices == *voices {
            return;
        }
        self.voices = voices.clone();
        self.index = voices.iter().enumerate().map(|(i, v)| (v.info.id.clone(), i)).collect();
        self.forms = voices.iter().map(|v| Form::of(&v.info)).collect();
    }

    /// Position of a voice in the library.
    pub fn index(&self, id: &VoiceId) -> Option<usize> {
        self.index.get(id).copied()
    }
    pub fn voice(&self, id: &VoiceId) -> Option<&Arc<Voice>> {
        self.voices.get(self.index(id)?)
    }
    pub fn form(&self, id: &VoiceId) -> Option<Form> {
        self.forms.get(self.index(id)?).copied()
    }

    /// The portrait for a card, `w` by `h` device pixels. While there are too many to make at once
    /// it returns nothing, or one of another size, and asks for the next frame.
    pub fn portrait(&mut self, ui: &mut Ui, gfx: &mut Renderer, id: &VoiceId, w: f32, h: f32) -> Option<ImageId> {
        self.picture(ui, gfx, id, Kind::Card, w, h)
    }

    /// The form of a voice as a small round picture, for lists and pills.
    pub fn chip(&mut self, ui: &mut Ui, gfx: &mut Renderer, id: &VoiceId, size: f32) -> El {
        let px = size * ui.scale;
        let image = self.picture(ui, gfx, id, Kind::Chip(px as u32), px, px);
        El::canvas(size, size, move |p, r| {
            if let Some(i) = image {
                p.image(i, r, (size * 0.5).into(), 1.0, WHITE)
            }
        })
    }

    fn picture(&mut self, ui: &mut Ui, gfx: &mut Renderer, id: &VoiceId, kind: Kind, w: f32, h: f32) -> Option<ImageId> {
        let form = self.form(id)?;
        let frame = ui.frame_number();
        if self.frame.0 != frame {
            self.frame = (frame, 0);
            self.forget(gfx, frame);
        }
        let (w, h) = ((w as u32).max(8), (h as u32).max(8));
        let key = (id.clone(), kind);
        let old = self.portraits.get_mut(&key).map(|p| {
            p.used = frame;
            (p.image, p.w)
        });
        // A little too large or small is not worth a new one; a card's width moves while columns do.
        if let Some((image, have)) = old
            && have.abs_diff(w) <= w / 10
        {
            return Some(image);
        }
        if self.frame.1 >= FRESH {
            ui.animate();
            return old.map(|o| o.0);
        }
        self.frame.1 += 1;
        if let Some((image, _)) = old {
            gfx.gpu.remove_image(image);
        }
        let image = match kind {
            Kind::Card => self.shaders.bake_card(gfx, &form.look, form.seed, w, h),
            Kind::Chip(_) => self.shaders.bake_chip(gfx, &form.look, form.seed, w),
        };
        self.portraits.insert(key, Portrait { image, w, used: frame });
        Some(image)
    }

    fn forget(&mut self, gfx: &mut Renderer, frame: u64) {
        if self.portraits.len() <= KEEP {
            return;
        }
        let mut used: Vec<u64> = self.portraits.values().map(|p| p.used).collect();
        used.sort_unstable();
        // Never one that was on screen a moment ago.
        let limit = used[used.len() - KEEP * 3 / 4].min(frame.saturating_sub(2));
        self.portraits.retain(|_, p| {
            let keep = p.used >= limit;
            if !keep {
                gfx.gpu.remove_image(p.image)
            }
            keep
        });
    }

    /// Portraits in memory, for tests.
    pub fn kept(&self) -> usize {
        self.portraits.len()
    }
}
