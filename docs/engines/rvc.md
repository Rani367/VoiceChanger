# Engine: rvc

RVC v2 with the official multi-speaker base `f0G48k.pth`. One small model holds 108 VCTK speakers, chosen by a 256-number vector that is
an input, so voices can be switched or blended at any block. Output is 48 kHz mono, the same rate as the device, so no output resampler.

Reference code: `tools/ml/rvc/`. `stream.py` is the engine to port, `dsp.py` holds every step around the networks, `golden.py` made the test vectors.

| script | purpose |
|---|---|
| `rvcnet.py`, `parity.py` | plain PyTorch networks, compared with the official RVC code |
| `fastnet.py`, `export.py` | the same networks arranged for ONNX Runtime on Apple CPUs, export and parity |
| `offline.py` | whole-file conversion, the quality reference |
| `stream.py`, `sweep.py`, `bench.py` | block-by-block engine from the ONNX files only, batch runs, timing |
| `edges.py`, `fidelity.py` | what lookahead and window length cost |
| `idmap.py`, `rank.py`, `voices.py`, `blend.py` | who is who, ranking, blending |

## Units and settings

1 frame = 10 ms = 160 samples at 16 kHz = 480 at 48 kHz. All settings are in frames.

| name | value | meaning |
|---|---|---|
| B `block` | 8 or 4 (even) | new audio per step |
| R `look` | 6 or 3 (>= 1) | newest frames that are computed but not played yet |
| W `window` | 200 (even) | history that ContentVec sees |
| U `fresh` | 200 (even, <= W) | newest content frames taken over at each step; older ones keep their stored value |
| T `text` | 200 (even, >= W) | history that the text encoder sees |
| X `fade` | 1 | blend at block starts, inside the lookahead, costs no latency |
| F | 32 | frames RMVPE sees (a multiple of 32) |
| WARM | 24 | exact left context of the flow |
| PAD | 10 | silent 20 ms frames appended after the newest one |
| TAIL | 80 samples | a 20 ms feature needs 400 samples, 80 more than its hop |

**Algorithmic latency = 10 (B + R) + 5 (TAIL) + 1 (decimator) ms**, plus the compute time of one block and the device buffers.
B=8 R=6 gives 146 ms, B=4 R=6 106 ms, B=4 R=3 76 ms.

## Files in `models/onnx/rvc/` (opset 17, f32, batch 1, int64 where noted)

| file | inputs | outputs |
|---|---|---|
| `front.onnx` | `audio` [1, 160B+80], `acc` [1, 2, 512], `count` scalar | `feats` [1, B/2+2, 512], `acc_out` [1, 2, 512] |
| `content.onnx` | `feats` [1, n, 512] | `phone` [1, n, 768] |
| `rmvpe.onnx` | `mel` [1, 128, F] | `salience` [1, F, 360] |
| `latent48.onnx` | `phone` [1, N, 768], `pitch` [1, N] int64, `g` [1, 256, 1], `noise` [1, 192, N-H], `flow_head` = H int64 scalar | `z` [1, N-H-24, 192] |
| `decoder48.onnx` | `z` [1, L, 192], `source` [1, 480 L], `g` [1, 256, 1], `ctx` [1, 53492], `advance` int64 scalar | `audio` [1, 480 min(L, advance+2)], `ctx_out` [1, 53492] |

`speakers48.npy` is the [109, 256] f32 speaker table; row 0 is a copy of row 1.
`front_prior.npy` is the [1, 2, 512] f32 mean and mean square of ContentVec's first layer on speech at -23 dBFS. `speakers.json` maps rows to VCTK p-numbers with scores, median F0, sex and accent (where the VCTK list had them) and a pass flag. `vctk_f0.json` has the median F0 of every reference clip.
`export.py 40` writes a 40 kHz variant (400 samples per frame); it scored lower, so it is not kept here.

`noise` must be N(0,1) times the noise scale **0.5**. Scale 0 ruins the voice (mos 3.70); 0.33 to 0.67 score alike.

## One step, in order

State between steps (zero at the start unless noted): decimator history [96]; `audio` 16 kHz ring; `feats` ring [W/2, 512], filled with the `silence` row of the first step; `count` = 3200 and
`acc` = `front_prior.npy` * 3200 (as if one second of average speech had been heard); `phone` ring [T/2, 768], filled at the first step
with row W/4 of the first `content` output; `f0` ring [T] in Hz;
latent noise ring [192, 24+B+R]; excitation noise ring [480 (B+R)]; `phase` (f64, cycles); decoder `ctx`; `tail` [480 X]; gate gain, counter.

