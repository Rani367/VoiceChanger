# The voice engines, joined

What runs where, how fast, how good, and how to test it on another computer. The reasons are in [DECISION.md](DECISION.md), [speed.md](speed.md),
[rvc.md](rvc.md) and [chatterbox.md](chatterbox.md).

**Nobody has listened to the output of this version.** Every statement about quality is an automatic score. On Windows it ran only on GitHub's machines and with random numbers for weights: the timings in [pc-timings.md](pc-timings.md), and `crates/vc-voice/tests/graphics.rs` (below).

## In one look

`vc_voice::NeuralStudio` implements `Studio`. It is all that `vc-core` needs.

| Job | Engine | Files |
|---|---|---|
| Live voice | RVC v2, computed without repeating work | `models/app/rvc`, 212 MB for every kind of computer |
| Files, cloning | Chatterbox S3Gen, 2 steps | `models/app/files`, 409 MB |
| Files that sound like the live voice (`file_as_live`) | the live engine with its longest look ahead | same as live |

| Quality | Size | New audio + lookahead | Delay on an M5, computation included |
|---|---|---|---|
| Fastest | `4_3` | 40 + 30 ms | 116 ms |
| Balanced | `4_6` | 40 + 60 ms | 146 ms |
| **Best**: the setting the user approved | `8_6` | 80 + 60 ms | 196 ms |
| for slower computers | `12_6` | 120 + 60 ms | |

The delay is `10 (B + R + wait) + 6` ms: collecting a block, looking ahead, and the time kept free for computing. `LiveEngine::latency` tells it, less one call of 10 ms. Audio devices come on top.

### "Best" and the approved recordings

