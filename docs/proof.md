# What the assembled app does on this Mac

Measured on 23 December 2026, 02:40 to 05:45, and the four rows from "At rest" on until 08:00, on the M5 (10 cores, 32 GB, macOS 27.3) with the real voice engine. **Nobody has listened**: every
statement about quality is an automatic score. The microphone was a recording, and the headphones got digital silence. Other
programs ran all the time, so the load average stands beside every number. No other voice network ran, except where it says so.

## Claims and numbers

| Claim | Number | Load average |
|---|---|---|
| **The way through the app costs no quality** ("Best", 8 recordings x 6 voices, microphone to headphones) | mos 4.38, the engine alone 4.37 (+0.02 ± 0.02); similarity 0.68, alone 0.70; words changed 10.2 %, alone 11.0 % (-0.8 ± 1.1) | 2 to 5 |
| As good as the version the user approved, same 12 files | mos +0.11 ± 0.04, similarity 0.00 ± 0.01, words -1.4 ± 2.5 points | |
| No block missing in these runs | 0 in 10 x 71 s at "Best", 8 in 8 x 71 s at "Balanced" (all while a scorer ran beside it), 0 in 8 x 71 s at "Fastest" | 2 to 6 |
| Delay from the microphone to the headphones, heard in the recordings | "Best" 245 ms, "Balanced" 223 ms, "Fastest" 194 ms. The app says about 20 ms more, because it counts the devices. The last two were measured with 10 ms less spare time than the app now takes | |
| **First of the six voices after the line has been read** | **2.0 to 3.6 s** after the app has noticed the end, which takes 1.1 s of silence; so 3.1 to 4.7 s after the last word | 3 to 6 |
| The same on a new computer (empty cache), two recordings | 2.0 and 3.1 s after the end was noticed, all six after 11.6 and 18.2 s | 10 and 21 |
| Beside eight busy threads / in the worst other run, both with an earlier version of the fix | 4.0 s and 6.7 s after the end was noticed: **over 5 s** | 12 and 6 |
| All six voices | 12.5 to 21 s after the end was noticed | 3 to 6 |
| **Twenty minutes live**, 109 changes of voice in mid-sentence, 36 times muted, 22 times "Speak as me", 27 characters, 20 file conversions beside it for 5 minutes, 8 busy threads for another 5 | **7 of 15,000 blocks missing, no gap** of 10 ms or more in 533 s of loud speech, no step of extra delay needed | 2 to 9 |
| The same for 3 minutes with a new start-up test | 19 blocks missing, 15 of them beside eight busy threads, then one step of 20 ms; no gap | 1 to 5 |
| Muted means digital silence for others | loudest sample 0.000000 in 36 times | |
| The real voice comes through only with "Speak as me" | correlation with the microphone 0.94 then (middle of 14 places), otherwise 0.14 (332 places). The highest, 0.51, comes from equal pitch: its place in time wanders, a real voice would stay at the delay of 244 ms | |
| Memory of the core in these 20 minutes | 665 MB, up to 4.1 GB while natural files are converted, 870 MB a minute later and to the end | |
| Processor, voice on | 50 % of one core while somebody speaks. In silence the same few instructions take 8 % on a busy Mac and 32 % on a quiet one, which runs slower to save power. The measuring program is part of it | 2 to 5 |
| **Start to the first picture** (the packed app, hidden) | 0.15 s; 0.36 s on a computer that has never seen it. The first picture is the empty room, not yet the voices. Until the last review every start but the first took 1.3 s: the measuring script had removed what the start before had left behind | 2 to 4 |
| **At rest, started hidden** (the program with its window, not packed) | 124 MB, 0.01 s of processor time in 30 s; 147 MB after the start-up test of a new computer. Before 23 December, 07:00: 709 and 894 MB, nearly all of it the engine that waits for "Start" | 3 to 6 |
| Three minutes after the window was hidden, voice off (the core alone) | 134 MB instead of 716 MB. An engine is freed within 10 ms | 2 to 5 |
| Start to the first sound, when an engine has to be built for it | 1.16 to 1.25 s (4 times), otherwise 0.27 s. The window has an engine 0.9 s after it is shown again | 2 |
| "Measure again" | 13 s, with new numbers: 61, 62 and 44 % of the time | 2 |
| Size | 636 MB: 409 for files, 212 for live, 22 for the program, 21 for the library | |
| The new app | `out/next/Voice Changer.app` of 06:27: all 24 checks of `check.sh` and `--self-test` passed. Two networks and the library have changed since, so it has to be made again: `check.sh` refuses it now | |