1. **Decimate** 480 B samples from 48 to 16 kHz: 97-tap Kaiser sinc (`dsp.fir3`: cutoff 7600 Hz, beta 8, unit DC gain), keep every third sample
   starting with the first, output k = sum of h[j] x[3k - j]. Delay 48 samples. Append to `audio`. Call its length `end`, and `grid = end - 80`: the
   frame grid ends 80 samples before the newest sample.
2. **Pitch.** Take `audio[grid - 160*31 - 512 .. end]` and append 432 zeros: 5984 samples = 32 windows of 1024, hop 160. Periodic Hann, rfft,
   magnitude, times the 128x513 HTK mel matrix (30-8000 Hz, unit-area triangles; in `mel.npz`), `ln(max(., 1e-5))`. Run `rmvpe`. For each frame: argmax bin c;
   if its salience <= 0.03 the frame is unvoiced (0 Hz). Otherwise average `cents[i] = 20 i + 1997.3794084376191` over bins c-4..c+4 weighted by salience
   (bins outside 0..359 count as zero), `f0 = 10 * 2^(cents/1200)`. Shift the `f0` ring by B and overwrite its last 28 values with results 3..30
   (result 31 is centred on `grid`, one frame past the end).
3. `hz = f0 * ratio`. Unvoiced stays 0. **Do not interpolate.** `pitch = round_half_even(clamp((1127 ln(1 + hz/700) - m0) * 254 / (m1 - m0) + 1, 1, 255))` with
   `m0 = 1127 ln(1 + 50/700)`, `m1 = 1127 ln(1 + 1100/700)`; 0 Hz gives 1.
4. **Content, convolutions.** `d = exp(-0.01 B / 4.0)`. Run `front` on `audio[grid - 160 B .. end]` with `acc * d` and `count * d`; then `acc = acc_out`,
   `count = count * d + 32 B`. The first B/2 rows of `feats` go into the `feats` ring. Row B/2 is `edge`, row B/2+1 is `silence`.
5. **Content, transformer.** Run `content` on [ring W/2 rows, `edge`, `silence` x 9] = 110 rows. Drop the oldest B/2 rows of the `phone` ring, then write output rows
   W/2-U/2 .. W/2 over its newest U/2 places (with U = W = T this is simply the whole output). The sequence [ring T/2 rows, the 10 output rows of the
   silent frames], each row repeated twice, gives 220 phone frames.
6. **Latent.** Shift the latent noise ring by B and append B fresh columns of N(0,1). Run `latent48` with the 220 phone frames, pitch = [T values, 20 ones],
   noise = [ring * 0.5, 20 zero columns], `flow_head = T - (24 + B + R)`. Keep the first B+R rows of `z`.
7. **Excitation** for the last B+R frames: per frame `step = hz/48000`, sample n = 1..480 has phase `p + step n`; voiced `0.1 sin(2 pi phase) + 0.003 noise`,
   unvoiced `noise * 0.1/3`; after the frame `p += 480 step`. Start from the stored `phase` and store the phase reached after B frames (mod 1). Use f64 for phase.
   The noise ring moves by 480 B samples per step, so an output sample keeps its noise value when it is computed again.
8. **Decode** with `advance = B`; keep `ctx_out` as the next `ctx`. The output has B+2 frames: B to play, one to blend into the next block, one that only gave context.
9. **Blend**: over the first 480 X samples, `y = y * sin^2(a) + tail * cos^2(a)`, `a = pi/2 (i + 0.5)/(480 X)`. Store `tail` = the 480 X samples after the block.
10. **Gate**: mean square `e` of the input frames before, in and after the block (`audio[grid - 160(B+R+1) .. grid - 160(R-1)]`, B+2 frames).
    Level = 10 log10 of the largest of three neighbours; wanted gain v = clamp(2 (level - threshold), -80, 0) dB. If v >= the current gain, take it at once and
    set a counter to 15; else if the counter is above 0, count down; else lower the gain by 3 dB per frame, not below v. Ramp linearly inside each frame from the
    previous frame's gain. Start at -80 dB. Closing without the 15-frame wait cost 0.1 mos on speech with hard silences between words.

Voice switch, blend or pitch change: replace `g` and `ratio` between steps. Nothing else needs a reset.

## Pitch factor

