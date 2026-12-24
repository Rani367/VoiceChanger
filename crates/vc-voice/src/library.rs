//! The voices that come with the program: `data/voices.json`, written by `tools/ml/library/build.py`.
//!
//! The file names rows of the speaker table of [`crate::rvc`] instead of repeating their numbers, so a voice is
//! complete only together with that table: `library.voices(|row| rvc.speaker(row).cloned())`.
//! `docs/voices.md` says where the voices come from and how they were measured.

use crate::{Best, Kind, PitchRange, Presents, Provenance, Result, Traits, Voice, VoiceData, VoiceError, VoiceId, VoiceInfo, rvc};
use serde::Deserialize;
use std::sync::{Arc, LazyLock};

static BUILT_IN: LazyLock<Library> = LazyLock::new(|| Library::parse(include_str!("../data/voices.json")).expect("a test reads this file"));

/// Deep voices first.
#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    pub entries: Vec<Entry>,
    /// The voices to begin with, one of each kind. `docs/voices.md` says how they were chosen.
    pub best: Vec<Best>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub info: VoiceInfo,
    /// More than one is a blend. The shares add up to 1.
    pub parts: Vec<Part>,
    /// How fast and melodic the speaker read, 0..1. It is not a promise: a converted voice speaks the way its user does.
    pub energy: f32,
    /// On the first shelf: good scores, and together they cover the range of the library.
    pub featured: bool,
}

/// A speaker of the corpus.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    /// Row of the speaker table of [`crate::rvc`].
    pub row: usize,
    /// Number in the corpus, such as `p237`, which is also the name in [`crate::chatterbox::Library`].
    pub speaker: String,
    pub share: f32,
}

impl Library {
    pub fn built_in() -> &'static Self {
        &BUILT_IN
    }

    /// All voices, given the numbers of a row of the speaker table.
    pub fn voices(&self, speaker: impl Fn(usize) -> Option<Arc<[f32]>>) -> Result<Vec<Arc<Voice>>> {
        self.entries.iter().map(|e| e.voice(&speaker).map(Arc::new)).collect()
    }

    pub fn featured(&self) -> impl Iterator<Item = &VoiceId> {
        self.entries.iter().filter(|e| e.featured).map(|e| &e.info.id)
    }

    fn parse(json: &str) -> serde_json::Result<Self> {
        let File { provenance, blend, best, voices } = serde_json::from_str(json)?;
        let entry = |r: Record| {
            let who = r.parts.iter().map(|p| p.speaker.as_str()).collect::<Vec<_>>().join(", ");
            let about_source = if r.parts.len() == 1 { &provenance } else { &blend };
            Entry {
                info: VoiceInfo {
                    id: r.id,
                    name: r.name,
                    tagline: r.tagline,
                    about: r.about,
                    presents: r.presents,
                    accent: r.accent,
                    kind: Kind::Human,
                    pitch: PitchRange { low: r.pitch[0], median: r.pitch[1], high: r.pitch[2] },
                    traits: Traits { breath: r.breath, grit: r.grit, brightness: r.brightness },
                    provenance: Provenance { source: about_source.source.replace("{speakers}", &who), ..about_source.clone() },
                },
                parts: r.parts,
                energy: r.energy,
                featured: r.shelf == Shelf::Featured,
            }
        };
        Ok(Self { entries: voices.into_iter().map(entry).collect(), best })
    }
}

impl Entry {
    fn voice(&self, speaker: impl Fn(usize) -> Option<Arc<[f32]>>) -> Result<Voice> {
        let mut vector = vec![0.0; rvc::spec::VOICE];
        for &Part { row, share, .. } in &self.parts {
            let part = speaker(row).filter(|p| p.len() == vector.len());
            let part = part.ok_or_else(|| VoiceError::Model(format!("the speaker table has no usable row {row}")))?;
            vector.iter_mut().zip(part.iter()).for_each(|(v, p)| *v += share * p);
        }
        Ok(Voice { info: self.info.clone(), data: VoiceData { engine: rvc::ENGINE.into(), vectors: vec![vector.into()] } })
    }
}

