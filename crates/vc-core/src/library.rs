//! Finding a voice: search, filters, order.

use crate::{pitch, state::Library};
use std::sync::Arc;
use vc_voice::{Kind, PitchRange, Presents, Voice, VoiceId, VoiceInfo};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    /// Smallest change of pitch first: the most natural result for this user.
    #[default]
    BestMatch,
    Name,
    /// Deep to high.
    Pitch,
    Recent,
}

/// Height of a voice, in the words of the filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Height {
    Deep,
    Middle,
    High,
}

impl Height {
    pub fn of(r: PitchRange) -> Self {
        match r.median {
            m if m < 135.0 => Self::Deep,
            m if m < 185.0 => Self::Middle,
            _ => Self::High,
        }
    }
}

/// Timbre filter: the trait has to be clearly above the middle of the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Breathy,
    Gritty,
    Bright,
    Warm,
}

impl Tone {
    fn fits(self, v: &VoiceInfo) -> bool {
        match self {
            Self::Breathy => v.traits.breath > 0.6,
            Self::Gritty => v.traits.grit > 0.6,
            Self::Bright => v.traits.brightness > 0.6,
            Self::Warm => v.traits.brightness < 0.4,
        }
    }
}

/// What the library shows. An empty query shows everything.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// Every word must start a word of the name, tagline, description or accent.
    pub text: String,
    pub presents: Option<Presents>,
    pub height: Option<Height>,
    pub tone: Option<Tone>,
    pub accent: Option<String>,
    pub kind: Option<Kind>,
    pub favourites: bool,
    pub sort: Sort,
}

pub(crate) const DRAFT: &str = "draft";

/// Whether this is a blend that is only being tried. It is in no list, and gone when the app starts next.
pub fn is_draft(id: &VoiceId) -> bool {
    id.0.starts_with(DRAFT)
}

pub struct Personal<'a> {
    pub pitch: Option<PitchRange>,
    pub favourites: &'a [VoiceId],
    /// Newest first.
    pub recents: &'a [VoiceId],
}

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase)
}

impl Query {
    fn fits(&self, v: &VoiceInfo, me: &Personal) -> bool {
        let text = || format!("{} {} {} {}", v.name, v.tagline, v.about, v.accent);
        let found = || {
            let have: Vec<String> = words(&text()).collect();
            words(&self.text).all(|w| have.iter().any(|h| h.starts_with(&w)))
        };
        self.presents.is_none_or(|p| p == v.presents)
            && self.height.is_none_or(|h| h == Height::of(v.pitch))
            && self.tone.is_none_or(|t| t.fits(v))
            && self.accent.as_ref().is_none_or(|a| *a == v.accent)
            && self.kind.is_none_or(|k| k == v.kind)
            && (!self.favourites || me.favourites.contains(&v.id))
            && found()
    }

    pub fn run(&self, voices: &[Arc<Voice>], me: &Personal) -> Vec<VoiceId> {
        let mut hits: Vec<&VoiceInfo> = voices.iter().map(|v| &v.info).filter(|v| self.fits(v, me)).collect();
        hits.sort_by_cached_key(|v| v.name.to_lowercase());
        match (self.sort, me.pitch) {
            (Sort::Name, _) => {}
            (Sort::BestMatch, Some(mine)) => hits.sort_by(|a, b| pitch::shift(mine, a.pitch).abs().total_cmp(&pitch::shift(mine, b.pitch).abs())),
            (Sort::BestMatch, None) | (Sort::Pitch, _) => hits.sort_by(|a, b| a.pitch.median.total_cmp(&b.pitch.median)),
            (Sort::Recent, _) => hits.sort_by_key(|v| me.recents.iter().position(|r| *r == v.id).unwrap_or(usize::MAX)),
        }
        // The best hit of a search is a voice with that name.
        let first = words(&self.text).next();
        if let Some(w) = first {
            hits.sort_by_key(|v| !words(&v.name).any(|n| n.starts_with(&w)));
        }
        hits.into_iter().map(|v| v.id.clone()).collect()
    }
}