`ratio = target median F0 / speaker median F0`; target medians are in `speakers.json`. The scores below use the median of the whole source file, which stands for a
stored user profile. A running median from the start is within 0.5 semitones on average after 3 s of voiced speech and 1.0 after 1 s (10 test sources).

## What was learned, and why the engine looks like this

**The networks take the end of their input for the end of the utterance.** The newest features of a cut-off window are junk. Error of the text
encoder's output against a whole-file run, in % of its variance, by age of the frame (`edges.py`, 6 sources, offline pitch):

| window, handling of the end | 0-20 ms old | 20-40 | 40-60 | 60-80 | 80-100 | 100-140 |
|---|---|---|---|---|---|---|
| 1 s, plain cut (official real-time RVC also cuts plainly, at 2.5 s) | 104 | 68 | 43 | 30 | 23 | 17 |
| 2 s, plain cut | 100 | 63 | 38 | 24 | 16 | 10 |
| 2 s, 200 ms of silence fed to ContentVec only | 88 | 50 | 28 | 19 | 16 | 11 |
| **2 s, silent frames kept through the text encoder too** | **19** | **11** | **8** | **8** | **8** | **8** |

In the finished audio the gain is smaller but consistent: mean log-mel distance to a long-lookahead run falls from 3.61 to 3.39 dB at 76 ms and from 3.14 to
2.91 dB at 146 ms (3 files). mos and wer on 16 files are too coarse to show it. It costs 10 more tokens per step.

**Start of a stream.** With zero-filled rings the first two seconds are clearly worse (3.93 dB against 3.12 dB with the silence-filled ring and the prior, B=4 R=3).

Distance of the finished audio, zero-filled start, from the same stream with 400 ms lookahead and a 4 s window (`fidelity.py`, mean log-mel dB, 3 files, lower is better):

| B, R | latency | W=200 | | B=8 R=6 with | |
|---|---|---|---|---|---|
| 8, 6 | 146 ms | 3.36 | | W=100 | 4.27 |
| 8, 4 | 126 ms | 3.50 | | W=200 | 3.36 |
| 4, 6 | 106 ms | 3.49 | | W=300 | 2.88 |
| 8, 2 | 106 ms | 3.73 | | | |
| 4, 4 | 86 ms | 3.72 | | | |
| 4, 3 | 76 ms | 3.93 | | | |
| 4, 2 | 66 ms | 4.14 | | | |
| 4, 1 | 56 ms | 4.54 | | | |

So at equal latency a smaller block with more lookahead wins, and window length matters more than either. Spend spare compute on W first.

**The decoder carries its left context** (`ctx`: the inputs of every convolution, 53,492 floats). It runs on B+R frames instead of B+R plus warm-up plus
crossfade, and the joins need no SOLA. With 9 or more frames of lookahead it equals the offline decoder (error below 5e-4).
Noise and pitch phase belong to absolute frames, so two blocks that compute the same moment agree.

**Unvoiced pitch.** Zero (noise excitation) scored slightly better than official RVC's interpolation: mos 4.35 / similarity 0.61 / wer 4.8 against 4.33 / 0.59 / 6.5,
offline, 16 files. The difference is within the noise of the scores, but zero is also simpler and needs no future.

**Silence.** The model answers digital silence with hiss at -30 (offline) to -37 dBFS (stream). Step 10 removes it. The threshold must sit above the user's room
noise: with a -60 dBFS threshold and -60 dBFS room noise the output still hisses at about -50 dBFS. Calibrate it, for example noise floor + 8 dB.

**40 kHz or 48 kHz.** Offline, official settings, 16 files: 48k mos 4.33 / ovrl 3.36 / tgt 0.59, 40k 4.25 / 3.29 / 0.60. 48k also saves an output resampler.

## Voices

Row i of the table is the i-th VCTK speaker in numeric order: 1 = p225, 2 = p226, ... 108 = p374 (`speakers.json`). Found by converting two sources with every id and
matching WeSpeaker embeddings to 106 real clips (Hungarian): 104 of 104 speakers that have a clip land in strict numeric order. Mean similarity to the matched clip
0.54 at the source's own pitch, median margin over the next clip 0.22. Rows 42, 66, 97, 105 have no clip here; the order makes them p268, p295, p340, p362.