Scores of all three qualities, 48 files each, differences to the engine alone at "Best", file by file:

| | mos | ovrl | similarity | words changed, % | lowest mos |
|---|---|---|---|---|---|
| Engine alone | 4.37 | 3.29 | 0.70 | 11.0 | 4.02 |
| Clean-up, then the engine | 4.38 (+0.01 ± 0.01) | 3.32 (+0.02 ± 0.01) | 0.70 (0.00) | 12.3 (+1.3 ± 0.8) | 4.08 |
| **Whole app, Best** | 4.38 (+0.02 ± 0.02) | 3.32 (+0.03 ± 0.02) | 0.68 (-0.02 ± 0.01) | 10.2 (-0.8 ± 1.1) | 4.10 |
| Whole app, Balanced | 4.40 (+0.03 ± 0.02) | 3.30 (+0.01 ± 0.02) | 0.68 (-0.02 ± 0.01) | 12.1 (+1.0 ± 1.1) | 4.15 |
| Whole app, Fastest | 4.29 (-0.08 ± 0.02) | 3.23 (-0.06 ± 0.02) | 0.68 (-0.02 ± 0.01) | 14.3 (+3.2 ± 1.1) | 3.88 |

So no stage had to be repaired. The one loss, 0.02 of similarity, came from the limit on the pitch (below), and these rows were measured with it. The two hard
recordings, Deepak and Glenn, score 3.72 on average through the app and fail as they always did.

Recordings: Antoni, Andrea, Blake, Butter, Darius, Erick, Midlands, english_with_german_accent. Voices: Granite, Tundra, Mulberry, Prairie, Solstice, Tempo.
Andrea and Erick have no transcript and are left out of the words.

## What was wrong, and is not any more

| Fault | Before | Now |
|---|---|---|
| **Too little spare time after the start-up test.** It measured a quiet computer and added 5 ms. Beside other programs the processor runs slower, and a block takes 44 to 58 ms instead of 34 | 85 of 183 blocks late beside *two* busy threads, 156 beside four; 24 missing in the first two seconds of a run at load 6 | 60 instead of 40 ms: 0 beside two and four, 88 beside eight, until the first step. 20 ms more delay at "Best", 10 at the others |
| **The start-up test could choose four threads per network** instead of one on the matrix unit, for one or two milliseconds | 125 % of a core instead of 50; beside four busy threads 152 of 183 blocks late instead of 7 | more threads must be 30 % faster |
| **Quitting during the start-up test could crash** at the very end, and the next start would have reported it | 1 of 6 quits in the sixth second | 0 of 6: the program ends without the libraries' own cleaning up |
| **The first voice came late** | 8.3 s after the end was noticed, all six 36.5 s; 47.8 s on a new computer, because the start-up test ran at the same time | the engine opens while the line is read, both its threads always have work, and nothing else computes meanwhile |
| **Deep speakers got high voices too low.** The automatic pitch stopped at 14 semitones | Solstice at 163 instead of 240 Hz for a man of 77 Hz; similarity 0.46 to 0.52 | up to 24 semitones: 0.58 to 0.65, naturalness unchanged (+0.01 ± 0.02, 24 files) |

Found by the last review, on 23 December, and fixed with a test for each: `crates/vc-core/tests/attack_last.rs`, `start.rs`, and in `crates/app` `instance.rs`,
`words.rs`, `first.rs` and `places.rs`.

| Fault | Now |
|---|---|
| Three seconds after every start the start-up test reported news without any: the extra delay that the voice needed last time was forgotten, and the engine built again | the same answer changes nothing |
| "Use a lighter quality" chose "Fastest", which is heavier than "Best" on this Mac (62 instead of 44 % of the time) | offered only if there is a lighter one |
| Every start waited a second for the one before; several starts at the same moment could all take over | a lock decides: 0.15 s, and one of five stays |
| A deleted take stayed on the disk until the next start, and `speaker.wav` for good | both are gone when the app closes |
| "Delete everything" could leave the takes if a conversion was just writing, and left the login item | nothing is left |
| A program that ended in the first moments of a recording left an empty folder, reported at every start | removed |
| "Your real voice was not sent", "Others hear silence" and "Others hear nothing" were shown also while somebody spoke as themselves or a sound was playing | true in every case |
| Reasons showed paths and checksums | plain words; the details are in the log |