/// Those of `some` that exist, the closest to the user first.
pub fn nearest(voices: &[Arc<Voice>], me: &Personal, some: &[VoiceId]) -> Vec<VoiceId> {
    Query::default().run(voices, me).into_iter().filter(|v| some.contains(v)).collect()
}

/// Whether the user made it, from others or from a recording.
pub fn is_own(v: &Voice) -> bool {
    matches!(v.info.kind, Kind::Cloned | Kind::Blended)
}

/// What the user finds below the best voices: those they made, their favourites, and the last one they used that is
/// neither. So a voice that was chosen from the whole library is still there after another one was tried.
pub fn yours(l: &Library, chosen: Option<&VoiceId>) -> Vec<VoiceId> {
    let own = l.voices.iter().filter(|v| is_own(v)).map(|v| &v.info.id);
    let mut all: Vec<VoiceId> = Vec::new();
    let new = |all: &[VoiceId], id: &VoiceId| !all.contains(id) && l.best.iter().all(|b| b.voice != *id);
    for id in own.chain(l.favourites.iter()) {
        if new(&all, id) {
            all.push(id.clone())
        }
    }
    let last = chosen.into_iter().chain(l.recents.iter()).find(|id| new(&all, id)).cloned();
    all.extend(last);
    all
}

/// Voices for the first listening: the nearest human ones, with both sorts of voice among them.
pub fn starters(voices: &[Arc<Voice>], me: &Personal, count: usize) -> Vec<VoiceId> {
    let human = Query { kind: Some(Kind::Human), ..Default::default() }.run(voices, me);
    let presents = |id: &VoiceId| voices.iter().find(|v| v.info.id == *id).map(|v| v.info.presents);
    let mut picked: Vec<VoiceId> = Vec::new();
    for p in [Presents::Feminine, Presents::Masculine] {
        picked.extend(human.iter().filter(|id| presents(id) == Some(p)).take(count / 3).cloned());
    }
    let rest: Vec<VoiceId> = human.iter().filter(|id| !picked.contains(id)).cloned().collect();
    picked.extend(rest);
    picked.truncate(count);
    // In the order of the library, so the best match comes first.
    picked.sort_by_key(|id| human.iter().position(|h| h == id));
    picked
}