Bar (offline, 4 sources each, target pitch): mean mos >= 4.0 with no file under 3.79, conversions closer to the own real clip than to 105 others in at least 3 of 4,
similarity >= 0.5, median wer <= 10. **103 voices pass**, 1 fails (p300: not reliably itself), 4 were not scored (no reference clip).
Over all 416 files: mos 4.34, ovrl 3.32, similarity 0.65, 99.3 % identified as the right speaker out of 106. No two voices are closer than 0.76 to each other.
Be honest in the product: similarity 0.65 is far above "another person" (0.12) but below "same person" (0.84, 10th percentile 0.78). These are distinct,
natural voices, not exact clones. Only p237 reaches 0.79.

**Blending works.** Eight pairs, plain mean of two rows, geometric mean of the two median F0s: mos 4.46 (the parents alone average 4.42), ovrl 3.29, wer 6.7. Similarity to either converted
parent 0.36-0.85, to the nearest of 106 real clips 0.38-0.61, so the result is a new voice. Rescaling the mean to the parents' length was not better (mos 4.41).

## Scores

`score.py`, 16 files (4 sources x 4 targets), means. wer is over the 12 files with an English source, because Andrea's reference transcript is empty; over all 16 files as
score.py prints it the values are 4.75, 9.24, 10.96, 9.83 (and 200 for the light setting, where one Andrea file counts 3000).

| setting | mos | ovrl | tgt | src | wer (12) | f0r |
|---|---|---|---|---|---|---|
| offline, whole file | 4.36 | 3.37 | 0.61 | 0.14 | 6.3 | 0.93 |
| 146 ms (B=8 R=6) | 4.27 | 3.35 | 0.62 | 0.14 | 12.3 | 0.86 |
| 106 ms (B=4 R=6) | 4.26 | 3.29 | 0.62 | 0.14 | 14.6 | 0.88 |
| 76 ms (B=4 R=3) | 4.16 | 3.25 | 0.63 | 0.14 | 13.1 | 0.88 |
| 146 ms, light content window (W=100 U=60) | 4.22 | 3.33 | 0.62 | 0.14 | 17.1 | 0.89 |

Folders: `out/rvc-offline`, `out/rvc-stream` (146 ms), `out/rvc-stream-106`, `out/rvc-stream-76`, `out/rvc-blend`. For comparison: real VCTK clips mos 4.41, the source files 4.06.
Streaming costs about 0.1 to 0.2 mos and doubles the word errors. Most of those come from Blake, a fast female speaker (wer 20 to 48 live, 16 to 24 offline);
the other English sources stay at 0 to 17. One word is about 5 % on such short clips, so differences below 3 % between settings mean nothing.
`f0r` is dragged down by octave errors of the scorer's own pitch tracker on three Blake files. Measured with RMVPE instead, the output follows the source's pitch with
correlation 0.88 to 1.00 in every stream file, and at most 2 % of voiced frames are more than 2 semitones off.

## Parity

| step | compared with | max error |
|---|---|---|
| ContentVec, PyTorch | transformers HubertModel | 2.4e-6 (peak 3.7) |
| RMVPE, log mel, decode | official `infer/rmvpe.py` | 0, 1.3e-4, 1.2e-4 Hz |
| synthesizer 48k, 40k | official `SynthesizerTrnMs768NSFsid` with skip_head/return_length, same noise | 1.3e-6, 1.8e-6 (peak 0.34, 0.44) |
| `front.onnx`, `content.onnx` | PyTorch | 3.7e-7, 4.2e-5 (peak 3.7) |
| `rmvpe.onnx` | PyTorch | 8.3e-7 |
| `latent48.onnx`, `decoder48.onnx` | PyTorch | 4.8e-6 (peak 10), 3.8e-6 |
| `decoder48.onnx`, zero state, whole signal | offline decoder | 1.7e-6 |

## Compute

**Provisional: other jobs were running the whole time. Re-time alone.** `bench.py`, real speech, ms per step as p50 / p99. "Calm" was measured at load average about 9
(100 to 150 steps), "busy" at about 13 (150 steps), on 10 cores. Pitch runs on its own thread beside content, because steps 2 and 4-5 do not depend on each other.