The original voice was searched for in the output of the real engine by whitened correlation: 60 s live with a change every second or so, two natural files and six voices of the first run. Nothing was
found; a copy at -30 dB would have been found live, and one at -20 dB in every file. With "Speak as me" the peak is up to ten times as high.

Three tests depended on the speed of the computer (`conversions_take_turns`, `many_voices_at_once`, `record_then_hear_it_in_another_voice`) and no longer do.

## Quiet while nobody speaks

Night of 23 December 2026, M5, "Best". Until then the engine made voice-like sounds of everything it heard in a pause, as loud as the voice, and "Remove noise" only shortened them.
Now `vc_dsp::guard` lets an answer pass only where somebody spoke, whatever the setting says. **Nobody has listened to it, and nobody has typed beside a real microphone.**

The whole graph ran with the real networks, as fast as it could, so no block was late. The first row and one like the second were also played to the whole core in real time (load average 2 to 4, no block missing), with 6 bursts and none.
The noises are synthetic (two kinds of keys, mouse clicks, breath, sniffing, knocks, a creaking chair, rustling, a fan, coughs, lips), or breaths and mouth noises cut from the pauses of 34 recordings (0.13 s each on average), or the sounds
of macOS. Six seconds of each kind, 78 s in every row, with speech of Antoni or Blake in between. "Audible" is above -50 dBFS; speech is at -12.

| "Remove noise" | Loudest noise against loud speech | Bursts in 78 s | Audible, % of the time |
|---|---|---|---|
| Off | -2 dB | 62, **now 8** | 82, **now 6** |
| Off | -14 dB | 31, **now 3** | 88, **now 2** |
| Off | -26 dB | 23, **now 0** | 95, **now 0** |
| Pauses | -2, -14 dB | 46 and 46, **now 8 and 3** | 53 and 52, **now 6 and 2** |
| Normal | -2, -14 dB | 50 and 49, **now 6 and 1** | 45 and 36, **now 4 and 0.3** |
| Strong | -2, -14 dB | 49 and 42, **now 8 and 1** | 41 and 26, **now 4 and 0.3** |

- **What still comes through**, as strange as before: breath or a sniff as loud as speech, for it cannot be told from a whisper; a chair that creaks loudly; a hard knock on something that rings; tones like the system's own sounds; and with "Normal" and "Strong" a fan
  as loud as speech, for one or two seconds after it starts. Keys, clicks, rustling, coughs, lips and the recorded breaths: nothing in any of the ten runs.
  In 784 s of other noises of the same kinds, half of them beside a fan, a hiss or a hum, the guard was open for 2 % of the time with "Off" and for 0.7 % with "Normal". The thresholds were set with such synthetic noises, so a real room may differ.
- **Typing.** A minute of it, 8 dB below speech, "Off": audible for 94 % of the time, now 3 % in 7 bursts. Between two sentences, 0.3 s away from the words: 54 to 73 %, now 2 to 11 %. Under the words it is converted as before; they lose under 1 %.
- **Speech.** 8 recordings x 4 voices (Granite, Tempo, Prairie, Solstice), differences to the same graph without the guard, file by file:

  | "Remove noise" | mos | mos with the same inaudible room (-72 dBFS) in both | ovrl | similarity | words changed, % |
  |---|---|---|---|---|---|
  | Off | 4.32 (-0.04 ± 0.01) | -0.02 ± 0.01 | 3.35 (+0.03 ± 0.01) | 0.66 (0.00) | 13.7 (+0.1 ± 0.6) |
  | Normal | 4.39 (-0.01 ± 0.01) | 0.00 ± 0.01 | 3.36 (+0.02 ± 0.01) | 0.66 (0.00) | 14.7 (+0.5 ± 0.3) |

  The scorer dislikes digital silence between sentences. With "Off" half of the loss is only that. A hard cut instead of the fade cost twice as much.
- **Single words** from eight voices of macOS ("yes", "mh", "six", "shoes", "fish", "strength"..., 168 in all) lose 1 % of their sound at "Best" and 4 % at "Fastest", and none is lost. Laughter, humming and singing, all synthetic: 0 to 3 %. What comes before the first pitch is known 0.15 s ahead
  at "Best" and 0.07 s at "Fastest"; a longer first consonant loses its beginning.
