# The voice library

114 voices come with the program: 102 speakers of a public speech corpus that passed the tests in [engines/rvc.md](engines/rvc.md), and 12 blends that fill gaps between them. One more, Linen (p253), was taken out later because its live sound scored below the bar ([engines/README.md](engines/README.md)): it is on the shelf "Hidden" in `words.tsv`. Six of them are the [best voices](#the-best-voices): the app shows them first, and the first run uses them too.

| File | What it is |
|---|---|
| `crates/vc-voice/data/voices.json` | The library, one line per voice, built into the program |
| `crates/vc-voice/src/library.rs` | Loads it. Its tests check every rule on this page that a program can check |
| `tools/ml/library/words.tsv` | Names, taglines, descriptions, shelf. **Edit texts here**, then run `build.py` |
| `tools/ml/library/measured.json` | Pitch, traits and scores of every voice, with the raw measures behind them |
| `tools/ml/library/best.json` | Scores of the 31 voices the best ones were chosen from, recording by recording, from `best.py`. The choice itself is `BEST` in `build.py` |
| `tools/ml/library/blends.json` | Recipes of the blends |

## Where the voices come from

- **Recordings:** [CSTR VCTK Corpus 0.92](https://doi.org/10.7488/ds/2645), University of Edinburgh, by Junichi Yamagishi, Christophe Veaux and Kirsten MacDonald, licence CC BY 4.0. The licence allows any use, also commercial, if the source is named and changes are stated. Every voice carries that text.
- **Model:** the RVC v2 base model, which its authors [trained on VCTK](https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI/blob/main/docs/en/README.en.md). The voice data are 256 numbers per speaker. The weights are tagged MIT, but our record in `models/downloads.json` notes that the project also says "research use only". That is fine for personal use. Clear it up before giving the program to others.
- **Consent, plainly:** the speakers read sentences aloud for a public corpus made for speech synthesis. The [corpus page](https://datashare.ed.ac.uk/handle/10283/3443) does not say what they agreed to, and nobody has asked them about this app. The corpus' [page on Hugging Face](https://huggingface.co/datasets/CSTR-Edinburgh/vctk) asks users not to try to find out who the speakers are. The program shows the corpus number of a speaker as the source and nothing else.
- **They are not copies.** Converted speech is much closer to its speaker (0.65 on average) than to anyone else (0.12), but two real clips of one person reach 0.84.

## What the numbers mean

| Shown as | Measured from |
|---|---|
| Pitch low, median, high | 5th, 50th and 95th percentile of the pitch in the speaker's clip, in Hz. All speakers read the same sentence |
| Breath | How weakly the cepstral peak stands out, and energy above 5 kHz |
| Grit | Harmonics-to-noise ratio, jitter, shimmer, and in the speaker's clip also creak |
| Brightness | Loudness-weighted centre of the spectrum, and energy above 1 kHz against below |
| Energy | How fast and how melodically the speaker read the sentence |

Each trait runs from 0 to 1 inside this library: 0 is the 3rd percentile of the 103 speakers and 1 the 97th. Four converted clips count two thirds, because they are what people will hear, and the real clip one third. Breath and grit are corrected for pitch, because deep voices always measure as rougher: they say "for a voice of this height". Brightness is not corrected, so high voices are brighter on average (r = 0.5).

How far to trust them:

- **Breath and brightness are solid.** Speaker's clip and converted speech agree with r = 0.80 and 0.89.
- **Grit is weaker.** The two agree with r = 0.34 only, so a rough speaker is not always a rough voice here. Within converted speech it is stable: four different sources rank the voices nearly alike (alpha 0.96 to 0.99 before the pitch correction).
- **Energy does not carry over.** Speed and melody of converted speech are the user's (alpha 0.04 and 0.30). The number is stored for sorting, and no text promises it.
- **Accent does not carry over either.** The accent on a card is what the corpus list says about the speaker. Someone who picks an Irish voice does not start to sound Irish.
- These are measurements. Nobody has compared the texts with the voices by ear yet.

"Feminine" and "Masculine" come from the corpus list for 92 speakers. For the 11 without an entry, pitch decides: every man in the list is below 152 Hz and every woman above 158. A classifier that hears only timbre was right for all 92 in a leave-one-out test, and gives the same answer for ten of the 11. The last one, at 153 Hz, it cannot place (0.53), so that voice is "Between", like the blends of a man and a woman. The accent of those 11 speakers, and of one whose list entry says "Unknown", is shown as "Unknown".

## Rules for names and texts

1. A name is one everyday word of 4 to 9 letters that is easy to say. It is not a first name, a brand, or a voice of another product.
2. No two names start with the same three letters, look alike (3 letters differ), sound alike (3 sounds differ) or rhyme.
3. Names follow timbre, not gender or accent. An airy bass is called Plume and a rough high voice Banjo. A word that people link to a country is not given to a speaker from there.
4. A tagline has two or three words. A description is one sentence of 45 to 100 characters.
5. **Every claim must be measured.** "Breathy", "rough", "bright" and "warm" follow the same limits as the filters in the app (above 0.6 or below 0.4), "deep" means below 135 Hz and "high" 185 Hz or more. The list of words with their limits is `CLAIMS` in `library.rs`.
6. Nothing about the person: no gender, age, origin or character. Nothing rude. No promise about speed or mood, because those come from the user.
7. No tagline, sentence or picture appears twice, and no word outside the plain ones appears in more than six texts.

## Blends

A blend is the plain average of two speakers with a pitch of its own. 73 were tried and 12 kept, three of them (the high ones) with a slightly changed pitch and new scores:

| Gap | Blends | Why |
|---|---|---|
| Very deep | 70, 71, 72 Hz | The deepest speaker has 76 Hz |
| Warm and low | 90, 102, 106 Hz | More shades of dark, breathy and lightly grained. The smallest of the four gaps: ten speakers below 135 Hz are already this dark |
| Between | 138, 140, 145 Hz | No speaker lies between 131 and 143 Hz, and only one voice was neither feminine nor masculine |
| Bright and high | 252, 260, 268 Hz | The highest speaker has 247 Hz |

They had to pass the bar of the speakers: naturalness (mos) at least 4.0 on average with no file below 3.79, and at most 10 % wrong words (median). Nobody has recorded a blend, so "sounds like its own clip" became "sounds like itself": each of its four conversions is closer to the other three than to any speaker, at least as close as the least consistent speaker (0.776), and its similarity to every speaker and every other blend is at most 0.76, that of the closest pair of speakers.

Choosing 12 of 73 on four sources could favour lucky ones, so the 12 were also scored on four sources that had no part in the choice (Darius, Deepak, Erick, Glenn): mos 4.27 on average, against 4.20 for 18 speakers on the same sources. Deepak is hard for every voice: 3.75 for the blends, 3.83 for the speakers, with single files down to 3.53 for both. The blends below 73 Hz have a lower ovrl (3.09 to 3.16) than most speakers (3.32 on average).

## The best voices

114 voices are too many to choose from, so the app begins with one voice for each of six kinds. "Best" is a measurement, and **nobody has listened**. The cards say
"Woman", not "the best woman".

| Kind | Voice | Hz | mos | lowest | similarity | words changed | on four whole recordings: mos, lowest, words changed |
|---|---|---|---|---|---|---|---|
| Woman | Papaya | 201 | 4.02 | 2.81 | 0.57 | 24 % | 4.12, 3.62, 23 % |
| Man | Acorn | 94 | 4.23 | 3.96 | 0.60 | 16 % | not measured |
| Soft woman | Flannel | 184 | 3.99 | 2.66 | 0.69 | 18 % | 3.98, 3.33, 10 % |
| Deep man | Parchment | 76 | 4.10 | 3.60 | 0.63 | 16 % | 4.29, 3.83, 12 % |
| Bright woman | Solstice | 240 | 4.06 | 3.54 | 0.58 | 26 % | 4.08, 3.58, 15 % |
| Husky woman | Bonfire | 206 | 4.02 | 3.24 | 0.57 | 21 % | 4.14, 3.78, 20 % |

**How.** From `measured.json` we took 31 speakers, five to eight for each kind that could be one (blends are left out: nobody has recorded them, so there is nothing to compare
them with). The live engine at "Best" spoke with each of them for all ten recordings of `testdata/sources`, women and men between 72 and 365 Hz, and `best.py` scored the
310 files. To save time only the last 5 s of each recording were used, and the engine had not heard the speaker before. So the numbers are lower than others on this page: the
31 voices have 3.94 on average. Then seven voices with open questions spoke four recordings on which they had differed (Darius, Deepak, Glenn, Midlands) in full, with an engine that
knew the speaker, as in the app. Words are counted on seven recordings, 76 words in all, or on three of the four, 60 words.

**How sure.** Differences are file by file, with their standard error.

- **Man** is the clearest: Acorn has the best average and the best worst case of all 31. Its lead over the next men (Tundra, Gingham, Summit, Orchard, Anchor) is only 0.06 to 0.09, ± 0.07.
- **Woman:** Papaya, Bonfire, Flannel and Dolphin cannot be told apart (0.00 to 0.06, ± 0.06 to 0.11). Bonfire has the better worst case, but it is the breathiest and one of the roughest
  women here. "Woman" without another word has to be a voice without extremes, so that is Papaya, and Bonfire became a kind of its own.
- **Soft woman:** Flannel is ahead of Lullaby (+0.27 ± 0.09) and Barley (+0.46 ± 0.06), less surely of Cosmos and Mulberry (+0.10 ± 0.05, +0.11 ± 0.10).
- **Bright woman:** Solstice and Mica are equal (0.00 ± 0.06), and also in full (+0.10 ± 0.14). Solstice changes fewer words in `measured.json` (5 against 11 %) and is farther from "Woman".
- **Deep man:** Parchment, Tundra and Ocelot are equal (0.02 to 0.06, ± 0.04 to 0.09). Parchment changes fewer words than Tundra, both times (16 against 24 %, 12 against 27 %). Tundra is closer to its speaker (0.77).
- **Artefacts** decided nothing. The pitch leaves the melody by more than 3 semitones in 1.7 to 3.0 % of the frames, most often for Deepak (4 to 11 %), and in full with
  Parchment for Glenn too (7 %). On average no voice is noticeably noisier than the clip of its speaker (0.3 dB at most).
- **A rough man** was dropped: the best four (Trombone, Marmalade, Toucan, Timber) are 0.23 to 0.38 behind Acorn, each by three standard errors or more.
- **The user's own pitch does not change the choice.** For the four recordings above 140 Hz Bonfire is better than Papaya (0.20 ± 0.09), for the six below Papaya is (0.14 ± 0.15). That is a hint, not
  enough for a rule.
- Deep speakers lose nothing with high voices: five of the women have a mos of 4.31 to 4.49 on the full recordings of Darius (72 Hz) and Midlands (79 Hz). So the app does not warn that one of these six is far from the user's own voice.

## Featured voices

24 voices are marked "featured": a spread over pitch, traits, accent and presentation. The app does not show the mark. `shelf.py` starts from a few voices and adds the one farthest from those already
chosen, minus a penalty for weaker scores. Two picks were then changed by hand: Flannel, second in the ranking of all speakers, replaced Fleece, which scored lower, and Horizon replaced Quartz, to have a third voice in between.

It started from six voices that were the first run until the best voices took their place. They had been chosen from 18 speakers with ten whole recordings, converted as files:

| Voice | Hz | mos over 10 sources | lowest file | similarity | wrong words |
|---|---|---|---|---|---|
| Serenade | 88 | 4.30 | 3.72 | 0.68 | 6 % |
| Anchor | 114 | 4.44 | 3.92 | 0.67 | 5 % |
| Oxbow | 152 | 4.42 | 3.90 | 0.63 | 6 % |
| Galleon | 178 | 4.36 | 3.96 | 0.69 | 6 % |
| Lullaby | 200 | 4.30 | 3.91 | 0.67 | 4 % |
| Solstice | 240 | 4.39 | 3.97 | 0.62 | 5 % |

Wrong words leave out three sources: Andrea and Erick, which are not in English as far as the transcriber can tell, and Glenn, whose original it already misreads.

## Rebuilding

```
cd tools/ml
python library/measure.py ...      # one row of measures per sound file
python library/render.py ...       # speech in blended voices
python score.py ...                # the common judge
python library/collect.py WORK --save
python library/build.py            # writes voices.json and the table below
cargo test -p vc-voice library
```

For the best voices: `convert_live` ([commands](engines/README.md#commands)) with the voices as targets and all recordings, then `python library/best.py FOLDER`.

`collect.py` lists what WORK must hold.

## All voices

Deep to high. Scores are `score.py` means over four sources, whole-file conversion: mos and ovrl from 1 to 5, wer in %.

<!-- table -->

| Voice | Tagline | Hz | Comes across as | Accent of the speaker | Breath | Grit | Bright | mos | ovrl | wer | Source |
|---|---|---|---|---|---|---|---|---|---|---|---|
| Canyon (featured) | Rough, roomy bass | 70 | masculine | Mixed | 1.0 | 1.0 | 0.4 | 4.45 | 3.09 | 7 | p326 + p281 |
| Fathom | Dark, hushed depths | 71 | masculine | Mixed | 0.8 | 0.5 | 0.2 | 4.52 | 3.11 | 5 | p237 + p256 |
| Basalt | Husky bedrock | 72 | masculine | Mixed | 0.6 | 0.7 | 0.5 | 4.55 | 3.16 | 8 | p256 + p274 |
| Parchment **(Deep man)** | Husky, bottomless bass | 76 | masculine | English | 1.0 | 0.7 | 0.1 | 4.55 | 3.23 | 5 | p254 |
| Tundra (featured) | Low, hushed, warm | 78 | masculine | Scottish | 1.0 | 0.5 | 0.0 | 4.40 | 3.31 | 7 | p237 |
| Plume (featured) | Weightless bass | 79 | masculine | Australian | 0.9 | 0.5 | 0.5 | 4.45 | 3.18 | 7 | p326 |
| Ocelot | Neatly raked gravel | 84 | masculine | English | 0.4 | 0.7 | 0.4 | 4.57 | 3.40 | 7 | p256 |
| Serenade (featured) | Smooth low end | 88 | masculine | Irish | 0.6 | 0.0 | 0.3 | 4.36 | 3.39 | 7 | p245 |
| Biscuit | Shaded, woody, low | 89 | masculine | Scottish | 0.4 | 0.5 | 0.3 | 4.37 | 3.39 | 7 | p281 |
| Lagoon | Low, warm, sheltered | 90 | masculine | Mixed | 0.7 | 0.5 | 0.1 | 4.36 | 3.39 | 5 | p270 + p245 |
| Jigsaw | Firm and gravelly | 93 | masculine | Unknown | 0.2 | 0.8 | 0.4 | 4.25 | 3.41 | 7 | p347 |
| Timber | Rolling low rumble | 93 | masculine | Unknown | 0.6 | 0.8 | 0.5 | 4.33 | 3.44 | 7 | p360 |
| Marmalade (featured) | Rough-hewn and deep | 93 | masculine | Scottish | 0.4 | 0.8 | 0.5 | 4.46 | 3.44 | 7 | p284 |
| Bellows | Low-lit and breathy | 94 | masculine | Canadian | 1.0 | 0.5 | 0.1 | 4.38 | 3.38 | 8 | p316 |
| Acorn **(Man)** | Deep and sturdy | 94 | masculine | English | 0.1 | 0.4 | 0.4 | 4.52 | 3.45 | 5 | p274 |
| Tempo | Dense and direct | 97 | masculine | American | 0.0 | 0.6 | 0.6 | 4.30 | 3.49 | 7 | p311 |
| Fleece | Warm night air | 97 | masculine | Unknown | 0.9 | 0.0 | 0.0 | 4.29 | 3.37 | 7 | p345 |
| Rocket | Deep with bite | 99 | masculine | American | 0.0 | 0.7 | 0.7 | 4.23 | 3.33 | 7 | p334 |
| Encore | Clear, broad, low | 100 | masculine | Northern Irish | 0.1 | 0.5 | 0.5 | 4.25 | 3.35 | 7 | p304 |
| Tweed | Dark wool blanket | 100 | masculine | Unknown | 0.6 | 0.8 | 0.3 | 4.17 | 3.27 | 9 | p364 |
| Nimbus | Soft, shaded, low | 100 | masculine | English | 0.8 | 0.2 | 0.0 | 4.44 | 3.42 | 11 | p287 |
| Cottage | Mellow lowland | 102 | masculine | Scottish | 0.6 | 0.3 | 0.1 | 4.31 | 3.39 | 9 | p246 |
| Vesper (featured) | Warm, worn-in low | 102 | masculine | Mixed | 0.7 | 0.6 | 0.1 | 4.34 | 3.33 | 4 | p270 + p363 |
| Cinder | Crackling embers | 102 | masculine | Unknown | 1.0 | 0.9 | 0.2 | 4.21 | 3.34 | 8 | p363 |
| Foxglove | Easy, airy depth | 103 | masculine | Scottish | 0.7 | 0.4 | 0.3 | 4.37 | 3.34 | 7 | p275 |
| Fjord | Round and clear | 104 | masculine | Scottish | 0.2 | 0.2 | 0.2 | 4.41 | 3.37 | 7 | p263 |
| Gazebo | Gentle low glide | 104 | masculine | Northern Irish | 0.7 | 0.1 | 0.4 | 4.28 | 3.35 | 7 | p292 |
| Grotto | Thoroughly warm | 104 | masculine | English | 0.7 | 0.4 | 0.0 | 4.35 | 3.37 | 7 | p270 |
| Dusk | Low, smooth, lamplit | 106 | masculine | Mixed | 0.5 | 0.3 | 0.0 | 4.25 | 3.38 | 7 | p345 + p272 |
| Cypress | Deep, no corners | 108 | masculine | English | 0.5 | 0.3 | 0.2 | 4.35 | 3.34 | 7 | p278 |
| Alder | Mellow and plain | 108 | masculine | English | 0.4 | 0.3 | 0.3 | 4.41 | 3.36 | 11 | p232 |
| Heron | Polished low notes | 110 | masculine | English | 0.4 | 0.1 | 0.3 | 4.21 | 3.35 | 5 | p226 |
| Sundial | Clean-cut depth | 110 | masculine | Scottish | 0.1 | 0.2 | 0.6 | 4.36 | 3.37 | 7 | p285 |
| Button | Deep, clear glass | 112 | masculine | English | 0.0 | 0.2 | 0.5 | 4.36 | 3.39 | 5 | p259 |
| Gingham | Low, finely textured | 113 | masculine | English | 0.4 | 0.6 | 0.5 | 4.52 | 3.30 | 11 | p258 |
| Anchor (featured) | Warm, firm, low | 114 | masculine | Irish | 0.2 | 0.3 | 0.3 | 4.45 | 3.37 | 7 | p298 |
| Archway | Uncluttered depth | 114 | masculine | Scottish | 0.2 | 0.3 | 0.3 | 4.40 | 3.33 | 8 | p241 |
| Easel (featured) | Compact and low | 115 | masculine | Indian | 0.3 | 0.6 | 0.4 | 4.44 | 3.33 | 7 | p251 |
| Quince | Grainy but clear | 115 | masculine | Scottish | 0.4 | 0.6 | 0.5 | 4.37 | 3.34 | 5 | p271 |
| Toucan | Proudly rough-edged | 116 | masculine | English | 0.5 | 0.9 | 0.5 | 4.41 | 3.33 | 4 | p279 |
| Trombone (featured) | Low, bright, brassy | 116 | masculine | Unknown | 0.0 | 0.7 | 0.8 | 4.38 | 3.28 | 5 | p315 |
| Ledger | Low, warm, tidy | 116 | masculine | English | 0.2 | 0.3 | 0.3 | 4.26 | 3.32 | 5 | p243 |
| Granite | Tight-grained and low | 116 | masculine | English | 0.0 | 0.6 | 0.5 | 4.43 | 3.31 | 5 | p227 |
| Summit | Clear, low, balanced | 117 | masculine | Scottish | 0.2 | 0.3 | 0.5 | 4.44 | 3.27 | 5 | p252 |
| Rhubarb | Bright and craggy | 118 | masculine | Unknown | 0.5 | 1.0 | 0.6 | 4.22 | 3.32 | 5 | p374 |
| Pebble | Neat and low | 118 | masculine | Canadian | 0.3 | 0.2 | 0.4 | 4.29 | 3.38 | 7 | p302 |
| Orchard | Warm, well defined | 120 | masculine | Scottish | 0.3 | 0.4 | 0.3 | 4.44 | 3.27 | 5 | p260 |
| Rosewood | Dark and smooth | 121 | masculine | Scottish | 0.5 | 0.3 | 0.1 | 4.26 | 3.24 | 5 | p272 |
| Overture | Smooth lower middle | 130 | masculine | Scottish | 0.3 | 0.3 | 0.5 | 4.38 | 3.29 | 5 | p247 |
| Denim | Clear with grain | 131 | masculine | English | 0.4 | 0.7 | 0.4 | 4.36 | 3.22 | 7 | p286 |
| Mosaic | Warm, patterned middle | 138 | between | Mixed | 0.4 | 0.6 | 0.2 | 4.36 | 3.13 | 9 | p272 + p265 |
| Riverbend (featured) | Airy, pebbled middle | 140 | between | Mixed | 0.7 | 0.9 | 0.5 | 4.42 | 3.19 | 7 | p262 + p363 |
| Voyage | True middle ground | 143 | masculine | Scottish | 0.5 | 0.4 | 0.4 | 4.39 | 3.26 | 11 | p255 |
| Horizon (featured) | Clear, level, bright | 145 | between | Mixed | 0.0 | 0.3 | 0.6 | 4.44 | 3.26 | 7 | p285 + p288 |
| Oxbow (featured) | Dark-toned middle | 152 | masculine | English | 0.5 | 0.4 | 0.0 | 4.48 | 3.25 | 4 | p273 |
| Satchel (featured) | Somewhere in between | 153 | between | Unknown | 0.3 | 0.4 | 0.4 | 4.30 | 3.26 | 4 | p343 |
| Calico | Airy middle register | 158 | feminine | Scottish | 0.7 | 0.5 | 0.5 | 4.42 | 3.24 | 5 | p262 |
| Sandstone | Rugged, warm middle | 162 | feminine | Irish | 0.5 | 1.0 | 0.4 | 4.44 | 3.31 | 7 | p313 |
| Compass (featured) | Clean middle line | 163 | feminine | American | 0.1 | 0.1 | 0.6 | 4.39 | 3.35 | 5 | p301 |
| Zigzag | Electric and gritty | 167 | feminine | American | 0.2 | 1.0 | 0.9 | 4.27 | 3.32 | 5 | p294 |
| Corduroy | Woolly, warm rasp | 172 | feminine | Scottish | 0.8 | 0.9 | 0.2 | 4.38 | 3.16 | 5 | p249 |
| Kayak | Bright, exact middle | 175 | feminine | Unknown | 0.2 | 0.2 | 0.7 | 4.38 | 3.32 | 5 | p341 |
| Atoll | Smooth and feathery | 176 | feminine | English | 0.6 | 0.1 | 0.4 | 4.35 | 3.33 | 7 | p229 |
| Russet | Warm, lightly frayed | 178 | feminine | English | 0.6 | 0.6 | 0.4 | 4.08 | 3.29 | 4 | p225 |
| Galleon (featured) | Warm middle weave | 178 | feminine | American | 0.5 | 0.6 | 0.4 | 4.40 | 3.40 | 5 | p308 |
| Mulberry | Mellow and cushioned | 179 | feminine | Scottish | 0.5 | 0.4 | 0.2 | 4.32 | 3.27 | 5 | p265 |
| Tamarack | Textured upper middle | 180 | feminine | English | 0.5 | 0.8 | 0.5 | 4.44 | 3.27 | 5 | p231 |
| Kestrel (featured) | Sharp, sparkling grain | 180 | feminine | Scottish | 0.1 | 0.7 | 0.9 | 4.42 | 3.36 | 4 | p234 |
| Umbrella | Rounded and even | 182 | feminine | American | 0.5 | 0.1 | 0.4 | 4.32 | 3.27 | 4 | p306 |
| Pavilion | Open and smooth | 183 | feminine | American | 0.4 | 0.2 | 0.6 | 4.22 | 3.32 | 7 | p333 |
| Flannel **(Soft woman)** | Soft evening tone | 184 | feminine | English | 0.8 | 0.4 | 0.2 | 4.41 | 3.29 | 5 | p269 |
| Cosmos | Warm and whispery | 185 | feminine | American | 0.9 | 0.4 | 0.3 | 4.33 | 3.25 | 7 | p330 |
| Hammock | Soft, smooth, sheltered | 185 | feminine | Unknown | 0.6 | 0.1 | 0.2 | 4.17 | 3.32 | 5 | p280 |
| Windmill | Bright and husky | 186 | feminine | English | 0.8 | 0.8 | 0.7 | 4.31 | 3.38 | 5 | p239 |
| Mandolin | Vivid and focused | 186 | feminine | Unknown | 0.4 | 0.6 | 0.7 | 4.37 | 3.32 | 5 | p361 |
| Schooner | Simply clear | 186 | feminine | English | 0.2 | 0.3 | 0.5 | 4.17 | 3.30 | 7 | p267 |
| Glacier | Bright polished surface | 186 | feminine | South African | 0.2 | 0.0 | 0.7 | 4.40 | 3.33 | 8 | p314 |
| Finch | Sunlit and smooth | 187 | feminine | American | 0.3 | 0.3 | 0.8 | 4.36 | 3.37 | 7 | p299 |
| Dolphin | Crisp and polished | 187 | feminine | Irish | 0.2 | 0.0 | 0.6 | 4.38 | 3.32 | 8 | p288 |
| Apricot | Light, smooth lift | 187 | feminine | American | 0.5 | 0.3 | 0.5 | 4.39 | 3.38 | 12 | p297 |
| Hickory | Warm high rasp | 188 | feminine | English | 0.5 | 0.8 | 0.4 | 4.25 | 3.37 | 5 | p230 |
| Agate | Bright and solid | 190 | feminine | English | 0.1 | 0.3 | 0.6 | 4.37 | 3.32 | 9 | p282 |
| Bracken | Husky, gentle, high | 191 | feminine | Irish | 0.6 | 0.7 | 0.4 | 4.23 | 3.26 | 4 | p266 |
| October | High but hushed | 192 | feminine | English | 0.7 | 0.5 | 0.2 | 4.29 | 3.31 | 11 | p228 |
| Meadow | Soft as steam | 194 | feminine | Scottish | 0.8 | 0.1 | 0.4 | 4.29 | 3.34 | 9 | p264 |
| Quartz | Clear and fizzy | 194 | feminine | Northern Irish | 0.1 | 0.5 | 0.6 | 4.33 | 3.34 | 5 | p293 |
| Clarinet | Fresh, smooth, high | 194 | feminine | American | 0.4 | 0.1 | 0.6 | 4.37 | 3.35 | 8 | p318 |
| Pewter | Warm, high, clear | 197 | feminine | English | 0.3 | 0.4 | 0.3 | 4.21 | 3.30 | 9 | p257 |
| Trellis | Bright, lightly frosted | 197 | feminine | New Zealand | 0.5 | 0.6 | 0.7 | 4.32 | 3.35 | 5 | p335 |
| Dovetail | Perfectly clear | 197 | feminine | Canadian | 0.0 | 0.0 | 0.6 | 4.24 | 3.41 | 7 | p312 |
| Poplar | Gentle high drift | 199 | feminine | Northern Irish | 0.6 | 0.3 | 0.4 | 4.30 | 3.27 | 11 | p238 |
| Lantern (featured) | Bright and weightless | 199 | feminine | South African | 0.5 | 0.5 | 0.8 | 4.37 | 3.34 | 7 | p336 |
| Lullaby (featured) | Warm and cloudlike | 200 | feminine | English | 0.7 | 0.2 | 0.1 | 4.34 | 3.26 | 4 | p244 |
| Nebula | High, husky breeze | 201 | feminine | English | 0.9 | 0.6 | 0.6 | 4.23 | 3.35 | 7 | p277 |
| Papaya **(Woman)** | High and seamless | 201 | feminine | English | 0.4 | 0.0 | 0.5 | 4.37 | 3.37 | 4 | p233 |
| Lattice | Neat, bright, high | 202 | feminine | American | 0.3 | 0.2 | 0.8 | 4.35 | 3.31 | 5 | p339 |
| Driftwood | Nearly a whisper | 203 | feminine | American | 1.0 | 0.6 | 0.2 | 4.12 | 3.30 | 9 | p329 |
| Pelican | High with crackle | 204 | feminine | English | 0.5 | 0.8 | 0.6 | 4.33 | 3.33 | 5 | p250 |
| Bonfire **(Husky woman)** | Airy and tousled | 206 | feminine | Irish | 1.0 | 0.9 | 0.5 | 4.44 | 3.34 | 4 | p283 |
| Barley | Warm, floating, high | 212 | feminine | Canadian | 0.7 | 0.4 | 0.3 | 4.37 | 3.30 | 4 | p303 |
| Jubilee | Brilliant and direct | 214 | feminine | Indian | 0.3 | 0.4 | 0.9 | 4.16 | 3.28 | 7 | p248 |
| Yarrow | Bright, airy lift | 215 | feminine | Unknown | 0.8 | 0.6 | 0.7 | 4.29 | 3.29 | 5 | p351 |
| Mica | Full daylight | 216 | feminine | South African | 0.2 | 0.4 | 1.0 | 4.45 | 3.33 | 11 | p323 |
| Prairie | Feathered and frayed | 221 | feminine | English | 0.8 | 0.6 | 0.6 | 4.36 | 3.29 | 5 | p276 |
| Kindling | Bright, breathy rasp | 226 | feminine | English | 0.8 | 1.0 | 0.8 | 4.33 | 3.26 | 5 | p240 |
| Zither | Fizz and shine | 226 | feminine | American | 0.7 | 0.9 | 1.0 | 4.20 | 3.34 | 5 | p305 |
| Fiddle | High-voltage edge | 232 | feminine | English | 0.2 | 1.0 | 1.0 | 4.23 | 3.24 | 7 | p236 |
| Topaz | Thin bright line | 233 | feminine | Northern Irish | 0.0 | 0.3 | 0.9 | 4.34 | 3.22 | 12 | p261 |
| Solstice **(Bright woman)** | Sparkling and smooth | 240 | feminine | Canadian | 0.4 | 0.2 | 0.8 | 4.39 | 3.38 | 5 | p307 |
| Hopscotch (featured) | Sparks up high | 244 | feminine | American | 0.6 | 0.9 | 0.9 | 4.31 | 3.23 | 4 | p310 |
| Banjo | Dazzling top note | 247 | feminine | Canadian | 0.1 | 0.9 | 1.0 | 4.34 | 3.32 | 8 | p317 |
| Chime | High, clean ring | 252 | feminine | Mixed | 0.3 | 0.2 | 0.9 | 4.41 | 3.26 | 7 | p282 + p307 |
| Skylark (featured) | Bright, far up | 260 | feminine | Mixed | 0.3 | 0.5 | 1.0 | 4.42 | 3.21 | 5 | p336 + p261 |
| Piccolo | Highest of all | 268 | feminine | Mixed | 0.5 | 0.5 | 1.0 | 4.40 | 3.19 | 8 | p288 + p310 |
