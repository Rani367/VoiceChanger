//! Forty placeholder voices with made-up measurements.
use vc_ui::voice::Traits;

pub struct Voice {
    pub name: &'static str,
    /// Two or three words for the card.
    pub manner: &'static str,
    /// One sentence for the stage.
    pub line: &'static str,
    pub traits: Traits,
}

macro_rules! voices { ($($n:literal $t:literal $l:literal $hz:literal $b:literal $g:literal $br:literal;)*) => {
    pub const VOICES: &[Voice] = &[$(Voice { name: $n, manner: $t, line: $l, traits: Traits { hz: $hz, breath: $b, grit: $g, bright: $br } }),*];
}}

voices! {
    "Osgood" "Cavernous" "Slow and enormous, as if the room is speaking." 76.0 0.15 0.35 0.20;
    "Bram" "Gravel, patient" "Rough at the edges and never in a hurry." 80.0 0.20 0.95 0.25;
    "Thane" "Dark, level" "A flat calm with a lot of weight under it." 84.0 0.10 0.40 0.30;
    "Marlow" "Low, close" "Leans into the microphone and keeps a secret." 88.0 0.75 0.30 0.35;
    "Ruben" "Broad, warm" "Tells the same story twice and you let him." 92.0 0.25 0.25 0.45;
    "Casimir" "Velvet" "Smooth all the way down, with no rough patch." 96.0 0.40 0.05 0.40;
    "Hollis" "Dry, wry" "Every sentence lands a beat later than expected." 100.0 0.20 0.55 0.50;
    "Dov" "Sturdy" "Plain, solid and easy to trust." 104.0 0.12 0.30 0.50;
    "Lazlo" "Smoky" "Late evening, last table, one more question." 108.0 0.60 0.75 0.40;
    "Anselm" "Measured" "Reads the small print aloud and makes it clear." 112.0 0.15 0.10 0.55;
    "Corin" "Easy, open" "Sounds like he is already on your side." 116.0 0.30 0.12 0.65;
    "Weston" "Crisp" "Clean consonants, short vowels, no filler." 120.0 0.08 0.15 0.80;
    "Teo" "Bright, quick" "Talks with his hands, even on a call." 125.0 0.18 0.18 0.85;
    "Ishaan" "Clear, even" "Steady pace and a very clean top end." 129.0 0.12 0.08 0.75;
    "Fenn" "Boyish" "Half a laugh is always on the way." 134.0 0.35 0.20 0.80;
    "Quill" "Reedy" "Thin, bookish and precise." 139.0 0.25 0.45 0.90;
    "Ellery" "In between" "Could be anyone, and that is the point." 145.0 0.30 0.10 0.60;
    "Sol" "Sunny" "Every line goes up at the end." 150.0 0.20 0.12 0.90;
    "Ash" "Husky" "Soft start, rough finish." 155.0 0.70 0.70 0.45;
    "Rune" "Cool, flat" "Keeps the temperature low on purpose." 160.0 0.15 0.15 0.50;
    "Imogen" "Rich, low" "A deep alto that fills a doorway." 165.0 0.25 0.15 0.45;
    "Vesper" "Hushed" "Almost a whisper, but you hear every word." 170.0 0.95 0.10 0.40;
    "Noor" "Warm, sure" "Explains hard things without slowing down." 175.0 0.25 0.08 0.65;
    "Delphine" "Silky" "Long vowels, soft landings." 180.0 0.55 0.05 0.60;
    "Greta" "Firm" "Says it once." 185.0 0.08 0.25 0.70;
    "Saoirse" "Lilting" "The melody arrives before the meaning." 190.0 0.30 0.08 0.80;
    "Juno" "Bold" "Front of the stage, no monitor needed." 195.0 0.10 0.35 0.85;
    "Maren" "Sea-worn" "Salt in it, and a long view." 199.0 0.45 0.60 0.55;
    "Odile" "Poised" "Each word set down like a glass." 204.0 0.20 0.05 0.75;
    "Tamsin" "Playful" "You can hear the raised eyebrow." 209.0 0.22 0.15 0.90;
    "Ione" "Airy" "More breath than voice, in a good way." 214.0 0.90 0.05 0.70;
    "Priya" "Polished" "Ready for broadcast at any hour." 219.0 0.12 0.05 0.85;
    "Wren" "Small, bright" "Quick, light and close to the mic." 225.0 0.35 0.10 0.95;
    "Calla" "Gentle" "Unhurried and kind, good for long listening." 231.0 0.60 0.05 0.60;
    "Birdie" "Chatty" "Three thoughts in one breath." 238.0 0.25 0.18 0.95;
    "Lumi" "Glassy" "Clear as a struck glass, and as brief." 245.0 0.30 0.02 1.00;
    "Pia" "Sweet" "Rounded, sugared, slightly too cheerful." 253.0 0.35 0.05 0.90;
    "Zuzu" "Mischief" "Up to something and enjoying it." 262.0 0.28 0.30 0.95;
    "Tansy" "Elfin" "Tiny, nimble, faintly unreal." 274.0 0.50 0.08 0.95;
    "Pip" "Tiny" "The smallest voice in the building." 290.0 0.40 0.05 1.00;
}