- **Whispering** is heard, but begins late: 0.1 to 0.2 s of the first words are lost, because only a third of a second of it is more than a breath. Whispered sentences lose 5 % with "Off" and 7 % with "Normal" (six recordings turned into whispers),
  single whispered words a third. The whispering voice of macOS is mostly lost with "Normal": the noise removal takes it for noise before anything else can hear it.
- **After Start and after a pause it behaves the same.** Noise in the first 5 s after Start, and after a minute of quiet: 0 % audible, before 79 and 93 %. The first words after them lose 0 and 1 of 272 loud frames. They used to come 4 to 5 dB too loud, because the
  automatic loudness followed the babble; now they are within 0.5 dB, and within 2 dB after a minute of typing.
- It costs 11 µs per 10 ms and no delay. "Speak as me", the soundboard and natural files do not pass through it; files "like my live voice" do.

### Attacked, 24 December

By somebody else, with other sounds and the real networks, at "Best" and "Off" unless it says so. "Lost" is the share of loud 10 ms pieces of speech for which the guard was shut. **Nobody has listened to this either.**

| Speech | Lost, % |
|---|---|
| Ten recordings, 12 s each | 1.2, at "Fastest" 1.8. The worst, Deepak, 10: soft noise without a pitch between his words |
| The microphone 20 / 35 / 45 dB too quiet | 1.0 / 1.4 / 8.6. With "Normal", 35 dB too quiet: 8.7, where the noise removal took the softest consonants before |
| 30 dB too loud and clipped | 0.9 |
| Under typing 12 and 4 dB below speech, and 2 dB above | 0.8, 1.4, 2.8 |
| Under music 15, 8 and 2 dB below | 0.5, 0, 0 |
| Under a fan 15 and 6 dB below | 1.3, 2.3 |
| Voices made lower and higher: speed x 0.55, 0.7, 1.5, 1.9 | 5.3, 2.3, 0.7, 0.2 |
| "No!", "Yep.", "Go go go!", "Hey!", "Ha ha ha ha!" and others, said fast by four voices of macOS | 2.2: only "Shh" is lost. At "Fastest" 3.0 |
| Exact zeros between the words, as a noise remover before the app gives them | 1.7, fast words 2.1 |
| After 3 minutes of a quiet room, a minute of typing | 0, 0 |
| After 3 minutes of exact zeros, a minute beside a fan | the first 0.1 s |

- **Recorded noises.** 32 sounds that come with macOS (typewriters, a motorcycle, a dog, rain, a train, a shutter...), which had no part in setting the thresholds. 16 dB below speech: audible for 78 % of the time without the guard, **now 1 %**.
  4 dB below: 81 %, **now 16 %**; with "Normal" 58 %, now 4 %. What is left are typewriters, a motorcycle, a fire, bells, a bark and electronic tones as loud as speech. **Music opens the guard:** 32 to 98 % of the time when it is 15 dB below speech, nearly always when it is louder.
- **More and less delay while somebody speaks, another voice, "Speak as me" in the middle of a word, mute:** the guard shuts at the same moments as without them (two recordings). After an exchange of engines, or a start in the middle of a word, a consonant of up to 0.2 s
  that belongs to the word before the exchange is lost, because the new guard has not heard its vowel.
- **On the audio thread**, at the pace of a microphone with the real engine: no allocation, 0.12 ms for 10 ms with the guard and 0.11 without, 0.18 at most, no block missing in 13 s.

Found on the way, each with a test. All but the one for damaged files were seen to fail first:

| Fault | Now |
|---|---|
| Scrolling stopped at both ends: a swipe that came while the list still rolled was taken for its momentum. Fixed the day before; `every_device_comes_back_from_both_ends` moves by 0 pixels with the old code | every list in the app goes back at once, in both window sizes, with a trackpad, a wheel and a mouse that sends only pixels (`everything_scrolls_back_from_its_ends`) |
| A list that was pulled past its edge stayed there if the pointer left it, or the window, before the fingers were lifted (a mouse with a touch surface) | the end of a movement reaches the list it began on |
| Below "Yours" the cards jumped by 97 pixels when a heart began a new row | a list that is told its height does not scroll by itself |
| Back from the whole library, F, P and I meant the voice where the arrows had been there, which could not be seen | they mean the chosen voice |
| With damaged voice files the app offered all voices and not the best ones | the same page as ever |
| `game_mode.rs` failed when the tests ran with `nice` | it counts with that |

Settings written before there were best voices open without a complaint and with everything in them.