/// The file. Texts about the origin are stored once; `{speakers}` in them stands for the speakers of a voice.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    provenance: Provenance,
    blend: Provenance,
    best: Vec<Best>,
    voices: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: VoiceId,
    name: String,
    tagline: String,
    about: String,
    presents: Presents,
    accent: String,
    shelf: Shelf,
    /// Hz: 5th percentile, median, 95th percentile.
    pitch: [f32; 3],
    breath: f32,
    grit: f32,
    brightness: f32,
    energy: f32,
    parts: Vec<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
enum Shelf {
    Featured,
    Library,
}

/// Every rule of `docs/voices.md` that a program can check.
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    fn all() -> &'static [Entry] {
        &Library::built_in().entries
    }
    fn words(s: &str) -> Vec<String> {
        s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
    }
    /// Letters or sounds to change to get from one to the other.
    fn distance(a: &str, b: &str) -> usize {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, x) in a.chars().enumerate() {
            let mut corner = std::mem::replace(&mut row[0], i + 1);
            for (j, y) in b.iter().enumerate() {
                let cost = corner + usize::from(x != *y);
                corner = row[j + 1];
                row[j + 1] = cost.min(corner + 1).min(row[j] + 1);
            }
        }
        row[b.len()]
    }
    /// Roughly how a name sounds. `tools/ml/library/names.py` is stricter and uses a pronouncing dictionary.
    fn sound(name: &str) -> String {
        let mut s = name.to_lowercase();
        for pair in "ph f, ck k, ce se, ci si, cy si, ch 7, c k, qu kw, x ks, z s, ee i, ea i, y i, oo u".split(", ") {
            let (from, to) = pair.split_once(' ').unwrap();
            s = s.replace(from, to);
        }
        let mut out: Vec<char> = s.chars().collect();
        out.dedup();
        out.into_iter().collect()
    }

    #[test]
    fn has_every_voice_that_passed_and_the_blends() {
        let blends = all().iter().filter(|e| e.parts.len() > 1).count();
        assert_eq!((all().len(), blends), (114, 12));
        // Measured and left out: p300 (docs/engines/DECISION.md) and p253, Linen (docs/engines/README.md).
        assert!(all().iter().all(|e| e.parts.iter().all(|p| p.speaker != "p253" && p.speaker != "p300")));
        let ids: HashSet<_> = all().iter().map(|e| &e.info.id).collect();
        assert_eq!(ids.len(), all().len());
        for e in all() {
            assert!(e.parts.iter().all(|p| (1..=108).contains(&p.row) && p.share > 0.0), "{:?}", e.parts);
            assert!((e.parts.iter().map(|p| p.share).sum::<f32>() - 1.0).abs() < 1e-3, "{:?}", e.parts);
        }
        assert!(include_str!("../data/voices.json").len() < 80_000, "compact");
    }

    #[test]
    fn names_are_easy_to_tell_apart() {
        for (i, a) in all().iter().enumerate() {
            let a = &a.info.name;
            assert!((4..=9).contains(&a.len()) && a.starts_with(|c: char| c.is_ascii_uppercase()) && a[1..].chars().all(|c| c.is_ascii_lowercase()), "{a}");
            for b in all()[..i].iter().map(|b| &b.info.name) {
                assert!(a[..3] != b[..3], "{a} and {b} start alike");
                assert!(distance(&a.to_lowercase(), &b.to_lowercase()) >= 3, "{a} and {b} look alike");
                assert!(distance(&sound(a), &sound(b)) >= 2, "{a} and {b} sound alike");
            }
        }
    }

    /// Voices and assistants of other products, and the recordings used for testing.
    #[test]
    fn names_belong_to_nobody() {
        let taken = "Alexa Siri Cortana Bixby Alloy Ash Ballad Coral Echo Fable Nova Onyx Sage Shimmer Verse Marin Cedar Breeze Cove Ember Juniper Maple Arbor Sol Spruce Vale Sky \
                     Puck Charon Kore Fenrir Aoede Leda Orus Zephyr Rachel Domi Bella Elli Josh Arnold Adam Sam Aria Jenny Guy Jasper Pepper \
                     Andrea Antoni Blake Butter Darius Deepak Erick Glenn";
        let taken: HashSet<_> = words(taken).into_iter().collect();
        for e in all() {
            assert!(!taken.contains(&e.info.name.to_lowercase()), "{}", e.info.name);
        }
    }

    #[test]
    fn texts_have_the_right_form() {
        let (mut taglines, mut abouts) = (HashSet::new(), HashSet::new());
        let names: HashSet<_> = all().iter().map(|e| e.info.name.to_lowercase()).collect();
        for VoiceInfo { name, tagline, about, .. } in all().iter().map(|e| &e.info) {
            assert!((2..=3).contains(&tagline.split_whitespace().count()) && tagline.len() <= 24, "{name}: {tagline}");
            assert!((45..=100).contains(&about.len()), "{name}: {} letters", about.len());
            assert!(about.ends_with('.') && !about[..about.len() - 1].contains(['.', '!', '?', ';', ':']), "{name}: one sentence");
            for text in [tagline, about] {
                assert!(text.starts_with(char::is_uppercase) && !text.contains("  ") && text.is_ascii(), "{name}: {text}");
                assert!(words(text).iter().all(|w| !names.contains(w)), "{name}: a name in `{text}` would confuse the search");
            }
            assert!(taglines.insert(words(tagline)), "{name}: {tagline} is there twice");
            assert!(abouts.insert(words(about)), "{name}: {about} is there twice");
        }
    }

    /// Words other than the plain ones may appear in a few texts only, and no way to begin may take over.
    #[test]
    fn texts_do_not_repeat_themselves() {
        let plain = "a an the and or but so as if at of on in to it its is are be been has had that this with without from by for over under than then there where when who no not nor \
                     nothing every all only just like out up down into through right one very almost some more most little voice voices middle high low deep";
        let mut plain: HashSet<_> = words(plain).into_iter().collect();
        plain.extend(CLAIMS.iter().flat_map(|c| words(c.0)));
        let (mut used, mut first) = (HashMap::new(), HashMap::new());
        for i in all().iter().map(|e| &e.info) {
            let mine: HashSet<_> = words(&format!("{} {}", i.tagline, i.about)).into_iter().collect();
            mine.into_iter().for_each(|w| *used.entry(w).or_insert(0) += 1);
            *first.entry(words(&i.about)[0].clone()).or_insert(0) += 1;
        }
        let often: Vec<_> = used.iter().filter(|(w, n)| !plain.contains(*w) && **n > 6).collect();
        assert!(often.is_empty(), "{often:?}");
        let begins: Vec<_> = first.iter().filter(|(_, n)| **n > 17).collect();
        assert!(begins.is_empty(), "{begins:?}");
        assert!(used["like"] <= 115 / 4, "{} comparisons", used["like"]);
    }

    /// What a text says has to be measured. The limits for breath, grit and brightness are those of the filters in `vc-core`.
    type Claim = (&'static str, fn(&VoiceInfo) -> bool);
    const CLAIMS: &[Claim] = &[
        ("deep deepest low bass", |v| v.pitch.median < 135.0),
        ("middle", |v| (128.0..190.0).contains(&v.pitch.median)),
        ("high", |v| v.pitch.median >= 185.0),
        ("airy breathy whisper whispery hushed feathery feathered husky steam", |v| v.traits.breath > 0.6),
        ("air breath soft gentle gently", |v| v.traits.breath > 0.45),
        ("clear clean firm solid solidly compact focused dense", |v| v.traits.breath < 0.5),
        ("rough roughest gravel gravelly gritty rasp rugged craggy coarse crackle crackling crackles husky", |v| v.traits.grit > 0.6),
        ("grain grained grainy texture textured frayed fuzzy fuzz buzz buzzes", |v| v.traits.grit > 0.5),
        ("smooth smoothest polished seamless buffed", |v| v.traits.grit < 0.4),
        ("bright brightest brilliant crisp vivid shiny shining sparkling sunlit dazzling daylight", |v| v.traits.brightness > 0.6),
        ("dark darkest warm warmth mellow shaded shade", |v| v.traits.brightness < 0.4),
    ];
    const DENIALS: &[&str] = &["no", "not", "neither", "nor", "without", "never", "nothing", "free of", "hardly any", "very little", "so little", "from", "where"];

    #[test]
    fn texts_say_only_what_was_measured() {
        for i in all().iter().map(|e| &e.info) {
            for text in [words(&i.tagline), words(&i.about)] {
                for (at, word) in text.iter().enumerate() {
                    let before = format!(" {} ", text[at.saturating_sub(4)..at].join(" "));
                    if DENIALS.iter().any(|d| before.contains(&format!(" {d} "))) {
                        continue;
                    }
                    for (claims, holds) in CLAIMS {
                        assert!(!claims.split(' ').any(|c| c == word) || holds(i), "{}: `{word}` does not fit {:?} {:?}", i.name, i.pitch, i.traits);
                    }
                }
            }
        }
    }

    /// Nothing about the speaker, nothing rude, nothing that only the user's own delivery decides, no worn-out words.
    #[test]
    fn texts_avoid_what_they_should() {
        let banned = "man men woman women male female boy girl lady guy gentleman masculine feminine manly girly sexy sultry seductive exotic foreign accent accented native ethnic \
                      english scottish irish american canadian indian african australian welsh british old young youthful elderly mature child \
                      ugly harsh shrill whiny nasal annoying dull creepy weird boring flat fat thick lively energetic fast slow quick lazy sleepy excited angry sad cheerful \
                      velvet velvety silky honey honeyed smoky crystal chocolate buttery perfect unique";
        let banned: HashSet<_> = words(banned).into_iter().collect();
        for VoiceInfo { name, tagline, about, .. } in all().iter().map(|e| &e.info) {
            for w in words(&format!("{name} {tagline} {about}")) {
                assert!(!banned.contains(&w) && !w.contains(|c: char| c.is_ascii_digit()), "{name}: `{w}`");
            }
        }
    }

    #[test]
    fn measurements_fill_the_scale() {
        for e in all() {
            let (p, t) = (e.info.pitch, e.info.traits);
            assert!(50.0 < p.low && p.low < p.median && p.median < p.high && p.high < 400.0, "{} {p:?}", e.info.name);
            assert!([t.breath, t.grit, t.brightness, e.energy].iter().all(|x| (0.0..=1.0).contains(x)), "{} {t:?}", e.info.name);
        }
        let traits: [fn(&Entry) -> f32; 4] = [|e| e.info.traits.breath, |e| e.info.traits.grit, |e| e.info.traits.brightness, |e| e.energy];
        for (i, t) in traits.iter().enumerate() {
            let share = |f: &dyn Fn(f32) -> bool| all().iter().filter(|e| f(t(e))).count() as f32 / all().len() as f32;
            assert!(all().iter().any(|e| t(e) == 0.0) && all().iter().any(|e| t(e) == 1.0), "trait {i}");
            assert!(share(&|x| x > 0.6) > 0.2 && share(&|x| x < 0.4) > 0.2 && share(&|x| (0.4..=0.6).contains(&x)) > 0.1, "trait {i}: a filter would be nearly empty");
        }
        assert!(all().is_sorted_by_key(|e| e.info.pitch.median));
    }

    /// A label is a claim like any other: it has to be measured. And whoever compares two of these voices must hear a difference.
    #[test]
    fn best_voices_are_what_they_are_called() {
        let best = &Library::built_in().best;
        assert!((2..=6).contains(&best.len()) && best[0].label == "Woman" && best[1].label == "Man");
        let of = |b: &Best| all().iter().find(|e| e.info.id == b.voice).unwrap_or_else(|| panic!("{} is not in the library", b.voice.0));
        for (i, b) in best.iter().enumerate() {
            let e = of(b);
            assert_eq!(e.parts.len(), 1, "{}: how close a blend comes to its voice cannot be measured", b.label);
            let mut said = words(&b.label);
            let presents = if said.pop().unwrap() == "woman" { Presents::Feminine } else { Presents::Masculine };
            assert_eq!(e.info.presents, presents, "{}", b.label);
            for w in said {
                let mut claims = CLAIMS.iter().filter(|c| c.0.split(' ').any(|c| c == w)).peekable();
                assert!(claims.peek().is_some() && claims.all(|c| (c.1)(&e.info)), "{}: `{w}` does not fit {:?} {:?}", b.label, e.info.pitch, e.info.traits);
            }
            for (other, o) in best[..i].iter().map(|o| (o, of(o))) {
                let (t, u) = (e.info.traits, o.info.traits);
                let far = [(e.info.pitch.median / o.info.pitch.median).log2(), t.breath - u.breath, t.grit - u.grit, t.brightness - u.brightness];
                assert!(b.label != other.label && far.iter().any(|x| x.abs() > 0.3), "{} and {} are too much alike", b.label, other.label);
            }
        }
    }

    #[test]
    fn first_shelf_covers_the_range() {
        let shelf: Vec<_> = all().iter().filter(|e| e.featured).collect();
        assert_eq!((shelf.len(), Library::built_in().featured().count()), (24, 24));
        let count = |l: &[&Entry], f: &dyn Fn(&VoiceInfo) -> bool| l.iter().filter(|e| f(&e.info)).count();
        // Deep, middle and high as in the filter of `vc-core`.
        let bands: [fn(&VoiceInfo) -> bool; 3] = [|v| v.pitch.median < 135.0, |v| (135.0..185.0).contains(&v.pitch.median), |v| v.pitch.median >= 185.0];
        for band in bands {
            assert!(count(&shelf, &band) >= 6);
        }
        for (p, least) in [(Presents::Feminine, 9), (Presents::Masculine, 9), (Presents::Between, 2)] {
            assert!(count(&shelf, &|v| v.presents == p) >= least, "{p:?}");
        }
        let traits: [fn(&VoiceInfo) -> f32; 3] = [|v| v.traits.breath, |v| v.traits.grit, |v| v.traits.brightness];
        for (i, t) in traits.iter().enumerate() {
            assert!(count(&shelf, &|v| t(v) > 0.6) >= 5 && count(&shelf, &|v| t(v) < 0.4) >= 5, "trait {i}");
        }
        assert!(shelf.iter().map(|e| &e.info.accent).collect::<HashSet<_>>().len() >= 8);
    }

    #[test]
    fn origin_is_told_plainly() {
        let accents = ["American", "Australian", "Canadian", "English", "Indian", "Irish", "New Zealand", "Northern Irish", "Scottish", "South African", "Welsh"];
        for e in all() {
            let (v, p) = (&e.info, &e.info.provenance);
            let blend = e.parts.len() > 1;
            assert!(if blend { v.accent == "Mixed" } else { v.accent == "Unknown" || accents.contains(&v.accent.as_str()) }, "{}: {}", v.name, v.accent);
            assert!(p.source.contains("VCTK Corpus 0.92") && p.license == "CC BY 4.0" && !p.source.contains('{'), "{p:?}");
            let speakers = p.source.split([' ', ',']).filter(|w| w.len() == 4 && w.starts_with('p')).count();
            assert_eq!(speakers, e.parts.len(), "{}", p.source);
            assert!(p.attribution.contains("Yamagishi") && p.attribution.contains("https://doi.org/10.7488/ds/2645") && p.attribution.contains("Changes:"), "{p:?}");
            assert!(p.consent.contains("not published") && p.consent.contains("nobody has asked them"), "{p:?}");
            assert_eq!(v.kind, Kind::Human);
        }
        assert!(all().iter().filter(|e| e.info.accent == "Unknown").count() >= 11, "the corpus list has gaps, and they are not guessed");
    }

    #[test]
    fn voices_come_out_of_the_table() {
        let table: Vec<Arc<[f32]>> = (0..109).map(|r| (0..256).map(|i| (r * 256 + i) as f32).collect()).collect();
        let voices = Library::built_in().voices(|r| table.get(r).cloned()).unwrap();
        for (v, e) in voices.iter().zip(all()) {
            assert_eq!((v.data.engine.as_str(), v.data.vectors.len(), v.data.vectors[0].len()), (rvc::ENGINE, 1, 256));
            let wanted: f32 = e.parts.iter().map(|p| p.share * table[p.row][7]).sum();
            assert!((v.data.vectors[0][7] - wanted).abs() < 0.5, "{}", v.info.name);
        }
        assert!(matches!(Library::built_in().voices(|_| None), Err(VoiceError::Model(_))));
        assert!(matches!(Library::built_in().voices(|_| Some(vec![0.0; 3].into())), Err(VoiceError::Model(_))));
    }
}