/// The human voice for a character that wants a pitch between `low` and `high`: the nearest to the
/// user among those that fit, otherwise the nearest to the range.
pub fn cast(voices: &[Arc<Voice>], (low, high): (f32, f32), me: &Personal) -> Option<VoiceId> {
    let human = || voices.iter().map(|v| &v.info).filter(|v| v.kind == Kind::Human);
    let far = |v: &VoiceInfo| me.pitch.map_or(0.0, |p| pitch::shift(p, v.pitch).abs());
    let fitting = human().filter(|v| (low..=high).contains(&v.pitch.median)).min_by(|a, b| far(a).total_cmp(&far(b)));
    let middle = (low * high).sqrt();
    let off = |v: &VoiceInfo| (v.pitch.median / middle).log2().abs();
    fitting.or_else(|| human().min_by(|a, b| off(a).total_cmp(&off(b)))).map(|v| v.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vc_voice::mock::MockStudio;

    fn voices() -> Vec<Arc<Voice>> {
        [("Ada", Presents::Feminine, 210.0, "Irish"), ("Bo", Presents::Masculine, 95.0, "Scottish"), ("Cleo", Presents::Feminine, 180.0, "Scottish"),
            ("Dan", Presents::Masculine, 120.0, "Irish"), ("Eve", Presents::Feminine, 240.0, "Irish"), ("Finn", Presents::Masculine, 140.0, "Irish"), ("Gil", Presents::Masculine, 125.0, "Irish")]
        .map(|(name, presents, hz, accent)| {
            let mut v = (*MockStudio::voice(name, 0.5, hz)).clone();
            (v.info.presents, v.info.accent) = (presents, accent.into());
            v.info.traits.breath = if name == "Ada" { 0.9 } else { 0.2 };
            Arc::new(v)
        })
        .into()
    }

    fn names(q: Query, me: &Personal) -> Vec<String> {
        q.run(&voices(), me).iter().map(|v| v.0.to_string()).collect()
    }

    #[test]
    fn search_filter_and_order() {
        let (fav, rec) = ([VoiceId("eve".into()), VoiceId("dan".into())], [VoiceId("cleo".into()), VoiceId("bo".into())]);
        let me = Personal { pitch: Some(PitchRange { low: 100.0, median: 122.0, high: 150.0 }), favourites: &fav, recents: &rec };
        let q = Query::default;
        assert_eq!(names(q(), &me)[..3], ["dan", "gil", "finn"]);
        assert_eq!(names(Query { favourites: true, ..q() }, &me), ["dan", "eve"]);
        assert_eq!(names(Query { text: "SCOT".into(), sort: Sort::Pitch, ..q() }, &me), ["bo", "cleo"]);
        assert_eq!(names(Query { text: "iris ad".into(), ..q() }, &me), ["ada"]);
        assert_eq!(names(Query { text: "nobody".into(), ..q() }, &me), [""; 0]);
        assert_eq!(names(Query { sort: Sort::Recent, ..q() }, &me)[..3], ["cleo", "bo", "ada"]);
        assert_eq!(names(Query { height: Some(Height::High), presents: Some(Presents::Feminine), sort: Sort::Name, ..q() }, &me), ["ada", "eve"]);
        assert_eq!(names(Query { tone: Some(Tone::Breathy), ..q() }, &me), ["ada"]);
        assert_eq!(names(Query { accent: Some("Scottish".into()), sort: Sort::Name, ..q() }, &me), ["bo", "cleo"]);
        assert_eq!(names(q(), &Personal { pitch: None, ..me }), ["bo", "dan", "gil", "finn", "cleo", "ada", "eve"], "without a pitch: deep to high");
    }

    #[test]
    fn ones_own_voices_are_found_without_searching() {
        let id = |n: &str| VoiceId(n.into());
        let mut voices = voices();
        let mut mine = (*voices[5]).clone();
        (mine.info.id, mine.info.kind) = (id("mine"), Kind::Blended);
        voices.push(Arc::new(mine));
        let best = ["ada", "bo"].map(|v| vc_voice::Best { label: v.into(), voice: id(v) });
        let mut l = Library { voices: voices.into(), best: best.to_vec().into(), ..Default::default() };
        let names = |l: &Library, chosen: Option<&str>| yours(l, chosen.map(id).as_ref()).iter().map(|v| v.0.to_string()).collect::<Vec<_>>().join(" ");
        assert_eq!(names(&l, None), "mine");
        assert_eq!(names(&l, Some("cleo")), "mine cleo", "chosen before there were best ones");
        (l.favourites, l.recents) = (vec![id("eve"), id("ada"), id("mine")].into(), vec![id("ada"), id("eve"), id("cleo"), id("dan")].into());
        assert_eq!(names(&l, Some("ada")), "mine eve cleo", "nothing twice, and the way back to the last one");
        l.favourites = vec![id("eve"), id("cleo")].into();
        assert_eq!(names(&l, Some("ada")), "mine eve cleo dan", "a heart moves no card");
    }

    #[test]
    fn characters_get_a_fitting_voice() {
        let me = Personal { pitch: Some(PitchRange { low: 90.0, median: 122.0, high: 150.0 }), favourites: &[], recents: &[] };
        let v = |range| cast(&voices(), range, &me).unwrap().0.to_string();
        assert_eq!((v((90.0, 130.0)), v((190.0, 260.0)), v((40.0, 60.0))), ("dan".into(), "ada".into(), "bo".into()));
    }

    #[test]
    fn starters_are_near_but_mixed() {
        let me = Personal { pitch: Some(PitchRange { low: 90.0, median: 122.0, high: 150.0 }), favourites: &[], recents: &[] };
        let s: Vec<_> = starters(&voices(), &me, 6).iter().map(|v| v.0.to_string()).collect();
        assert_eq!(s, ["dan", "gil", "finn", "bo", "cleo", "ada"]);
    }
}