Every test of the workspace ran once: 740 passed and 1 failed, the last row above, which passes now. 10 are ignored as always: they need a graphics processor for computing or half an hour, or are only examples in the documentation.
Clippy has nothing to say. For Windows everything passes the type check; nothing ran there.

The packed app, built at 02:48: all 25 checks of `check.sh` and `--self-test` passed. Started twice without a window on an empty data folder, 45 and 10 s: no network connection in 110 looks, 121 and 131 MB, and it quit with 0 when it was asked to.
The whole core in real time with the synthetic noises 14 dB below Blake's speech, "Off": nothing heard in them, no block missing (load average 1 to 2).

## Not tested

- **Listening.** No person has heard any of this, and no real microphone, room or headset was used.
- The virtual microphone: our driver is not installed here, so what others hear was taken from the usual output instead.
- A quiet Mac, a full-screen game (see [games.md](games.md)), any other Mac, battery power, and all of Windows. The folder for the PC in `out`
  was made before these changes.
- The packed app was started hidden and only looked at from outside. Its window was not opened, and nobody spoke to it. That hiding a window reaches the core was tried
  with a small one outside of the screen; showing it again and minimising were not. What Windows gives back of the 1.3 GB that an engine takes there was not measured.
- The time to the first voice needs a computer that is not very busy. A line longer than 6.5 s takes longer: every second of speech costs about 0.3 s.
- After quitting within the first seconds of the very first start, the program may take up to 5 s to go.
- "Balanced" and "Fastest" in the 20 minutes, and longer than 20 minutes. Memory grew by 200 MB with the first conversions and then stayed; more conversions later were not tried.
- With the longer spare time only "Best" was scored again, for four speakers; the sound does not depend on it.

## Doing it again

`BURN` is any program that keeps the given number of threads busy. Record `uptime` and `pgrep -fl "prove|speak|convert_live"` before.

```sh
cargo build --release -p voice-changer --example prove --example stages
export PROVE=$PWD/target/release/examples/prove MallocLargeCache=0 ORT_DISABLE_TELEMETRY=1; cd tools/ml
.venv/bin/python proof/scores.py run OUT best Antoni Butter       # 71 s for each recording; then: cut OUT, score.py OUT --json X, diff A.json X
.venv/bin/python proof/first.py LINE.wav OUT                      # the first run
.venv/bin/python proof/soak.py run OUT 20                         # then: read OUT 20
.venv/bin/python proof/noises.py make OUT -14 off Blake; $PROVE OUT/script.txt OUT; .venv/bin/python proof/noises.py read OUT
proof/app.sh "../../out/next/Voice Changer.app" SCRATCH           # start, memory and processor of the packed app
```

`examples/prove.rs` plays any script of commands to the whole core. An empty `VC_CACHE` folder is a computer that has not been measured. The scorer takes digital silence for a trait of a voice,
so `cut` adds a noise of one step, as the other sets have.

## A quiet Mac, on battery

23 December 2026, 08:33 to 08:45, the same M5 on battery (96 to 98 %), nothing else working (load average 1.6 to 3.3, counting this test). "Best", whole core in the test tool, one run each.

| Low Power Mode | Start-up test | Load | Blocks missing | Delay | First sound |
|---|---|---|---|---|---|
| off | not yet | 41 % | 0 in 20 s | 284 ms | 1.2 s |
| off | done on mains power | 42 % | 0 in 20 s | 264 ms | 1.1 s |
| on | not yet | 72 % | 0 in 20 s | 285 ms | 2.0 s |
| on | done in Low Power Mode | 73 % | 0 in 18 s | 296 ms | not noted |
| on | **done on mains power** | 75 % | **27 in the first 12 s**, then the run was stopped | 265, then 285 ms | not noted |

- **What was wrong:** a Mac that was measured on mains power has 60 ms to spare, and a block takes about 60 ms in Low Power Mode. So the voice stuttered after somebody
  switched it on, until the app added delay. A Mac measured in Low Power Mode kept 30 ms more delay than it needs once the mode is off.
- **Since then** the app asks the system once a second whether it saves power (`Fact::SavesPower`; Battery Saver on Windows). While it does, the engine has one step more, 20 ms at "Best",
  and the automatic start-up test waits. Tested with simulated engines (`a_computer_that_saves_power` in `crates/vc-core/tests/start.rs`), **not yet with the real one in Low Power Mode**.
