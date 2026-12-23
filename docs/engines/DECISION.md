# Which voice engines to ship

Judged 22 December 2026 on the M5 (4P+6E). Everything here was measured by the judge unless marked **(author)**. Nobody has listened to any output: every quality statement is an automatic score.

## Decision

| Job | Choice | Settings |
|---|---|---|
| **Live, default** | **RVC v2, 48 kHz base** | block 80 ms, lookahead 60 ms, window 2 s (B=8 R=6 W=U=T=200), noise 0.5, unvoiced F0 = 0, pitch from a running median, 1 ONNX Runtime thread per session |
| **Files** | **Chatterbox, 2 steps** | 10 s voice clip, 2 s passes. Offer "same as my live voice" = RVC with long lookahead |
| **Cloning** | **Chatterbox**, the only engine that makes a voice from a clip | files first; live as "Studio", block 320 ms + lookahead 200 ms (B=8 L=5) |
| **Drop** | MeanVC 2; the 10-step Chatterbox graphs (`*_std`, 451 MB); Chatterbox 320 ms and 800 ms; RVC 106 ms and 76 ms until the GPU path is proven; voice p300 | |

**Two conditions on the RVC choice**
1. Its step needs a **two-stage pipeline before release**. As one step it took 70 ms of its 80 ms block with other jobs on 5.7 cores, and missed 233 of 500 deadlines.
2. **Time it on an idle machine.** I could not (see [Speed](#speed)).

**Why RVC live and not Chatterbox:** Chatterbox scores 0.2 higher on naturalness, but it loses twice as many words, follows the speaker's melody less, and delays speech by about 0.67 s against 0.21 s. Its apparent lead in identity disappears on speech it has not seen.

## What this means for the code

Binding for whoever joins the engines. The reasons are in the sections below.

- RVC runs as a **two-stage pipeline** on its own threads (rules 9 to 11 in `docs/architecture.md`). Its extra
  block of delay belongs in `LiveEngine::latency`.
- 1 ONNX Runtime thread per session. A watchdog raises the block, or falls silent, before listeners hear stutter.
- The approved 146 ms setting is "Best" and the default until a faster one scores the same **with fair pitch**.
  Compare against the fair row (mos 4.22, wer 13.3), not against 4.27.
- Voice p300 is hidden. `featured` voices come from the 20 with similarity >= 0.68 and mos >= 4.3 first.
- Files offer both: best quality (Chatterbox) and "same as my live voice" (RVC with long lookahead).
- Selecting a Chatterbox voice takes half a second and 229 MB: prepare it on another thread, keep few.
- A pitch far outside normal speech (about 300 Hz and up) loses nearly every word on every engine. Say so.

## 1. Scores

**All 15 folders reproduce the claimed means to two decimals.** What the claims leave out:

- **wer over 16 files is meaningless.** Whisper returns no reference for Andrea (nor for Erick). Below, wer uses only sources with a reference.
- **tgt flatters Chatterbox and MeanVC 2.** Their voices are made from the same clip the score compares with. RVC does not use the clip at conversion time.
- **"Better than real studio clips" does not hold.** Real clips average mos 4.41 over all voices **(author)**, but the four test voices' own clips score **4.56**. Chatterbox (4.54 live, 4.61 files) is level with them. mos is also blind above 8 kHz.
- **The authors tuned on some of the test sources.** On 6 further sources every engine does worse (mos: RVC 4.14, Chatterbox 4.30, MeanVC 2 3.97).

### Same 20 files for each live engine (10 sources x p227, p276; pitch rule fixed for RVC)

| Live engine | mos | lowest | files under 4.0 | ovrl | tgt | wer, 7 sources | wer with Glenn | f0r | energy above 8 kHz, p276 (real 5.2 %) |
|---|---|---|---|---|---|---|---|---|---|
| **RVC 146 ms** | 4.18 | 3.41 | 5 | 3.28 | 0.63 | **11.2** | 22.0 | **0.83** | 1.3 % |
| Chatterbox 520 ms | **4.38** | 3.09 | 2 | 3.27 | 0.68 | 23.3 | 32.9 | 0.61 | 0.2 % |
| Chatterbox 320 ms | 4.33 | 3.08 | 3 | 3.31 | 0.69 | 20.4 | 30.3 | 0.51 | 0.1 % |
| MeanVC 2 145 ms | 4.00 | 3.19 | 6 | 3.24 | 0.66 | 28.1 | 40.4 | 0.58 | 0 % |

One word is about 5 % on these clips. f0r also contains errors of the scorer's own pitch tracker.

### The authors' 16 files (wer: 12 files from Butter, Antoni, Blake)

| Folder | mos | lowest | ovrl | tgt | src | wer | Worst files |
|---|---|---|---|---|---|---|---|
| rvc-offline | 4.36 | 4.11 | 3.37 | 0.61 | 0.14 | **6.3** | Blake__p300: tgt 0.45, wer 24 |
| rvc-stream (146 ms) | 4.27 | 4.11 | 3.35 | 0.62 | 0.14 | 12.3 | Blake__p300 tgt 0.45; Blake__p311 wer 32 |
| **same, running-median pitch (fair)** | 4.22 | 3.96 | 3.35 | 0.63 | 0.13 | 13.3 | Butter__p276 mos 3.96; Blake__p300 tgt 0.48 |
| rvc-stream-106 | 4.26 | 4.07 | 3.29 | 0.62 | 0.14 | 14.6 | Blake__p300 wer 48 |
| rvc-stream-76 | 4.16 | 3.97 | 3.25 | 0.63 | 0.14 | 13.1 | Butter__p300 mos 3.97; Blake__p276 wer 36 |
| **chatterbox-offline** | **4.61** | 4.38 | 3.37 | 0.67 | 0.17 | 10.7 | Blake__p276 wer 36; Blake__p300 tgt 0.52 |
| chatterbox-offline-std10 | 4.61 | 4.48 | 3.39 | 0.67 | 0.16 | 10.7 | Blake__p300 tgt 0.47, wer 32 |
| chatterbox-stream (520 ms) | 4.54 | 4.16 | 3.41 | 0.70 | 0.16 | 17.5 | Blake__p276 wer 52; Blake__p227 mos 4.16 |
| chatterbox-stream-320 | 4.46 | 4.24 | 3.41 | 0.72 | 0.16 | 13.8 | Blake__p300 wer 40 |
| chatterbox-stream-800 | 4.55 | 4.24 | 3.42 | 0.70 | 0.16 | 13.4 | Blake__p300 wer 36 |
| meanvc2-offline | 4.34 | 3.95 | 3.39 | 0.67 | 0.13 | 27.7 | Blake__p227 wer 80 |
| meanvc2-offline-memory32 | 4.40 | 4.09 | 3.40 | 0.68 | 0.12 | 24.3 | Blake wer 52 on three voices |
| meanvc2-stream (145 ms) | 4.16 | 3.44 | 3.35 | 0.67 | 0.12 | 26.0 | Blake__p276 wer 96; Butter__p227 mos 3.44 |
| meanvc2-stream-125ms | 4.09 | 3.37 | 3.32 | 0.67 | 0.12 | 26.7 | Blake__p276 wer 96 |
| meanvc2-stream-165ms | 4.21 | 3.46 | 3.33 | 0.67 | 0.12 | 26.5 | Blake__p276 wer 96 |
| meanvc2-stream-225ms | 4.22 | 3.71 | 3.34 | 0.67 | 0.12 | 21.2 | Blake__p227 wer 60 |

`out/real` holds the untouched sources, not studio clips (mos 4.06).

### Hard inputs

- **Glenn, a falsetto at about 365 Hz: every live engine loses nearly every word** (wer 95 to 152). mos stays at 3.2 to 4.6, so mos does not warn about it.
- **Deepak, a quiet, poor recording (source mos 2.9):** RVC 3.75, MeanVC 2 3.53, Chatterbox 3.20.
- **Blake, fast speech:** worst source of the original four. Her own reference transcript contains errors, so part of her wer is the scorer's.

### Identity on speech the engine never saw

Two halves of one real clip score **0.82** (0.77 to 0.85). Each engine was compared with the second half of the clip:

| Engine | Voice made from | Similarity to the unseen half |
|---|---|---|
| RVC live | its training data | 0.61 |
| Chatterbox live | first half only, about 6 s | 0.61 |
| MeanVC 2 live | fitted on first half only | 0.59 |

RVC's training data is probably the VCTK corpus, so its "unseen" is not certain. Chatterbox had 6 s here instead of 10 s, which costs it some similarity.

**One voice, two engines:** the same file through RVC and Chatterbox agrees at 0.72 to 0.73. That is below one real person (0.82), so a file may sound like a slightly different person than the live voice. This is why the file screen needs the "same as my live voice" option.

## 2. Does any stream cheat?

| Engine | Future audio | Whole-file statistics | Verdict |
|---|---|---|---|
| RVC | none beyond the declared 146 / 76 ms | **Yes: the pitch ratio used the median F0 of the whole file** (the doc says so) | fixed and re-scored |
| MeanVC 2 | none beyond 125 / 145 / 225 ms | none | clean, but voices were fitted on the clip that scores them |
| Chatterbox | none beyond 320 / 520 ms | none: silence gate and level use the past only | clean, but the voice clip is the clip that scores it |

- **Method:** `probe.py` edits the input from a moment on and finds the first output sample that changes. No engine reacted earlier than its declared latency.
- **RVC fix:** `fair.py` takes the running median of the voiced frames received so far (last 30 s; 160 Hz until 5 voiced frames exist). Cost: mos 4.27 to 4.22, wer 12.3 to 13.3, tgt 0.62 to 0.63. A stored user profile removes even that.
- **Small omission:** the test files were resampled whole, so the resamplers' delay is not in the MeanVC 2 figure (it was not measured) nor in Chatterbox's (2.7 ms, author).

## 3. Speed

**The brief's "nothing else is running" was not true.** Rust builds, model fitting and other programs kept 6 to 10 of the 10 cores busy for the whole session. I watched for a quiet spell for 40 minutes and none came. **There is no idle-machine timing here.** Calm figures are the authors'.

### Paced at the real block rate, 1 thread, 40 s, other jobs using 6 to 10 cores (ms: p50 / p95 / p99 / max)

| Engine, block | Whole step | Share of block, p50 / p99 | Missed | Other jobs | Author, calm: p50 / p99 |
|---|---|---|---|---|---|
| RVC, 80 ms | 70 / 135 / 181 / 333 | 88 / 226 % | 233 of 500 | 5.7 cores | 63 / 65 |
| RVC, 40 ms | 61 / 139 / 200 / 500 | 153 / 499 % | all | 6.3 | 59 / 68 |
| Chatterbox, 320 ms | 440 / 617 / 845 / 1140 | 138 / 264 % | 101 of 125 | 7.7 | 151 / 219 |
| Chatterbox, 160 ms | 314 / 430 / 491 / 617 | 196 / 307 % | all | 6.9 | 122 / 176 |
| MeanVC 2, 40 ms | 13 / 23 / 31 / 51 | 32 / 77 % | 5 of 1000 | 9.6 | not measured |
| MeanVC 2, 120 ms | 14 / 27 / 37 / 128 | 12 / 31 % | 1 of 333 | 8.7 | not measured |

| Engine, block | Every graph, same runs |
|---|---|
| RVC, 80 ms | front 1.6 / 4.2 / 5.4 / 39; content 35 / 76 / 103 / 292; rmvpe 35 / 39 / 44 / 47; latent48 6.4 / 13 / 19 / 20; decoder48 24 / 48 / 74 / 125 |
| RVC, 40 ms | front 1.2 / 2.7 / 3.8 / 63; content 33 / 82 / 132 / 417; rmvpe 35 / 57 / 75 / 130; latent48 6.5 / 18 / 24 / 81; decoder48 16 / 39 / 57 / 97 |
| Chatterbox, 320 ms | tokenizer 40 / 76 / 84 / 122; encoder_mf 32 / 63 / 84 / 92; cached_mf, both steps 230 / 347 / 419 / 800; vocoder 124 / 194 / 241 / 270 |
| Chatterbox, 160 ms | tokenizer 35 / 64 / 76 / 111; encoder_mf 24 / 49 / 73 / 90; cached_mf 178 / 260 / 307 / 491; vocoder 64 / 111 / 151 / 246 |
| MeanVC 2, 40 ms | content 3.5 / 7.4 / 9.6 / 19; dit_40, both steps 4.9 / 9.7 / 13 / 38; vocos 3.1 / 6.2 / 8.0 / 24 |
| MeanVC 2, 120 ms | content 3.9 / 8.9 / 13 / 17; dit_120 5.3 / 9.5 / 13 / 50; vocos 3.6 / 7.6 / 9.5 / 63 |

### 1, 2 and 4 threads, machine full (two passes of up to 20 s of audio each)

Only the comparison between thread counts means anything here. CPU = processor time per block.

| Engine, block | 1 thread p50 / p99, CPU | 2 threads | 4 threads |
|---|---|---|---|
| RVC, 80 ms | 474 / 1273, 266 | 388 / 1383, 526 | 334 / 714, 1011 |
| RVC, 40 ms | 419 / 1075, 202 | 237 / 622, 360 | 363 / 647, 998 |
| Chatterbox, 320 ms | 923 / 2179, 419 | 927 / 2186, 877 | 756 / 1487, 1771 |
| Chatterbox, 160 ms | 818 / 1663, 318 | 699 / 3150, 730 | 687 / 1009, 1502 |
| MeanVC 2, 40 ms | 29 / 127, 16 | 17 / 81, 18 | 14 / 69, 22 |
| MeanVC 2, 120 ms | 15 / 41, 15 | 20 / 213, 26 | 17 / 43, 32 |

For RVC and Chatterbox, four threads cost about four times the CPU for at most 1.4 times the speed. **Use 1 thread.** Per-graph rows for every run are in `tools/ml/judge/results/m2.jsonl`.

### Real-time thread priority: strong, and dangerous

macOS lets an app ask for real-time scheduling without special rights. Same full machine, 1 thread:

| Engine, block | Normal p50 / p99 / missed | Real-time p50 / p99 / missed | Longest stall, real-time |
|---|---|---|---|
| MeanVC 2, 40 ms | 22 / 74 / 117 of 375 | 13 / 18 / **0 of 375** | 19 ms |
| Chatterbox, 320 ms | 1022 / 1701 / all | 295 / 362 / 18 of 46 | 0.36 s |
| RVC, 80 ms | 430 / 891 / all | 129 / 5921 / all | **8.5 s** |
| RVC, 40 ms | 308 / 794 / all | 129 / 6997 / all | **17 s** |
| Chatterbox, 160 ms | 486 / 992 / all | only 2 blocks finished | **54 s** |

A thread that overruns its real-time budget appears to be suspended by the system for seconds. So: user-interactive priority by default, real-time only for a stage that stays below about half its block, and a watchdog that drops back to normal after the first overrun.

### What this means for RVC

- **Pipeline:** stage A = front + content, with pitch beside it (about 32 ms calm, author); stage B = latent + decoder (about 31 ms calm). Each then uses about 40 % of the 80 ms block instead of 80 % together. The delay stays the same.
- **ContentVec on the GPU** through CoreML cuts the 80 ms step to 54 ms p50 **(author, not re-timed)**. The first compile takes about 80 s, so do it in the background.
- **Expected delay:** 146 ms + 65 to 80 ms of compute = 210 to 225 ms, plus device buffers and a playout cushion (not measured).
- **Overload:** the app must go to a larger block or to silence, never to the real voice.

## 4. Can a Rust developer rebuild each engine from the doc and the golden vectors?

**Yes for the live path of all three.** I ran or wrote a replay from each document:

| Engine | Replay | Largest error in the golden stream |
|---|---|---|
| RVC | `judge/replay_rvc.py`, new | 2e-5, voice switch included |
| MeanVC 2 | `judge/replay_meanvc2.py`, new | 9.4e-8 (40 ms), 8.1e-8 (120 ms), all join shifts equal |
| Chatterbox | `chatterbox/replay.py`, author's | 9.7e-5, all tokens equal |

I had read the reference code before writing the two new replays, so they prove the documents are correct and complete, not that a newcomer would find them easy.

**Missing, RVC**
- No rule for the live pitch median. Use the one in section 2.
- The golden stream covers only B=4 R=4. The recommended B=8 R=6 has none.
- Scalars (`count`, `advance`, `flow_head`, `phase0`) are stored with shape [1] in the golden files, but the graphs want 0-dimensional tensors.
- The silence gate threshold is only an example ("noise floor + 8 dB"). No calibration procedure.
- File conversion is not described.

**Missing, Chatterbox**
- Resamplers are defined for a whole signal only. Block-by-block state for 48 to 16 and 24 to 48 kHz is left to the reader.
- No golden vector for file mode (passes, 30 s token windows, start fade) or for a voice switch.
- Selecting a voice takes 0.54 to 0.65 s and 229 MB **(author)**, but `LiveEngine::set_voice` must not stall. Prepare the state on another thread.
- It needs a noise suppressor in front; the doc names no level it must reach.

**Missing, MeanVC 2** (only if revived): resamplers, output gate, loudness restoring, voice-switch vector, and any way to make a voice without Python.

**Missing everywhere:** who sets the input level. RVC's and Chatterbox's starting values assume speech at -23 dBFS.

## 5. The honest gap to real recordings

| Measure | Real | RVC live (default) | Chatterbox live | Chatterbox file |
|---|---|---|---|---|
| mos, the four test voices | 4.56 | 4.22 | 4.54 | 4.61 |
| Same person, on unseen speech | 0.82 | 0.61 | 0.61 (6 s clip) | not tested |
| Words changed, authors' 12 files | 0 by definition | 13 % | 17.5 % | 10.7 % |
| Words changed, 7 sources x 2 voices | 0 by definition | 11 % | 23 % | not tested |
| Energy above 8 kHz, women p276 and p300 | 5.1 % | 1.3 % (p276 only) | 0.2 % (p276 only) | 0.2 % |

The product can promise a **different, natural-scoring human voice**. It cannot yet promise a specific person, or that every word survives.

**Changes most likely to close it.** These are judgements; none was tested unless stated.
1. **Identity: fine-tune RVC on more speech for about 20 hero voices, and lead with the best ones now.** Today 20 passing voices have similarity >= 0.68 and mos >= 4.3 in the author's ranking; the best, p237, reaches 0.79.
2. **Words and weak microphones: clean and level the input before the engine, and warn on extreme pitch.** For Chatterbox, output mos follows source mos (r = 0.60 over 10 sources; RVC 0.28).
3. **Treble: add bandwidth extension after Chatterbox.** It is nearly empty above 8 kHz, and no score here can see that.

**Tested and not worth it:** giving RVC more time. 206 ms (lookahead 12) scored wer 9.5 and a 3 s window 12.0, against 9.4 for the default on the same 12 files; mos 4.29 and 4.31 against 4.27.

## Not tested

- Timing on an idle machine, CoreML timing, and the pipeline itself.
- Listening, real microphones, room noise, and end-to-end delay through audio devices.
- The four RVC voices without a clip (p268, p295, p340, p362).
- Quiet input to RVC.

## Reproduce

From `tools/ml`, with `.venv/bin/python`. All judge code is in `tools/ml/judge/`, results in `tools/ml/judge/results/`.

| Script | Purpose |
|---|---|
| `rescore.py JSON_DIR FOLDER...` | run score.py on folders, two at a time |
| `fair.py ENGINE OUTDIR ...` | streams without whole-file knowledge, half-clip voices, other sources |
| `half_clips.py DIR` | split the voice clips, fit MeanVC 2 on the first half |
| `probe.py ENGINE` | measure how far ahead an engine really looks |
| `analyse.py`, `paired.py WORK_DIR` | the score tables |
| `pace.py ENGINE THREADS [--rt] ...` | paced timing with the load of other processes. **Re-run this first on a quiet machine** |
| `replay_rvc.py`, `replay_meanvc2.py` | rebuilds from the documents |