The user approved `out/rvc-stream`, the 146 ms setting. "Best" is that setting with the same voices, computed by the cheaper networks of [speed.md](speed.md) from smaller files.
Its scores are the same or better ([below](#scores)). The first networks are still there: `tools/ml/app/assemble.py --approved` adds them (900 MB), and "Best" then uses them on every computer that keeps up. They are not installed by default.

## How the live engine meets its caller

- `process` takes and gives 10 ms and never waits. Two threads compute: *listen* (decimate, pitch, content) and *speak* (latent, decoder, gate).
- A block that is not ready in time becomes silence and counts in `misses()`. When it comes late, only the part that is still due is played, so the delay never changes.
- `load()` is computing time over block length. The time spent in `process` says nothing any more. Pauses do not lower it, and it is at least 1 when blocks had to be dropped, as under overload or behind a device that hangs.
- What goes in is made safe first: samples that are no numbers become 0, samples beyond ±1 are cut, the pitch shift stays within four octaves. A voice or a blend with broken numbers is refused. Before this, one broken number from
  outside stayed in the networks' memory and came out as noise at full volume until the next reset.
- The same input after `reset` gives the same output, bit by bit. The noise starts again too.
- After half a second of noise at full volume the voice is 6 dB softer for about two seconds, because the input normalisation remembers four seconds. A knock of 0.1 s costs one second.
- After 0.5 s below -60 dBFS the engine stands still and costs nothing.
- **Silent unless somebody speaks.** The networks make voice-like sounds of every key press and breath. `vc_dsp::guard` hears what the engine hears, and the graph lets only the answer to speech pass. When a sound is due, 190 ms more
  have been heard already at "Best" and 110 ms at "Fastest", so this adds no delay. Speech is known by the pitch network, whose certainty `LiveEngine::pitched` tells, and the small listener that the clean-up has anyway;
  whispering by the listener alone. Files "like my live voice" pass through it too (`RvcLive::convert_all`). `Options::guard` turns it off for comparisons. [Numbers](../proof.md#quiet-while-nobody-speaks).
- `Studio::know_speaker` takes 3 to 5 s of the user's own speech. `warm_up` lets a new engine hear it, then every new stream starts from there. Set voice and pitch **before** `warm_up`, because the caches depend on the pitch.
- `change_voice` gives a running engine another voice: the block that is being filled is the first one that speaks with it. It says after how many samples that is heard,
  and touches neither memory nor locks. `None` means that the caller has to exchange engines.
- An engine that is getting ready computes at the priority of any other program. Its threads are raised with the first call of `process`, so loading one never makes another one stutter.
- `live_larger` adds delay step by step: 20, 50 and 90 ms more time, then larger blocks, at last two blocks at once. The steps that only add time need no other engine:
  `change_step` does them while sound flows, with one silence of the difference, or a jump back.
- When to take a step is decided in `crates/vc-core/src/app/strain.rs`; the rule stands there in one comment. The step is remembered for the next start.
- The whole way with this engine, without a microphone or a sound: `cargo run --release -p voice-changer --example speak -- IN.wav OUT.wav --voice Serenade --then Solstice --wait 7`
  prints the first sound, every change of voice, and the blocks that were missed.

## The start-up test

`Studio::tune` runs the real engine in the background and keeps the answer in `tuning.json` in the cache folder, for this processor, system version, devices, library and models.

`vc-core` runs it when nothing else goes on: after the first engine is ready, never while the microphone is open, and it ends within a few hundredths of a second when somebody presses Start.
Until then `Rvc::guess` allows 80 ms of computing per block. Beside a game editor and other programs (load average 6, M5) `8_6` took 54 / 67 / 75 ms (p50 / p95 / p99) from hand-over to result, `4_6` 38 / 62 / 72 ms.

An app that started without a window has no engine, and is tested three minutes after its start, when the other programs that start with the
computer are done. The test drops all its engines.
"Measure again" in the settings runs it at any time, whatever the stored answer says, as soon as nobody speaks (`Studio::tune_again`). The new answer replaces the old one, also
if it is a heavier one. The old one stays if the test is stopped, fails, or was disturbed by other programs and found nothing lighter; the settings say which.

1. **Right?** Each set of networks converts 2 s of stored speech. The sound must be near the stored one: 25 dB for 32 bits, 15 dB for 8 bits and for graphics processors. Reached here: 56 dB and more, 29 dB, 38 dB.
2. **Fast?** The fastest right one, where networks with more threads must be 30 % faster to count as such, runs for 3 s at the pace of a microphone. A tight loop would lie.
3. **Graphics processor**, only without a matrix unit and if the processor would be busy for more than half of the time. It must be right, and need less than 0.8 of the processor's share.
4. Every quality gets the first of its sizes that needs at most 90 % of its block. `wait` is 1.4 times what an undisturbed block takes, and 5 ms: beside two busy programs a block of
   `8_6` takes 44 instead of 34 ms, and with the 40 ms that were kept free before 23 December every second one was missing ([proof.md](../proof.md)). Older answers in `tuning.json` get the new `wait` without another test.

What can go wrong, and what happens. All but the third row are tested, with a simulated computer or a planted note; no real device failed here:

| Fault | Answer |
|---|---|
| Wrong sound, an error, a crash of the thread, no answer within 2 minutes (15 with a compilation) | the device is not used |
| The program goes down with the driver | a note written before the attempt is found at the next start; the second time, that device is not tried again (the first may have been a user who quit while it compiled) |
| Error, broken numbers or full-scale noise while somebody speaks | silence, the engine panics, the caller builds a new one, and it runs on the processor |
| No answer while somebody speaks | silence, misses, a load of at least 1; dropping the engine waits 5 s, leaves the thread behind, and the next engine runs on the processor |
| Nothing fits | the lightest size with two blocks at once; its load above 1 tells the app to say so |
| Other programs disturb the test | the undisturbed blocks count, an answer above 90 % does not count at all, and the test runs again at up to 6 later starts |
| Another program computes all the time, so that every block is slower | an answer that is not what a quality asks for, or a load of 60 % and more, is tested again in the same way; the lightest answer stays |

The two networks of the file engine that run on the graphics processor are compared with the processor's answer once (`Runtime::trust`) and are not used if they differ.

## Which files a computer uses

All in `models/app/rvc`, with one `weights.bin` (191 MB). `B_R` is a size.

| Computer | Content, latent | Decoder | State |
|---|---|---|---|
| Mac with M4 or newer | `content_B_R`, `latent_B_R` | `decoder_B_R_sme` | measured on an M5 |
| Mac M1 to M3 | `voice_B_R` on the graphics processor | same graph | runs on the M5's; no such Mac was tried |
| PC with a DirectX 12 card | `voice_B_R` through DirectML | same graph | right on Microsoft's software adapter; no card was tried |
| Other PCs | `content_B_R_q8`, `latent_B_R_q8` or the plain ones | `decoder_B_R` | timed on two servers, networks only |

**Why so small.** The speed lab's files are 1.5 GB, because each kind had its own weights. `tools/ml/app/shrink.py` stores every matrix once with 8 bits and one scale per 32 numbers, the rest with 16 bits, and lets ONNX Runtime
restore them while loading. The arithmetic stays 32-bit where it was. The graph for graphics processors now uses convolutions of width 1 for products: its first compilation fell from 70 to 190 s to about 25 s.

## Model folder

```text
models/app/manifest.json     every file: size, SHA-256, and per folder the parts with source and licence
models/app/rvc/              graphs, weights.bin, speakers48.npy, quiet.npz (caches at the start), check.npz (self-test)
models/app/files/            as crates/vc-voice/src/chatterbox/engine.json lists it
models/app/rvc-approved/     only with --approved
```

`tools/ml/.venv/bin/python tools/ml/app/assemble.py` makes it from `models/onnx`, together with `crates/vc-voice/src/rvc/engine.json`; build the program afterwards. The program checks sizes and checksums against its built-in lists, once per file.
`packaging/` still copies from `models/onnx` and must be pointed to `models/app`.
An `engine.json` inside a model folder replaces the built-in one, for work on the models.

## Scores

`score.py`, all streams made by the Rust engine from the shipped files. 6 sources (Butter, Antoni, Andrea, Blake, Darius, english_with_german_accent) x p227, p311, p276, p300, p237, p265 = 36 files for the first two rows, without the last two voices = 24 files for
the others. The engine had heard the last 4 s of each source before. In brackets: mean difference to the approved engine, file by file, and its standard error. wer without Andrea, whose transcript is empty.

| Live engine | mos | ovrl | similarity | wer | lowest mos |
|---|---|---|---|---|---|
| Approved networks, 146 ms | 4.33 | 3.29 | 0.68 | 10.3 | 4.05 |
| **Best** (`8_6`) | 4.37 (+0.04 ± 0.02) | 3.32 (+0.04 ± 0.02) | 0.68 (0.00) | 12.0 (+1.7 ± 1.4) | 4.08 |
| same, 8-bit products (`eight`) | 4.35 (+0.04 ± 0.03) | 3.33 (+0.03 ± 0.02) | 0.63 (0.00) | 13.0 (+1.7 ± 1.6) | 4.11 |
| same, graphics processor, f16 | 4.35 (+0.05 ± 0.03) | 3.33 (+0.02 ± 0.02) | 0.64 (0.00) | 12.4 (+1.2 ± 1.7) | 4.12 |
| Balanced (`4_6`) | 4.35 (+0.04 ± 0.03) | 3.33 (+0.02 ± 0.02) | 0.64 (0.00) | 14.9 (+3.7 ± 1.7) | 4.03 |
| Fastest (`4_3`) | 4.19 (-0.12 ± 0.03) | 3.22 (-0.09 ± 0.03) | 0.64 (0.00) | 15.0 (+3.8 ± 1.9) | 3.79 |

- **Best is as good as the approved engine** in every score. Its wer is higher by about one standard error, which is no proof either way. Balanced and Fastest probably change a few more words; Fastest also sounds a little less natural to the scorer.
- The compute kinds do not differ: 8 bits and the graphics processor are within 0.01 mos of the 32-bit ones.
- **Noise.** Pink noise 15 dB below the speech, cleaned by `vc-dsp` first, 6 sources x 2 voices: mos 4.19 against 4.16 for the approved engine (+0.03 ± 0.04), ovrl 3.35 against 3.38, wer 33.6 against 27.6 (+6.0 ± 5.5). The loss of 0.10 mos in uncleaned noise ([speed.md](speed.md)) does not show behind the clean-up.
- **Parity.** With the unrounded files the Rust engine repeats the three recorded streams of the speed lab within 2.1e-5 and the approved one within 8.3e-6.

The whole way, recording to clean-up to engine (Antoni, Blake, Erick, english_with_german_accent x p237, p276; wer without Erick, whose transcript is empty too):

| | mos | lowest | ovrl | similarity | wer |
|---|---|---|---|---|---|
| Live, Best | 4.33 | 4.14 | 3.25 | 0.70 | 11.3 |
| Live engine on a file (`file_as_live`) | 4.40 | 4.20 | 3.31 | 0.68 | 16.9 |
| File engine | 4.54 | 4.37 | 3.31 | 0.73 | 18.4 |

### All 103 voices, live

Best, sources Antoni and Blake, 206 files. mos 4.31 on average; one voice in twenty is below 4.09, one in ten above 4.44; lowest single file 3.86. Similarity 0.68 (0.55 to 0.82).

- **Hidden: Linen (p253).** Mean mos 3.92, the only voice below the bar of 4.0 that [voices.md](../voices.md) sets. No file of any voice is below its second bar, 3.79.
- **Watch: Russet (p225)**, mos 4.02 and wer 44 % on Blake.
- **Least like their speaker:** Trellis (p335) 0.55, Barley (p303), Kayak (p341), Orchard (p260) and Zigzag (p294) 0.56 to 0.57. They are natural voices, only not close to their recordings; nobody will notice.
- Words: Antoni loses 0.9 % on average, Blake 31 %. She speaks fast, and the approved engine has the same trouble with her, so this says little about the voices.
- p300 is not in the library, as DECISION.md asked. The 12 blends were not part of this.

Two sources are few: 0.1 mos between two voices means nothing.

## Speed

**This Mac was never quiet.** Other programs kept the load average between 14 and 62 on its 10 cores during all of this work. A watcher waited an hour and a half for a load below 8 and never saw one.

| M5, one thread per network | ms per block: p50 / p95 | Load average |
|---|---|---|
| Best, 80 ms block, quiet: Python with the same networks, from [speed.md](speed.md) | **35 / 36** | 2 to 4 |
| Best, from the Rust start-up test, provisional | 43 / 60 | 22 |
| Best, 15 s in real time, provisional | 64 / 133, most blocks late | 26 |
| Best, 15 s in real time with 50 ms to spare, a game in the background | 47 / 64, **37 of 183 late** | 6 |
| Graphics processor `8_6`, 15 s in real time, provisional | 64 / 78, 21 of 183 late with 80 ms to spare | 29 |

- **The Rust engine costs no more than the Python one it was made from**, measured side by side at load 27: 209 against 225 million cycles and 362 against 370 million instructions per block. So the quiet 35 ms should hold for it **(inferred, not measured)**.
- The slowest single `process` call of a run took 0.02 to 4 ms; the long ones are other programs taking the core. 0 allocations on our side while running.
- The whole app path (`speak`, "Best", M5, load average 4 to 15, often with a colleague's voice network beside it, 14 s each, alone and beside eight busy threads):

  | | before 22 December, 21:00 | now |
  |---|---|---|
  | Start pressed 7 s after the app opened: first sound | 0.24 to 0.28 s | 0.28 to 0.29 s |
  | Start pressed at once: first sound | 2.3 to 6.7 s | 1.4 to 1.9 s |
  | Another voice is heard after | 0.5 to 0.84 s, with a gap of 0.2 to 0.3 s | 0.05 to 0.2 s, no gap |
  | Blocks missed in 14 s | 13 to 64 | 0 before the start-up test; after it 5 to 12 by a few milliseconds each, until one step of 20 ms. Since 23 December that step is there from the start |
  | Delay to the headphones at the end | 254 to 486 ms | 285 ms before the start-up test, 265 ms after it ([proof.md](../proof.md)) |

- **Behind a game in full screen a program from the terminal does not keep up, an app with an open sound device does** ([games.md](../games.md)). macOS turns its game mode on and leaves other programs the slow cores: one 80 ms
  block of `8_6` took 582 / 712 ms (p50 / p95) from hand-over to result instead of 54 / 67, at every priority. It spares apps that play sound: 38 / 38 ms, no block of 93 missed. The finished app itself was not tried yet.
- With a busy processor the graphics processor is the steadier one, so the start-up test tries it on an M5 too when the processor fails.
- Opening the studio: under 0.1 s once the checksums are known; the very first start was not measured. A live engine is ready after 1.5 to 2.5 s, or 6 s with the approved networks. The start-up test takes 20 to 55 s, longer if it compiles.
- Files: 10 s of sound in 4.2 to 7.1 s on the graphics processor at load 21 to 43 (provisional). Opening the file engine peaked at 4.7 GB of memory; see [what the app does about it](#files-takes-and-copies-in-the-app).
- An hour in one file keeps its place to the 10 ms at the end, and silence costs little (62 s and 98 s for an hour with 24 s of speech). It is not bounded in memory: input and output lie there whole, 0.7 GB each at 48 kHz.
- 30 simulated minutes of the live engine: loudness within 0.1 dB, pitch within 0.4 Hz, no late block, memory falling (`tests/hard_use.rs`, `--ignored`).

**PCs: estimates and one measurement.** Two server processors were timed with the networks alone ([pc-timings.md](pc-timings.md)): one core of an EPYC 9V45 needs 98 ms of the 80. For four desktop cores we estimate 30 to 45 ms **(estimate)**: real time, but not beside a game.
For graphics cards there is no figure of ours at all; w-okada's own DirectX engine needs 11 ms for the same voice on a Radeon RX 7900 XTX **(his measurement)**. Promise nothing before the start-up test has run on the PC in question.

## DirectML without a card

`tests/graphics.rs` runs the shipped graphs through this crate's runtime on Microsoft's software adapter, with the weights of `tools/ml/pc/stand_in.py`
(random numbers with the real sizes and spreads; every kind of network gives the same sound with them). `.github/workflows/windows-gpu.yml` does only this, in a quarter of an hour. Found on 22 and 23 December 2026, Windows Server 2025, ONNX Runtime 1.32, DirectML 1.15.4:

- Every operator of all four `voice_B_R` runs on the device, none on the processor. The sound is 36 dB from the processor's, over the whole engine as well, with the states in the device's memory.
- All four sizes run as one piece. `voice_12_6` ran in 268 until 23 December, because 24 `Concat` nodes had an input of length 0 (the middle tokens, which that size does not have).
  `shrink.py` leaves those out now: bit for bit the same result on the processor and through CoreML.
- When the device is removed in the middle of a word: an error within a block, silence, and the next engine on the processor speaks again, 4 to 5 s later on one core.
- Both networks of the file engine run as one piece too: the flow is 113 dB from the processor's sound, the vocoder 111 dB.
- **DirectML refused the vocoder** until 23 December ("The parameter is incorrect", while the network is opened), because of its last three nodes: `Gather`, `Slice`, `Clip`, and then the sound.
  Each is accepted by itself. Refused is a graph that ends like this: any node, then a `Slice` that takes something away and leaves one connected piece, then functions of each number. So it was in 66 of the 67 small chains of this kind that we tried.
  With a `Transpose` behind it, with a slice that leaves separate pieces, or with the function before the slice, it is accepted. Probably DirectML computes in place, in the memory of the output, which is too small for what comes before the slice **(inferred)**.
  So `compact.py` clips before it cuts: bit for bit the same sound on the processor and through CoreML. DirectML refuses this before the card has anything to compute, so a real card should have refused the old form and take the new one **(inferred, no card was tried)**;
  `tools/graphics-test.exe` in the folder for a PC tells.
- `tools/ml/pc/cuts.py` finds such a place in half a minute. It cuts the graph into pieces and opens them on the device. Write `cuts: files/vocoder.onnx 132` into the commit message on the branch `windows-gpu`.
- Without a card the library says "No devices detected", the start-up test notes it, and the processor does the work.

## Files, takes and copies in the app

Code: `render.rs`, `melody.rs`, `turns.rs`, `app/files.rs` and `app/takes.rs` in `vc-core`. Tool: `cargo run --release -p voice-changer --example convert`.

| In the app | Engine | mos, 10 sources, Tundra (p237) | similarity | wer, 8 sources |
|---|---|---|---|---|
| **Most natural**, unless something else is chosen | `Studio::file` | 4.37 | 0.68 | 31 |
| **Like my live voice** | `Studio::file_as_live` | 4.26 | 0.68 | 26 |

The difference in mos is 0.12 ± 0.05; the one in wer (-5 ± 4) is no proof. Glenn and Deepak, the two hard sources, fail both ways (mos 3.3 to 3.9). The choice is remembered (`Settings::way`), and a version or a file keeps the one it was asked for.

**Trying a voice** (the first six, the library, blends) always sounds as live, because a voice is chosen for speaking. It also needs far less memory. The first of the six voices is there 3 to 5 s after the line has been read, each further one
after 3 to 5 s ([proof.md](../proof.md)): the engine opens while the line is read, both of its threads have work all the time, it hears the first 3 s of the recording in advance, and it computes at the priority of a live voice as long as none is live.
Meanwhile neither the start-up test nor another live engine starts.

**Pitch and expression in natural files.** The automatic match is left out, since the engine finds the voice's pitch by itself. The user's own change is made afterwards with `vc_dsp`'s `Psola`.
Its own `melody` setting stretches every pulse and cost 0.4 to 1.3 mos, so `melody.rs` measures the melody of the whole recording, smooths it, and moves the pitch along that curve. Difference to the unchanged natural file, 5 sources x p237, p276, through the core:

| Change | mos | similarity | | Change | mos | similarity |
|---|---|---|---|---|---|---|
| +3 semitones | -0.22 ± 0.05 | -0.06 | | lively (+1) | -0.04 ± 0.02 | -0.05 |
| -3 | -0.25 ± 0.08 | -0.10 | | calm (-1) | -0.19 ± 0.04 | -0.03 |
| +6 | -0.43 ± 0.07 | -0.11 | | +3 and lively (+0.5) | -0.18 ± 0.05 | -0.06 |
| -6 | -0.54 ± 0.19 | -0.15 | | ±12, 20 files, the shifter alone | -0.8 and -1.1 | -0.2 and -0.1 |

The live way loses about as much with the same setting (8 files each: natural minus live is +0.17 without a change, +0.00 to +0.03 at ±3, +0.31 at -6, +0.02 to +0.18 for expression). So the controls stay on.
Only far up the live way wins, by 0.15 ± 0.08 at +6 and 0.32 ± 0.20 at +12, and the choice says so from +6 on.

**One at a time.** Takes, files and copies share one turn (`turns.rs`). What somebody waits for goes first: a file in progress stands aside and goes on afterwards. Files run at ordinary priority, and so do takes while a voice is live.
A live voice did not suffer measurably: beside a conversion 63 blocks were missing in 138 s, without one 95 in 190 s. Other programs caused most of that (load 3 to 11), so a small effect could hide in it. Lower priorities did not help and made conversions up to twice as long.

**Memory.** Nothing for files is loaded at the start, except once: the start-up test of a new installation compiles two networks for the graphics processor, about 2 GB for some seconds. Each kind of engine is freed 60 s after its last use.
That alone did not help on macOS 27: its allocator kept 1 to 4 GB of what was freed, growing with every opening. `MallocLargeCache=0` ends that. It has to be set before the program starts, so it stands in `packaging/macos/Info.plist` under `LSEnvironment`; when you start a program from a terminal, set it yourself.

| Whole app core, live engine ready, M5 | as macOS does it | with `MallocLargeCache=0` |
|---|---|---|
| Most while converting natural files | 4.1 to 6.2 GB | 3.9 GB |
| 60 s later | 1.2 GB | 0.7 GB |
| File engine alone, after it was dropped three times | 1.8 to 4.2 GB | 0.05 GB |

**Nobody there.** The engine that waits for "Start" takes about 600 MB. Three minutes after the window was hidden or minimised, with the voice off, a job frees all live engines within 10 ms, also the one that rests in
the audio path, and an app that starts hidden builds none. `Start`, its shortcut or the window build one at once. The whole core, M5, load average 2 to 5:

| | Memory | First sound after "Start" |
|---|---|---|
| Window there, voice off | 716 MB | 0.27 s |
| Hidden for three minutes, and once more after speaking | 134 and 143 MB | 1.25 s |
| Started hidden | 97 MB | 1.16 to 1.19 s |

An engine that has heard the user's speech is ready after 2.8 to 3.0 s, one that has not after 1.2 s. So the first one after a rest does without, as at every start, and is replaced when it is not needed at once.
This needs `MallocLargeCache=0` as well: without it the allocator kept between 90 and 540 MB of an engine that was dropped. On Windows all this was only compiled: `vc_audio::memory::trim` also asks the system to take back what its heap keeps, and nobody has measured what is left of the 1.3 GB.

Both ways one after the other hold both engines for a minute: 5.5 GB at most. The setting costs about a quarter of the speed of conversions; the live voice was as punctual with it as without.

**Copies of a voice.** They take 50 to 70 s and up to 3.7 GB, show how far they are, and can be stopped: the computing ended within 5 s, and what was read stays. The app says before and afterwards that files come close to the person and that live only leans towards them.
Two copies (Antoni, Blake) made and used through the core, three other sources each: files reach a similarity of 0.57 and 0.67 to the person, as live 0.51 and 0.55; two halves of their own recordings reach 0.75 and 0.70, other voices 0.1.
This scorer is one of the two that the search for a live copy optimises, so it flatters the live ones. Measured with others they go 35 to 50 % of the way, and that is what the app promises.

## Testing on a PC

Nothing here has been done yet. In this order, on a real PC:

1. Copy the project and `models/app`. Get `onnxruntime.dll` built with DirectML (1.24 or newer) and `DirectML.dll` into one folder.
2. ```powershell
   $env:ORT_DISABLE_TELEMETRY = "1"
   $env:VC_ONNXRUNTIME = "C:\path\onnxruntime.dll"
   cargo run --release -p vc-voice --example voice_changer -- --test
   ```
   It prints the computer, every time it measured, what it refused and why, and the plan for each quality. **This is the output to send back.**
3. Each device by itself, 20 s in real time. The last line is what counts; it must stay well below the block (80 ms):
   ```powershell
   cargo run --release -p vc-voice --example convert_live -- --paced 20 --plan graphics:8_6
   cargo run --release -p vc-voice --example convert_live -- --paced 20 --plan eight:8_6:4
   cargo run --release -p vc-voice --example convert_live -- --paced 20 --plan plain:8_6:4
   ```
   Once more with a game running.
4. The whole way, to listen to: `cargo run --release -p vc-voice --example voice_changer -- IN.wav OUT --voice Serenade`
5. `cargo test --release -p vc-voice`, and with a graphics card also `-- --ignored`. The golden tests need `models/onnx` as well; without it they say SKIPPED.

Watch for: graphics times that grow after some seconds (the card clocks down), "its sound is wrong", and a first start that takes minutes.

## Commands

| Command | Purpose |
|---|---|
| `... --example voice_changer -- IN.wav OUT` | recording through clean-up, live engine and file engine |
| `... --example convert_live -- OUT --sources A,B --targets p227,... or all` | sets for `score.py` |
| `... --example convert_files -- OUT` | the same for the file engine, and clones |
| `cargo run --release -p voice-changer --example convert -- OUT IN.wav ...` | files, takes and copies through the whole core, beside a live voice if you like, with memory and missed blocks |
| `tools/ml/app/shrink.py`, `assemble.py`, `spec.py` | make the model folder and its list |
| `tools/ml/app/check_shrunk.py DIR` | the small graphs against the originals |
| `tools/ml/pc/cuts.py` | the nodes of a network that a graphics card refuses |

## Known gaps

- Nobody has listened. `out/studio/approved` and `out/studio/best` hold the same 36 conversions from both engines, `out/studio/library` all voices.
- No timing on a quiet Mac, on any other Mac, or on any PC. DirectML ran only on the software adapter (WARP), where one block takes seconds.
- A driver update does not start the test again. "Measure again" does, except for a graphics processor that took the program down twice: for that one the cache folder has to go.
- The file engine itself ignores pitch and expression; `vc-core` adds them afterwards ([below](#files-takes-and-copies-in-the-app)).
- Live clones only lean towards the person; see `clone.rs`.
- `know_speaker` and then another voice: the first 4 s score mos 4.08 instead of 4.15 (12 files), which is next to nothing.
- **Whispering does not work well**: mos 2.1 and more than half of the words changed (8 files, whispers made from real speech). Voices far below or above the usual range lose half of the words too.
