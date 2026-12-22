//! What the user reads aloud.

use crate::store::random;

/// For the first take. Varied sounds, about six seconds each, nothing embarrassing to say aloud.
pub const LINES: [&str; 4] = [
    "The quick morning train was late again, so we shared coffee, warm rolls and a few good jokes.",
    "Just north of the bridge there is a quiet shop where they fix old radios and sell fresh bread.",
    "My neighbour's grey cat jumps over the garden fence each evening, chasing shadows and yellow leaves.",
    "Please bring five blue boxes, a sharp pencil and the long rope we used on the beach in June.",
];

/// The line for take number `n`.
pub fn line(n: usize) -> &'static str {
    LINES[n % LINES.len()]
}

const WORDS: [&str; 48] = [
    "amber", "anchor", "basket", "bottle", "candle", "canyon", "castle", "cedar", "copper", "cotton", "desert", "dragon", "ember", "falcon", "feather",
    "forest", "garden", "ginger", "harbour", "hazel", "island", "ivory", "jacket", "jungle", "kettle", "ladder", "lantern", "lemon", "marble", "meadow",
    "mirror", "needle", "ocean", "orange", "paper", "pepper", "pillow", "planet", "pocket", "rabbit", "ribbon", "river", "saddle", "silver", "summer",
    "thunder", "velvet", "winter",
];

/// A sentence that agrees to the copy, with words nobody could have recorded beforehand.
pub fn consent() -> String {
    let mut seed = random();
    let mut words: Vec<&str> = Vec::new();
    while words.len() < 4 {
        let w = WORDS[(seed % WORDS.len() as u64) as usize];
        seed = random();
        if !words.contains(&w) {
            words.push(w);
        }
    }
    format!("I agree that a copy of my voice is made on this computer. Today's words are {}, {}, {} and {}.", words[0], words[1], words[2], words[3])
}

/// Time a calm reader needs: 4.5 syllables per second, counted as groups of vowels.
pub fn seconds(text: &str) -> f32 {
    let vowel = |c: char| "aeiouy".contains(c.to_ascii_lowercase());
    let per_word = |w: &str| {
        let c: Vec<char> = w.chars().collect();
        (0..c.len()).filter(|&i| vowel(c[i]) && (i == 0 || !vowel(c[i - 1]))).count().max(1)
    };
    text.split_whitespace().map(per_word).sum::<usize>() as f32 / 4.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_take_about_six_seconds() {
        for l in LINES {
            assert!((4.0..8.0).contains(&seconds(l)), "{} {l}", seconds(l));
        }
    }

    #[test]
    fn no_two_consent_phrases_are_alike() {
        let all: std::collections::HashSet<String> = (0..200).map(|_| consent()).collect();
        assert!(all.len() > 195, "{}", all.len());
        assert!((6.0..12.0).contains(&seconds(&consent())), "{}", seconds(&consent()));
    }
}
