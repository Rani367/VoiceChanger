# Speed: the fast RVC engine

The approved live engine ([rvc.md](rvc.md)) computes most of its past again at every step. This one keeps it. The voice, the weights and the
146 ms setting are the same. On clean speech the scores are the same too; in strong uncleaned noise it loses 0.1 mos ([Scores](#scores)). The work is 3.4 to 4.4 times
smaller on processors without a matrix unit and 2.2 times smaller on this M5.

| One 80 ms block | approved | fast | |
|---|---|---|---|
| Arithmetic | 40.7 GFLOP | 9.7 GFLOP | 508 and 121 GFLOP per second of audio |
| M5, paced at the block rate, load 2 to 4: p50 / p95 / p99 | 63 / 64 / 67 ms | **35 / 36 / 40 ms** | 79 % and 44 % of the block. Approved: pitch on a second thread; fast: all on one. Late: 0 and 1 of 300 |
| Processor time per block | 92 ms | 35 ms | |
| Cycles without a matrix unit (what a PC core has) | 1552 million | 454, or **350** with 8-bit products | |
| mos / ovrl / similarity / wer, 24 files | 4.31 / 3.33 / 0.63 / 10.2 | 4.30 / 3.31 / 0.64 / 11.7 | see [Scores](#scores) |

**Nothing here ran on Windows, on an x86 processor, or on a Mac other than one M5.** Every PC figure is an estimate and marked so.
Nobody has listened to the output.

## Which files for which computer

Every tier uses the same steps and settings; only the files differ. `B_R` is block and lookahead in 10 ms frames: `8_6` = 146 ms, `4_6` = 106 ms, `4_3` = 76 ms,
`12_6` = 186 ms (algorithmic latency, `10 (B+R) + 6` ms, as before).

| Computer | Files in `models/onnx/rvc-fast/` | Setting | State |
|---|---|---|---|
| **Mac with M4 or newer** (`hw.optional.arm.FEAT_SME` is 1) | `front_B`, `fcpe`, `content_B_R`, `latent_B_R`, `decoder_B_R_sme`, all on the CPU, 1 thread each, one after the other | `8_6`. `4_6` and `4_3` also keep up | measured |
| **Mac M1 to M3** | `front_B`, `fcpe` on the CPU; `voice_B_R_f16` through CoreML, `CPUAndGPU` | `8_6` | measured on the M5's GPU only |
| **PC with a DirectX 12 GPU** | `front_B`, `fcpe` on the CPU; `voice_B_R_f16` through DirectML | `8_6` | operators checked against a list, never run |
| **PC, 4 cores with AVX2** | `front_B`, `fcpe`, `content_B_R_q8`, `latent_B_R_q8`, `decoder_B_R`, 2 threads each | `8_6`; `12_6` if blocks come late | **estimate** |

- At start-up, time the f32 and the `_q8` pair and keep the faster. The 8-bit kernels need VNNI on a PC; without it the gain is small or none **(estimate)**.
- **No pipeline is needed for the 80 ms block on an M5.** That saves the extra 80 ms of delay which DECISION.md asks for. Keep the pipeline for `4_6` and `4_3` if
  the app cannot give them a quiet core: they use 63 % of their 40 ms.
- Offer 106 ms as "Balanced" on fast Macs: its scores equal the 146 ms stream within the noise. 76 ms costs 0.15 mos (0.11 with the approved engine).

Weights: `weights.bin` 546 MB (CPU, f32, all sizes), `weights_q8.bin` 117 MB, `weights_f16.bin` 271 MB (GPU), `weights_gpu.bin` 542 MB (GPU in f32, for cards that
fail in f16). Ship only what a tier needs. The approved set is 900 MB. Load graphs **by path**: the weights are found relative to the file.

## What changed in a step

Units, decimator, pitch tokens, excitation, noise, gate and pitch factor are those of rvc.md. `S = B/2` tokens of 20 ms are new per step.

| name | 8_6 | 4_6, 4_3 | 12_6 | meaning |
|---|---|---|---|---|
| N | 8 | 6 | 12 | newest tokens, computed at every step |
| A | 24 | 24 | 24 | age at which a token is computed a second and last time |
| P | 6 | 6 | 6 | silent tokens after the newest one |
| C | 80 | 80 | 78 | finished tokens that are only looked at |
| D | 180 | 180 | 180 | frames the text encoder only looks at |
| Q | 8 | 8 | 8 | silent frames after the lookahead in the flow |
| F | 32 | 32 | 32 | frames the pitch network sees |

State, filled from `quiet.npz` (one row each, repeated): `feats` ring [64+A, 512], `old` [12, 2, C, 768], `mid` [12, 2, A-N-S, 768], `phone` ring [A, 768],
`cache` [6, 2, D, 192] (row `text`), `ctx` [1, 10368]; `seen` = 50; the decoder's own `ctx` [1, 118134] = 0.

1. **Decimate**, as before. Push B new columns of latent noise and 480 B of excitation noise in every step, also when standing still.
2. **Stand still in silence.** If the newest B+1 frames of 10 ms all lie below the gate threshold, add B to a counter, else set it to 0. While the counter is 50 or
   more: return zeros, change nothing else. This costs no work in pauses, and the caches keep speech.
3. **Pitch, FCPE.** The audio window is the one RMVPE had (5984 samples). `level = max(rms of the window, 0.97 level)`. Per frame: Hann, rfft of 1024, magnitude
   `sqrt(|X|^2 + 1e-9)`, times the 128 x 513 **Slaney** mel matrix, 0 to 8000 Hz (not RMVPE's HTK matrix), then `ln(max(sqrt(mel^2 + (level * 10^(-24/20) * pink)^2), 1e-5))`.
   Matrix, `pink` and `cents` are in `golden/fcpe.npz`. Run `fcpe` on [1, 32, 128]. Per frame: argmax c; unvoiced if its salience is <= 0.05; else the mean of `cents` over
   c-4..c+4 (indices clamped to 0..359) weighted by salience, `f0 = 10 * 2^(cents/1200)`. The `f0` ring holds 2A frames; its last 28 become results 3..30.
4. **Content.** `front_B` as before; the first S rows go into the `feats` ring. Run `content` on [ring, `edge`, `silence` x (P-1)], `old`, `mid`. `phone` = S second
   visits, N newest, P silent. `fresh[:, :, 0..S]` overwrites the oldest S slots of `old`, `fresh[:, :, S..2S]` the oldest S of `mid`. Both are plain rings: attention does
   not care about order. Shift the `phone` ring by S, write the second visits to its first S rows and the newest N to its last N.
5. **Latent.** Input: the `phone` ring and the P silent rows, each twice (2A+2P frames); pitch for 2A frames, then 2P ones; noise * 0.5 for B+R frames, then Q zero
   columns; `seen`. Then `cache = cache_out`, `ctx = ctx_out`, `seen = min(seen + B, D)`.
6. **Decode.** `decoder(z, source, g, ctx)` returns exactly 480 B samples. **No blend, no tail**: the block joins are as smooth as the rest (roughness at joins is 1.03 of that
   between joins; 1.11 with the approved engine). Then the gate.

`voice_B_R` does 4 to 6 in one graph: inputs `feats`, `pitch`, `g`, `noise`, `source` [1, 1, 480 (B+R)], `seen` [1] and the states `s0`.. from `start_B_R.npz`; hand every
`sN_out` back as `sN`. In the f16 file every float is f16, states included.

**Prime the engine.** Before the first sound, push 3 to 5 s of the user's own recorded speech (the line read at first run) and then 0.5 s of silence, and throw the
output away. The caches then know this person. Error of the latent in the first two seconds: 5.6 % primed, 8.4 % not primed, 6.8 % approved engine; after that all three are
at 3.8 to 3.9 %. Somebody else's speech does not help. After a pause nothing needs priming, because the engine stood still.

## Why it is cheaper

| Part | GFLOP | cycles, M5 | cycles, no matrix unit | How |
|---|---|---|---|---|
| Pitch | 2.25 -> 0.69 | 55 -> 11 | 107 -> 32 | FCPE instead of RMVPE; 43 MB instead of 362 |
| Front | 0.61 | 5 | 25 | unchanged |
| Content | 20.3 -> 3.4 | 113 -> 40 | 756 -> 140, 8-bit 59 | 18 tokens instead of 110; the others through cached keys and values |
| Latent | 3.7 -> 1.1 | 23 -> 10 | 139 -> 43, 8-bit 21 | the same, and the flow continues from its last inputs |
| Decoder | 13.9 -> 4.0 (M4+: 11.6) | 90 -> 63 | 525 -> 214 | stages 2 to 4 compute 8 frames instead of 10; fast filters |
| **Step** | 40.7 -> 9.7 | 286 -> 130 | 1552 -> 454, 8-bit 350 | million cycles, load 2 |

- **Compute twice.** A token frozen when it is young lacks its future. A second visit at age 24 repairs it: 18 tokens per step reach 3.9 % error, 20 tokens without the second visit
  4.3 %, the approved 110 tokens 3.8 %.
- **Fast filters** (`decoder.py`): Winograd for 3 taps, short Fourier transforms for 7 and 11, on blocks of 6 to 24 samples. Exact up to rounding: the whole decoder is within
  8e-6 of the offline one. They need 2.6 times less arithmetic. A matrix unit does not profit, so M4 and newer get one large product per filter instead.
- **8-bit products** (`MatMulNBits`, 32 numbers per scale on both sides) leave the scores alone. Plain dynamic int8 was worse: 5.6 to 10 % error against 0.3 to 0.5 %.
- FCPE needs the **noise floor** of step 3. On clean recordings its octave errors fall from 0.5 to 0.2 % and its jumps by half, because it was trained on noisy ones.

Cycles are the best of 25 to 40 runs, from the kernel's counters (`timing.py`), because they hardly depend on other programs. "No matrix unit" is plain NEON: 32 operations per cycle and
core, the same peak as AVX2 with FMA.

## Scores

`score.py`, 6 sources (Butter, Antoni, Andrea, Blake, Darius, english_with_german_accent) x p227, p311, p276, p300 = 24 files. wer without Andrea.
In brackets: mean difference to the approved stream, file by file, and its standard error. Within twice the error means no difference was found.
"Primed" used the last 4 s of the same source file as the user's earlier speech. The row "stands still" came from the PyTorch modules, the other fast rows from the exported files.

| stream | mos | ovrl | tgt | wer | lowest mos |
|---|---|---|---|---|---|
| **approved, 146 ms** | 4.31 | 3.33 | 0.63 | 10.2 | 4.11 |
| **fast 146 ms**, primed | 4.30 (0.00 ± 0.01) | 3.31 (-0.02 ± 0.02) | 0.64 | 11.7 (+1.5 ± 1.9) | 3.98 |
| same, stands still in pauses | 4.35 (+0.04 ± 0.02) | 3.31 | 0.60 * | 10.3 (+0.1 ± 1.5) | 4.20 |
| same, 8-bit content and latent | 4.30 (0.00 ± 0.01) | 3.31 | 0.64 | 11.3 (+1.1 ± 1.6) | 3.96 |
| not primed | 4.27 (-0.03 ± 0.02) | 3.30 | 0.64 | 14.3 (+4.0 ± 2.0) | 3.86 |
| fast 106 ms | 4.32 (+0.01 ± 0.02) | 3.28 (-0.05 ± 0.02) | 0.64 | 12.7 (+2.5 ± 1.8) | 4.08 |
| fast 76 ms | 4.16 (-0.15 ± 0.03) | 3.16 (-0.17 ± 0.03) | 0.64 | 13.3 (+3.0 ± 1.7) | 3.95 |
| approved engine at 76 ms | 4.20 (-0.11 ± 0.02) | 3.20 (-0.13 ± 0.02) | 0.63 | 13.9 (+3.7 ± 1.8) | 3.97 |
| fast 186 ms | 4.35 (+0.04 ± 0.02) | 3.33 | 0.64 | 10.2 (-0.1 ± 1.4) | 3.76 |
| w-okada v3, 142 ms | 3.92 (-0.38 ± 0.05) | 3.18 (-0.15 ± 0.03) | 0.59 | 39.4 (+29 ± 5) | 3.20 |
| w-okada v3, 2 s window | 3.95 (-0.36 ± 0.04) | 3.24 (-0.09 ± 0.03) | 0.59 | 18.5 (+8 ± 3) | 3.40 |

\* The similarity score is fooled by digital silence. Only Butter falls, the one source with long pauses; on his speech alone the fast engine scores 0.69 and the approved one 0.66. Setting the pauses
of a good file to zero drops it from 0.71 to 0.24. Rows without the star kept computing through pauses of up to 3 s.

Pitch factors use the whole-file median for all rows, like the approved samples (DECISION.md explains why a live engine is slightly worse).

**In noise** (pink, 15 dB below the speech, no clean-up in front): mos 3.72 against 3.82 for the approved stream (-0.10 ± 0.02), ovrl 2.90 against 2.98, similarity 0.58 against 0.56.
RMVPE in place of FCPE gives the same 3.72, other thresholds 3.72 to 3.73, a wider setting (N=16, A=40) 3.74. So the loss comes from the cached networks and not from the pitch **(inferred)**, and it is **not solved**. The app cleans the
microphone first, so the engine should rarely meet such noise; that chain was not scored here.

## Pitch trackers

30 clips, 7070 frames where RMVPE on the whole clean clip and pYIN agree. Live conditions, 60 ms of lookahead. In %, except jumps (above 4 semitones, per 1000 frames).
"false" = voiced where the truth is unvoiced.

| | clean: miss / false / octave / jumps | pink 20 dB | pink 10 dB | hum 10 dB | babble 15 dB |
|---|---|---|---|---|---|
| RMVPE (approved) | 1.8 / 3.8 / 0.16 / 0.2 | 2.2 / 4.5 / 0.10 / 0.7 | 2.2 / 6.1 / 0.28 / 1.0 | 1.7 / 46 / 0.44 / 1.5 | 1.0 / 56 / 1.7 / 3.4 |
| **FCPE with noise floor, 0.05** | 2.1 / 28 / 0.16 / 1.5 | 1.7 / 21 / 0.22 / 1.3 | 1.7 / 24 / 0.21 / 1.5 | 2.7 / 13 / 0.74 / 1.8 | 1.7 / 58 / 1.4 / 4.9 |
| FCPE as published, 0.006 | 1.5 / 34 / 0.57 / 3.9 | 1.3 / 57 / 0.20 / 1.6 | 0.1 / 80 / 1.3 / 1.5 | 1.0 / 45 / 0.93 / 2.6 | 0.5 / 81 / 1.8 / 8.0 |
| detector in vc-dsp | 6.5 / 26 / 1.7 / 13 | 8.8 / 9.5 / 1.7 / 11 | 15 / 2.1 / 2.0 / 11 | 19 / 1.1 / 2.7 / 16 | 9.6 / 39 / 2.4 / 17 |
| YIN, 64 ms | 11 / 14 / 0.8 / 5.6 | 13 / 2.1 / 0.9 / 5.7 | 23 / 0.2 / 0.9 / 6.8 | 27 / 0.1 / 2.1 / 13 | 16 / 15 / 1.2 / 8.7 |

FCPE's weak point is false voicing. The vc-dsp detector is nearly free, but through the whole stream it costs 0.28 mos clean and 0.21 in noise, with files as low as 3.08: **not usable
for the voice**. Its effects do not need this precision.

## PCs: an honest estimate

w-okada v3 gives an anchor. Its CPU engine needs 1055 million NEON cycles per block here, and its author measured 43.4 ms on four cores of a Core i9-14900KF (at most 5.5 GHz x 4 x 43.4 ms = 955
million). So NEON cycles predict AVX2 within about 10 %.

| 80 ms block, 4 cores with AVX2 at 3.5 GHz | cycles | if threads scale like v3's | if they scale like ONNX Runtime's here (4 threads = 2.5 x, assumed) |
|---|---|---|---|
| approved | 1552 | 100 ms | 177 ms: impossible |
| fast, f32 | 454 | 29 ms | 52 ms |
| fast, 8-bit, processor with VNNI | 350 | 23 ms | 40 ms |

Two threads gave 1.6 times the speed of one on this Mac. The paced run without the matrix unit took 51 ms p50 with 8-bit products and 2 threads, at load 5 to 6. So: **a 4-core PC should keep
up, with about half of its processor busy, and not beside a game.** Measure before promising it. More speed on the CPU must come from the decoder, which is now 60 % of the work there.
It reads 150 MB of filter weights per step, about 2 GB per second.

## GPUs

| `voice_8_6` on the M5's GPU, paced, ms per call: best / p50 / p95 | f32 | f16 | operators left to the CPU |
|---|---|---|---|
| CoreML, `CPUAndGPU`, MLProgram | 29 / 50 / 58 (load 12) | **14 / 27 / 30** (load 9) | none, one compiled block |
| WebGPU plugin 0.6 | 75 / 123 / 152 (load 13) | 65 / 100 / 114 (load 11) | none |

- Whole step with CoreML f16, pitch and front on the CPU: 30 / 42 / 43 ms (load 5), so on an M5 the CPU is as fast. `4_3`: 22 / 33 / 39 ms of 40, 4 of 600 late.
- The f16 stream stays 43 to 55 dB below the voice over 8 s: rounding does not build up in the caches.
- The first CoreML load compiles for 70 to 190 s per size; later loads read `ModelCacheDirectory`. Compile in the background, once, one folder per file.
- **WebGPU: no.** 1600 separate small dispatches cost more than the arithmetic.
- Three graphs instead of one, with GatherElements in the latent, left 13 operators on the CPU and split the block into 14 pieces. Hence the separate `voice` form.

**DirectML rules.** `voice_*` has fixed shapes, opset 17, 1576 nodes of 22 kinds, all listed for DirectML in f32 and f16 in ONNX Runtime 1.24.4 (`OperatorKernels.md`). It is stored folded, without shape
arithmetic. Set `with_memory_pattern(false)` and sequential execution, one caller at a time. Bind the 174 states (9 MB in f32, 4.5 MB in f16) to GPU memory and swap input and
output bindings each step; copying them costs 110 MB per second. `MatMulNBits` graphs (`_q8`) are for the CPU. If f16 output differs from f32 by more than 40 dB below the voice, use the f32 file.

## w-okada/voice-changer v3 (commit 6917cb3, MIT)

Built from source with its CPU and Metal backends; same base voice, same ContentVec and RMVPE, 80 ms chunks, paced.

| | v3, its default 0.54 s window | v3, 2 s window | fast engine |
|---|---|---|---|
| CPU without matrix unit | 1055 million cycles | 2527 | 454, 8-bit 350 |
| same, 2 threads, p50 | 155 ms | 275 ms | 63 ms, 8-bit 51 |
| M5 at its best | 26 ms (Metal) | 30 ms (Metal) | 35 ms CPU, 30 ms CoreML |
| mos | 3.92 | 3.95 | 4.30 |

**It does not beat our graphs.** On the CPU ours need 2.3 to 3 times fewer cycles. On this Mac's GPU v3 is slightly faster per block, but at the same delay it scores 0.36 to 0.38 mos lower and changes many more words:
it cuts its window hard at the newest sample, as official RVC does. What it has and we do not: a DirectML engine that is known to work (11.2 ms on a Radeon RX 7900 XTX, by its author). If ONNX
Runtime's DirectML disappoints on a real PC, run our `voice` graph through its Direct3D 12 code; do not take its pipeline.

## Parity and golden vectors

Largest difference to the PyTorch modules, all sizes: fcpe 3.7e-6 (official package: 1.7e-6), content 3.2e-5 (peak 7.9), latent 3.1e-5 (peak 92), decoder 2.4e-5 (peak 12), voice 2.1e-4 (peak 90).
A 5 s stream from the files equals the PyTorch stream within 4e-5. `content_q8` 15 to 23 dB, `latent_q8` 43 dB below the signal.

`models/onnx/rvc-fast/golden/`: `fcpe` (audio to Hz, with every table), `content`, `latent`, `decoder` (one step of `8_6`), and three whole streams with recorded noise:
`stream_8_6` (speech, one silent second in which it stands still, speech; voice and pitch change at block 26), `stream_primed_8_6`, `stream_4_3`. Same names as above. `sizes` lists B R N A P C D Q F.
What a tolerance is worth: the other decoder gives the same stream at -106 dB, the f16 GPU graph at -48 dB, 8-bit at -27 dB. So compare 8-bit by scores, not by samples.
The noise files start with the blocks used for priming.

## Tools: `tools/ml/fast/`

| Script | Purpose |
|---|---|
| `engine.py`, `parts.py` | the engine to port, and the files as its parts |
| `nets.py`, `decoder.py`, `gpu_nets.py`, `fcpe.py` | the networks |
| `build_onnx.py --f16 --q8` | writes everything in `models/onnx/rvc-fast/`; `golden_fast.py` the vectors |
| `replay_fast.py` | the engine written again from this page alone: matches the three golden streams within 3e-5 |
| `convert.py`, `table.py` | the score set and paired tables |
| `probe.py`, `distance.py` | quick error of the latent, and mel distance to a stream with long lookahead |
| `pitchlab.py`, `pitchtap/` | the pitch table, and the vc-dsp detector as a small program |
| `timing.py`, `flops.py`, `pace.py`, `gpu.py` | cycles, arithmetic, paced steps, GPU providers |
| `v3_checkpoints.py`, `ref/` | input files for v3, and its pinned source |

## Pitfalls

- `quiet.npz` is silence *that speech follows*, averaged over 12 clips. Rows from endless silence made the first second clearly worse.
- `seen` hides cached silence at the start. Without it the first two seconds lose again.
- Keep the noise tied to absolute frames while standing still, or a golden stream drifts away.
- ONNX Runtime fuses a Transpose right before a MatMul into a slow product. The graphs avoid it.
- The `_sme` decoder is 2 times slower than the plain one on processors without a matrix unit, and the plain one 2 times slower on those with it. Choose by feature, or by timing both.
- Keep `VC_SCRATCH` set to a folder for caches and compiled models when running the tools; the default is the system's temporary folder.
- A paced engine runs at lower clock speeds than a tight loop. Time at the real block rate.
- `import export` from a script that also sees `tools/ml/rvc` runs that folder's exporter and rewrites the approved files. The scripts here have other names for that reason.

## Tried and dropped

- Silent tokens replaced by constant keys and values: 4.2 to 4.6 % error against 3.9. Two silent tokens instead of six: 4.3 %.
- Decoder with 8-bit products: 27 dB and no faster than the fast filters.
- A blend between blocks in the decoder: 3.16 dB from the best stream against 3.13 without.
- Other FCPE thresholds (0.1, 0.2) and a wider content setting: same scores.
- Fewer layers with a distilled correction: not tried. Content is now 17 % (8-bit) to 31 % of the work, so it can save little.