| setting | pitch | content | latent | decoder | whole step |
|---|---|---|---|---|---|
| **B=8 R=6 (step 80 ms)**, CPU, 1 ORT thread, calm | 32 / 33 | 29 / 30 | 7 / 7 | 24 / 25 | **63 / 65** |
| same, busy | 38 / 47 | 35 / 85 | 7 / 21 | 25 / 56 | 72 / 145 |
| 2 ORT threads, busy | 28 / 54 | 42 / 108 | 9 / 40 | 31 / 91 | 89 / 180 |
| 4 ORT threads, busy | 21 / 50 | 45 / 92 | 9 / 32 | 30 / 102 | 87 / 195 |
| 1 thread, all in series, busy | 15 / 39 | 31 / 102 | 7 / 21 | 25 / 73 | 78 / 223 |
| light content (W=100 U=60 T=200), 1 thread, busy | 24 / 48 | 28 / 56 | 7 / 22 | 28 / 75 | 64 / 141 |
| content on the GPU, 1 thread, calm to busy | 18 / 32 | 21 / 63 | 7 / 15 | 25 / 52 | 54 / 111 |
| **B=4 R=3 (step 40 ms)**, CPU, 1 thread, calm | 35 / 40 | 31 / 35 | 7 / 13 | 16 / 21 | 59 / 68 |
| content on the GPU, 1 thread, calm | 17 / 18 | 12 / 20 | 6 / 7 | 16 / 17 | **39 / 42** |
| same, busy | 21 / 48 | 22 / 45 | 10 / 32 | 22 / 49 | 59 / 111 |

What this means:
- 146 ms setting: real time on the CPU alone with about 20 % to spare when the machine is calm, not when it is busy.
- 76 ms setting: not real time on the CPU. With content on the GPU it just misses its 40 ms budget, so it also needs a pipeline: pitch and content of step n+1 run
  beside latent and decoder of step n. The slower half is then about 22 ms, and the delay from input to output is still the whole step, about 40 ms.
- Real delay = algorithmic latency + whole step + device buffers: about 210 ms and 115 ms before buffers.
- One ORT thread per session is best. MatMul runs on the SME unit, which a core cluster shares, and spinning workers burn 2 to 5 times the CPU time.

**Content on the GPU** (`stream.content_on_gpu`): the same `content.onnx` through ONNX Runtime's CoreML provider (MLProgram, CPUAndGPU). Alone 10.6 ms p50 against about 33 on the CPU;
the finished audio differs by at most 1.9e-5. Fix the free dimension `frames` to W/2+10 first. The first load compiles for about 80 s, so do it once in the background and set
`ModelCacheDirectory`; later loads take 0.2 s. Use one cache folder per shape: two shapes in one folder made the second one fail at run time.
RMVPE (19.9 ms) and `latent48` (11.4 ms) gain nothing there. `decoder48` took 42 ms, so it gains nothing either. `CPUAndNeuralEngine` was tried only with an older plain export of ContentVec:
77 s to load, then 63 ms under heavy load, no gain seen.

Dynamic int8 for `content` (`quantize_dynamic`, MatMul only, per channel): 91 MB instead of 361, cosine distance to f32 0.002, same speed. An option for the download size; its effect
on the scores was not tested.

## Golden vectors: `testdata/golden/rvc/*.npz` (uncompressed)

`decimator`, `mel`, `rmvpe` (with decoded f0), `coarse`, `excitation`, `fade`, `front`, `content`, `latent`, `decoder`, `gate`: inputs and outputs of one step, named as above.
`stream`: 1.2 s through the whole engine with B=4 R=4 W=200 and recorded noise (`znoise`, `wnoise`, unscaled); after block 20 the voice changes from `g0` to `g1`
and the ratio from 0.9 to 2.0. `output` has one row per block. Small f32 differences are normal; compare with a tolerance of about 1e-3.

## Pitfalls

- Official real-time RVC repeats the last content frame and cuts the window hard. Do not copy that, see above.
- The input normalisation inside ContentVec's first layer runs over the whole window. `front` needs `acc` and `count` decayed by the caller before each call.
- The last leaky ReLU of the decoder has slope 0.01, all others 0.1.
- `hz` for the excitation and `pitch` for the text encoder both use the shifted pitch.
- ONNX Runtime 1.32 on Apple CPUs: MatMul with a constant right side uses the SME unit, most Conv shapes do not (5-8 times slower), and LayerNormalization is
  scalar. The graphs avoid both. Do not "simplify" them back, and do not add more than 2 threads: there is one SME unit per core cluster.
- The first run of a session is slow. Run every graph once before the stream starts, and reset all rings, `ctx`, `acc` and `count` on (re)start.
- CoreML rejects tensors called `state`, hence the name `ctx`.
- `wer` in score.py is meaningless for Andrea: that clip is not English, whisper returns an empty reference, and every output scores 0 or about 2000.
