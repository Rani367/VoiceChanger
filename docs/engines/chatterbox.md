# Chatterbox engine

Zero-shot voice conversion with the S3Gen half of Resemble AI's Chatterbox. A 10 s clip is enough for a new voice. Speech in, 24 kHz speech out. It is the engine for **files** and **cloned voices**, and it also runs **live** at 320 to 800 ms plus compute time.

**Result:** files score mos 4.61 and live output 4.46 to 4.55. Both are above the real studio clips on that scale (4.41). Similarity to the target is 0.67 to 0.72, where two real clips of the same person get 0.84. One 320 ms live block takes about 150 ms on one CPU thread, so the default live setting delays speech by roughly 0.67 s before audio device buffers.

Contents: [Files](#files) · [Scores](#scores) · [How it works](#how-it-works) · [Graphs](#graphs) · [Shared steps](#shared-steps) · [Make a voice](#make-a-voice) · [Convert a file](#convert-a-file) · [Convert live](#convert-live) · [Time and memory](#time-and-memory) · [Golden vectors](#golden-vectors) · [Pitfalls](#pitfalls) · [Licence and labelling](#licence-and-labelling)

## Files

| Path | What it is |
|---|---|
| `models/onnx/chatterbox/*.onnx` | The graphs: f32, opset 17, dynamic time axes, standard ONNX operators only |
| `models/onnx/chatterbox/weights.bin` | 1054 MB. Weights of every graph except the two `_std` ones. Must sit next to the `.onnx` files |
| `models/onnx/chatterbox/weights_std.bin` | 451 MB. Weights of `encoder_std` and `estimator_std`. Optional, see [Scores](#scores) |
| `models/onnx/chatterbox/prompt_noise.npy` | f32 `[1,80,500]`, the fixed noise under the voice clip |
| `tools/ml/chatterbox/engine.py`, `stream.py` | Reference for files and for live use. The Rust port should copy these two |
| `tools/ml/chatterbox/net.py`, `weights.py`, `check.py` | The network, loading the released weights, comparison with the upstream code |
| `tools/ml/chatterbox/export.py`, `pack.py`, `golden.py`, `bench.py`, `bench_coreml.py` | Export, weight sharing, golden vectors, timing |
| `tools/ml/chatterbox/replay.py` | Second implementation of the live path, written from this page alone. It matches the golden stream to 1e-4 |
| `testdata/golden/chatterbox/*.npz` | Golden vectors |
| `models/src/chatterbox/` | Released weights. Of the mean-flow file only the `flow.*` byte span was downloaded (459 MB) |

Load each graph **from its file path**, not from a byte buffer: ONNX Runtime finds `weights.bin` relative to the graph's own path.

`prompt_mf`, `cached_mf` and `estimator_mf` share one copy of their weights on disk. ONNX Runtime still makes its own packed copy per session.

## Scores

All 16 test pairs, scored by `tools/ml/score.py`. For comparison: real studio clips get mos 4.41, the untouched home-mic sources 4.06, a plain pitch shift 3.12.

| Output folder | Setting | mos | ovrl | tgt | src | wer | f0r |
|---|---|---|---|---|---|---|---|
| `out/chatterbox-offline` | **File, 2 steps** (ONNX Runtime) | 4.61 | 3.37 | 0.67 | 0.17 | 8.0 | 0.60 |
| `out/chatterbox-offline-std10` | File, 10 steps with CFG 0.7 (PyTorch on the GPU) | 4.61 | 3.39 | 0.67 | 0.16 | 8.0 | 0.61 |
| `out/chatterbox-stream-800` | Live, 800 ms (ONNX Runtime) | 4.55 | 3.42 | 0.70 | 0.16 | 10.1 | 0.55 |
| `out/chatterbox-stream` | **Live, 520 ms** (ONNX Runtime) | 4.54 | 3.41 | 0.70 | 0.16 | 13.2 | 0.76 |
| `out/chatterbox-stream-320` | Live, 320 ms (ONNX Runtime) | 4.46 | 3.41 | 0.72 | 0.16 | 10.3 | 0.62 |

The live folders hold exactly what the block-by-block simulation produced, shifted back by the known delay.

- **The 2-step decoder is as good as the 10-step one.** The differences are inside the spread between random seeds (about 0.03 mos, 0.01 similarity). It needs 2 network evaluations instead of 20. I recommend shipping only the 2-step graphs and leaving out `weights_std.bin`.
- **The word error rate is mostly one source.** Whisper mishears Blake's original recording ("Once was the fifth of seven children"), and that transcript is the reference. Blake's files score 24 to 52 %. For files, 11 of the other 12 score 0 %. Live at 520 ms, three of the four Antoni files lose words in the first second ("to my voice being used" becomes "by voice binkers"), because the stream starts with no context.
- **`f0r` is not reliable here.** Pauses come out almost perfectly silent, and the pitch tracker reports a false 500 Hz in some of them. With the silence gate off the same settings give about 0.88.
- **Similarity is about 0.67, below the 0.84 of two real clips of one speaker.** Blake is the hardest source (0.52 to 0.78).
- These are automatic scores. Nobody has listened to the files yet.

What moved the scores while tuning (8 pairs for live, 16 for files):

| Change | Effect |
|---|---|
| Voice clip 3 s, 5 s, 10 s | similarity 0.64, 0.68, 0.72 live and 0.58, 0.62, 0.66 for files. Use the full 10 s |
| CFG strength in 10-step mode: 0.3, 0.7, 1.2, 2.0 | mos 4.57, 4.52, 4.58, 4.18. Keep upstream's 0.7 |
| Mean-flow steps 1, 2, 4 (files) | mos 4.56, 4.60, 4.61; similarity 0.64, 0.66, 0.67 |
| Mean-flow steps 1 against 2 (live) | mos 4.46 against 4.53; similarity 0.69 against 0.72 |
| Lookahead of 3 tokens and no crossfade | mos 3.99. The vocoder then has no right context. Use at least 4 |
| Live context of 12, 25 or 50 tokens | no clear difference. 12 is cheapest |
| Same 520 ms as block 8 + lookahead 5, split as 6 + 7 or 5 + 8 | mos 4.56 and 4.50, similarity 0.69 and 0.71: no gain for more computing |
| Tokenizer window of 32, 50 or 75 tokens | no clear difference. 32 is cheapest |
| Length of a pass in a 40 s file: 2, 5, 10, 15 s of new speech | similarity 0.67, 0.64, 0.61, 0.60; mos 4.59 to 4.61. Short passes stay closer to the target |
| Input 12 dB quieter (live) | mos 4.52 against 4.54; similarity 0.69 against 0.71 |
| Shifting the source pitch before conversion, -6 to +12 semitones | worse almost everywhere. **Do not apply auto pitch to this engine**: it has no pitch input and moves the register to the target by itself |

## How it works

```
source 16 kHz -> tokenizer -> tokens (25 per second) -> silence gate -> encoder -> mu
voice clip    -> tokens, mel, x-vector -> prompt_mf (once per voice) -> stored state
noise + mu + stored state -> cached_mf, 2 steps -> mel (50 frames per second) -> vocoder -> 24 kHz
```

One token is 40 ms: 640 samples at 16 kHz, 2 mel frames, 960 samples at 24 kHz.

Three things differ from the upstream code. Each was checked:

1. **The voice clip runs through the decoder once, not in every pass.** Upstream decodes `[clip | speech]` together each time. Here the clip runs alone and its attention keys, values and convolution tails are stored. Later frames attend to them. The only change is that the clip no longer sees the speech. Files: mos 4.60, similarity 0.65 with the cache, 4.61 and 0.66 without. This is what makes a 10 s clip affordable live.
2. **The vocoder has no noise input and no pitch predictor.** In the released weights the pitch predictor has collapsed: it never returns more than 1 Hz, and the oscillator it drives needs more than 10 Hz. What remains is a constant plus faint noise. Without that noise the audio changes by about -40 dB and no score by more than 0.01. The vocoder is therefore deterministic.
3. **Tokens without speech are replaced by the silence token.** See [Silence gate](#silence-gate). Without it, room noise in a pause grows into loud noise.

## Graphs

Tensor names are exact. `T` is tokens, `F` mel frames, `P` mel frames of the voice clip (500 for 10 s). All floats are f32.

| Graph | Inputs | Outputs |
|---|---|---|
| `tokenizer` | `wav16 [1,640*T]`, `peak [1]` | `tokens` i64 `[1,T]`, `top [1]` |
| `prompt_mel` | `wav24 [1,480*F]` | `mel [1,80,F]` |
| `speaker` | `wav16 [1,N]` | `xvector [1,192]` |
| `encoder_mf`, `encoder_std` | `tokens` i64 `[1,T]`, `xvector [1,192]` | `mu [1,80,2*T]`, `spk [1,80]` |
| `prompt_mf` | `x [1,80,P]`, `mu [1,80,P]`, `spk [1,80]`, `cond [1,80,P]`, `t [1]`, `r [1]` | `v [1,80,P]`, `keys [56,8,P,64]`, `values [56,8,64,P]`, `conv [1,8256,2]` |
| `cached_mf` | `x [1,80,F]`, `mu [1,80,F]`, `spk [1,80]`, `cond [1,80,F]`, `t [1]`, `r [1]`, `keys [56,8,P,64]`, `values [56,8,64,P]`, `conv [1,8256,2]` | `v [1,80,F]` |
| `estimator_mf` | as `prompt_mf` | `v [1,80,F]` |
| `estimator_std` | `x [B,80,F]`, `mu [B,80,F]`, `spk [B,80]`, `cond [B,80,F]`, `t [B]` | `v [B,80,F]` |
| `vocoder` | `mel [1,80,F]` | `wav [1,480*F]` |

- **All spectrograms are inside the graphs.** The caller only resamples.
- **`tokenizer`**: the log-mel floor sits 8 (log10 power) below the loudest bin. Upstream takes that maximum over the whole recording. A caller that works in windows passes the loudest value so far as `peak` and gets the window's own maximum back as `top`. `peak = -10` gives upstream behaviour. Token ids are 0 to 6560.
- **`encoder_*`**: the last 6 frames of `mu` lack their 3 tokens of lookahead. Drop them unless the recording really ends there.
- **`keys` and `values`** belong to the 56 attention layers. Note that `values` is stored with its last two axes swapped. **`conv`** holds the last 2 input frames of 31 causal convolutions.
- **`cached_mf` with `P = 0`** and `conv` all zero gives exactly the output of `estimator_mf` (difference 0).
- **`vocoder`** reaches exactly 12 frames to each side.

Largest difference between ONNX Runtime (CPU) and PyTorch on real speech:

| Output | Max error | Value range |
|---|---|---|
| `tokenizer.tokens` | 0 | 0 to 6560 |
| `prompt_mel.mel` | 9.5e-7 | 9.6 |
| `speaker.xvector` | 6.2e-6 | 3.1 |
| `encoder_std.mu`, `encoder_mf.mu` | 1.2e-6 | 1.8 |
| `estimator_std.v` | 4.9e-5 | 9.5 |
| `estimator_mf.v`, `prompt_mf.v`, `cached_mf.v` | 1.8e-5 | 12 |
| `prompt_mf.keys`, `prompt_mf.values` | 1.6e-5 | 8.7 |
| `vocoder.wav` | 3.1e-7 | 0.08 |

`check.py` compares the PyTorch side with the unmodified upstream code: tokens identical, mu 7e-7, estimators 3.7e-5, x-vector 3.8e-6, prompt mel 1.2e-4 (upstream uses an FFT, the graph a matrix), vocoder 1.9e-5 against upstream with its noise set to zero, ignoring 20 frames at each end.

## Shared steps

### Resampler

`tools/ml/chatterbox/resample.py`. A windowed-sinc polyphase filter defined by a formula. With `up/down` the reduced ratio, `c = 0.94 * min(1, up/down)` and `H = 24`:

```
half  = ceil(H / c)
d     = k - ((r*down) mod up) / up                k = -half..half,  r = output phase 0..up-1
h[r][k] = sinc(c*d) * cos(pi*d*c/(2*H))^2          0 where |d*c/H| >= 1;  sinc(x) = sin(pi x)/(pi x)
h[r]  = h[r] / sum(h[r])                          computed in f64, stored as f32
y[m]  = sum_k h[m mod up][k] * x[floor(m*down/up) + k]        x is 0 outside the signal
len(y) = ceil(len(x) * up / down)
```

Lookahead is `half` input samples: 77 at 48 to 16 kHz (1.6 ms), 26 at 24 to 48 kHz (1.1 ms).

### Silence gate

The tokens do not say how loud a frame is. In a pause with a little room noise the decoder has to guess, and live its guesses feed back into its context. White noise at -55 dBFS came out at about -20 dBFS within 4 s. Replacing those tokens with the silence token 4299 gives about -105 dBFS.

```
level[i] = 10*log10(mean(x^2) + 1e-18)            over the 640 samples of token i, f64
floor    = min over hist of the mean of 5 neighbouring levels     (min(hist) if it has fewer than 5)
thr      = max(-65, min(floor + 9, max(max(hist), -28) - 22))
speech[i]= level[i] > thr
token[i] = 4299  unless speech is true somewhere in i-2 .. i+2    (positions outside the given range count as false)
```

`hist` is the last 250 levels (10 s) live, and the whole recording for a file. In eight test sources it only replaced tokens at least 36 dB below that speaker's peak, and none louder than -50 dBFS.

Checked with 6 s pauses filled with noise, speech at -22 dBFS: white noise up to -36 dBFS and brown noise up to -42 dBFS came out below -71 dBFS. **Brown noise at -36 dBFS got through** and caused bursts of up to -18 dBFS. So run a noise suppressor before this engine. If the app has a better voice detector, use its decision instead and keep the 2-token margin.

### Time steps

- Mean-flow, `n` steps: `ts = 0, 1/n, ..., 1`. For each neighbouring pair `(t, r)`: `x += (r - t) * v(x, t, r)`. Default `n = 2`: `(0, 0.5)`, `(0.5, 1)`.
- 10-step: `ts[i] = 1 - cos(0.5*pi*i/10)` = 0, 0.012312, 0.048943, 0.108993, 0.190983, 0.292893, 0.412215, 0.546009, 0.690983, 0.843566, 1. Run `estimator_std` with `B = 2`: row 0 has the real `mu`, `spk`, `cond`, row 1 has zeros for those three, and both rows have the same `x` and `t`. `x += (r - t) * (1.7*v[0] - 0.7*v[1])`.

## Make a voice

`Engine.voice` and `Engine.prefix`.

1. Resample the clip to 24 kHz and to 16 kHz. Keep the first 10 s of each.
2. `n = min(250, len24/960, len16/640)`, rounded down.
3. `tokens = tokenizer(wav16[..n*640], peak = -10)`. No silence gate here.
4. `mel = prompt_mel(wav24[..n*960])`, so `P = 2*n`.
5. `xvector = speaker(wav16)`, up to 10 s, any length.
6. Store `tokens`, `mel` and `xvector`: about 163 kB per voice.
7. When the voice is selected, run the clip through the decoder:
   ```
   mu, spk = encoder_mf(tokens, xvector)            keep all 2*n frames
   x = prompt_noise[.., ..P]
   for (t, r) in steps:  v, keys, values, conv = prompt_mf(x, mu, spk, cond = mel, t, r);  x += (r-t)*v;  keep (t, r, keys, values, conv)
   ```
   The stored state is 229 MB for a 10 s clip and 2 steps, 115 MB for 5 s. Keep it for the current voice and perhaps the last one or two. Rebuild it in the background for the others.

**Blend two voices** with weight `w`: tokens and mel are the first `250 - k` tokens of A followed by the first `k` of B, with `k = round(250*w)`; the x-vector is `(1-w)*A/|A| + w*B/|B|`. Then do step 7. Similarity moves smoothly from A to B and mos stays at 4.7:

| w | similarity to p227 | similarity to p311 |
|---|---|---|
| 0 | 0.70 | 0.12 |
| 0.25 | 0.60 | 0.29 |
| 0.5 | 0.35 | 0.53 |
| 0.75 | 0.20 | 0.70 |
| 1 | 0.07 | 0.76 |

Blending only the x-vector moves about half as far.

## Convert a file

`Engine.convert`. Memory does not grow with the length of the file, except for its samples and tokens.

1. Resample to 16 kHz. Pad with zeros to a multiple of 640.
2. **Tokens.** Windows of 750 tokens (30 s), each starting 650 after the previous. Run each with `peak = -10` and note `top`. Rerun the windows whose `top` is below the file's largest with `peak` = that largest value. Join them, dropping 50 tokens on each side of every seam. Apply the silence gate with the whole file as `hist`.
3. **Mel**, in passes of `[ctx 25 | block 50 | lookahead 25]` tokens. `a` is the first new token and `c` the context length, both 0 at first:
   ```
   b = a + 50, or the end of the file if at most 75 tokens remain
   z = min(end, b + 25)
   mu, spk = encoder_mf([last 25 clip tokens | tokens a-c .. z], xvector)
   drop the first 50 frames of mu, and the last 6 unless z is the end of the file
   x    = noise for the same absolute frames (see below)
   cond = the finished mel for the 2*c context frames, then zeros
   for (t, r, keys, values, conv) in the voice:  x += (r-t) * cached_mf(x, mu, spk, cond, t, r, keys, values, conv)
   finished mel += x[2*c .. 2*(c + b - a)]           the lookahead part is thrown away
   a = b;  c = min(25, b)
   ```
4. **Noise** is one draw of N(0,1) per absolute mel frame and band. A frame that appears in two passes gets the same noise both times.
5. **Vocoder**: feed only finished mel and hold back the newest 16 frames until more has arrived. Every sample then has final mel on both sides, and the result is identical to vocoding the whole file at once (measured difference 0.0). There is no audio seam to crossfade.
6. **Start**: multiply the first 480 samples by 0 and the next 480 by `(cos(linspace(pi, 0, 480)) + 1) / 2`, as upstream does.

For the 10-step decoder use the same loop with `estimator_std`, a context of 25 and blocks of 375 tokens, and put the clip in front of every pass: `[clip | ctx | block | lookahead]` with `prompt_noise` and the clip's mel in the prefix.

Tests with long files:

| Test | Result |
|---|---|
| 60 s, six sources joined, passes of 15 s against one single pass | At the three seams the change between neighbouring mel frames and the sharpest sample step are the same as in the single pass at those places. Similarity is higher with passes (0.51 against 0.45) |
| 10 minutes, passes of 2 s, PyTorch on the GPU | Exact output length, peak memory reached in the first pass and flat after it, 93 s |
| 90 s, passes of 2 s, ONNX Runtime with 2 threads | Memory flat at 2.96 GB from 10 s to the end |

The default 2 s passes were checked the same way at 84 seams in three 60 s files. In each file the median and 90th percentile of both measures were no larger than in the single pass at the same places.

## Convert live

`Stream.push` in `stream.py`. All sizes in tokens.

| Setting | block B | lookahead L | context C | tokenizer window W | Algorithmic latency |
|---|---|---|---|---|---|
| Low | 4 | 4 | 12 | 32 | 320 ms |
| **Studio live (default)** | 8 | 5 | 12 | 32 | 520 ms |
| Relaxed | 12 | 8 | 12 | 38 | 800 ms |

Fixed for all: 2 steps, crossfade `X` = 480 samples (20 ms), `V` = 10 mel frames of vocoder history.

```
latency = (B + L) * 40 ms  +  compute time of one block  +  resamplers (2.7 ms)  +  audio device buffers
```

The crossfade adds nothing: it blends in the audio that the previous block had already guessed for that place. The compute time must stay below `B * 40` ms.

State: `wav` (W*640 zeros), `levels` (empty, at most 250), `peak` (1.5), `mel` (empty), `noise` (empty), `tail` (none), `c` = 0.

For every `B*640` new samples at 16 kHz:

1. Shift them into `wav`. `tokens, top = tokenizer(wav, peak)`, then `peak = max(peak, top)`.
2. Append the B new levels. Apply the silence gate to the last `min(W, len(levels))` tokens with `hist = levels`. Any older position in the window, from before the start, also becomes 4299.
3. Keep the last `c + B + L` tokens. `mu, spk = encoder_mf([last 25 clip tokens | those], xvector)`. Drop the first 50 frames and the last 6. That leaves `F = 2*(c + B + L - 3)`.
4. Append fresh N(0,1) frames to `noise` until it has F.
5. `cond` = the last `2*c` frames of `mel`, then zeros. Run the 2 steps of `cached_mf` starting from `x = noise`.
6. `y = x[2*c ..]`: `2*B` finished frames, then `2*(L-3)` provisional ones.
7. `h = min(V, len(mel))`. `a = vocoder([last h frames of mel | y])`, then drop the first `h*480` samples.
8. Output `a[0 .. B*960]`. If there is a `tail`, replace the first X samples by `tail*(1-f) + a*f`, with `f[i] = 0.5 - 0.5*cos(pi*(i+0.5)/X)`.
9. `tail = a[B*960 .. B*960 + X]`.
10. Append the `2*B` finished frames to `mel` and keep the last `max(2*C, V)`. Then `c' = min(C, c + B)`, drop the first `2*(c + B - c')` frames of `noise`, and set `c = c'`.

The first `L*960` output samples belong to the silence before the start.

**Change the voice** at any block boundary: swap in the new stored state, drop the first `2*c` frames of `noise`, and set `c = 0`. The old voice's mel must not stay in the context. Tested by switching between four voices in the middle of speech: each part matched its own target (0.60 to 0.82) and there was no click at the switch.

## Time and memory

All numbers are **provisional**: other jobs were running. A later run on an idle machine should replace them.

**One live block**, ONNX Runtime on the CPU, 10 s voice clip, `bench.py`. Times are p50 / p99 in ms over 50 blocks. The machine was 90 % idle when this run started and busier towards the end.

| Threads | Setting | Total | tokenizer | encoder | flow, 2 steps | vocoder |
|---|---|---|---|---|---|---|
| 1 | 320 ms block | 151 / 219 | 16 / 20 | 12 / 16 | 82 / 128 | 41 / 56 |
| 2 | 320 ms block | 151 / 250 | 15 / 21 | 13 / 20 | 84 / 141 | 39 / 82 |
| 4 | 320 ms block | 141 / 199 | 14 / 25 | 13 / 21 | 79 / 110 | 34 / 54 |
| 1 | 160 ms block | 122 / 176 | 15 / 29 | 11 / 22 | 70 / 91 | 25 / 36 |
| 2 | 160 ms block | 156 / 253 | 18 / 38 | 13 / 19 | 90 / 139 | 30 / 81 |
| 4 | 160 ms block | 119 / 148 | 14 / 18 | 11 / 17 | 71 / 91 | 24 / 32 |

- **Use one thread.** More threads bring almost nothing.
- **The 320 ms block has room to spare** (47 % of real time). **The 160 ms block is tight**: its p99 on one thread was longer than the block. Offer it only if the app can fall back to the larger block.
- **The GPU helps the live vocoder but not the live flow.** Through CoreML the vocoder takes 11 ms (p99 19) instead of 39. The flow takes 57 ms per step against 60 ms on the CPU at the same moment.
- With the machine fully loaded (load average 28 on 10 cores), the 320 ms block took 425 ms p50 on one thread and would have dropped out. Give the inference thread a high quality-of-service class.
- **Selecting a new voice**: 0.54 to 0.65 s for a 10 s clip (step 7 of [Make a voice](#make-a-voice)).

**A 10 s file**, default 2 s passes, machine about half busy:

| Runtime | 2 steps, p50 | best |
|---|---|---|
| ONNX Runtime CPU, 1 thread | 6.2 s | 5.2 s |
| ONNX Runtime CPU, 4 threads | 3.8 s | 2.3 s |
| PyTorch on the GPU (MPS) | 1.0 s | 0.7 s |

The upstream PyTorch code on the GPU, earlier and in one pass, took 0.44 s with 2 steps and 2.1 s with 10 steps with CFG.

**CoreML provider on the GPU** (`bench_coreml.py`, fixed shapes, `MLProgram`), against 3 CPU threads on the same heavily loaded machine, so only the ratio means something:

| Graph | Shape | CPU p50 | CoreML GPU p50 | first load, then cached |
|---|---|---|---|---|
| `tokenizer` | 10 s | 606 ms | 120 ms | 225 s, 0.4 s |
| `encoder_mf` | 275 tokens | 374 ms | 53 ms | 70 s, 0.4 s |
| `cached_mf` | 500 frames, 10 s clip | 1103 ms | 227 ms | 90 s, 0.6 s |
| `estimator_mf` | 1000 frames | 3132 ms | 239 ms | 97 s, 0.7 s |
| `vocoder` | 500 frames | 2123 ms | 614 ms | 19 s, 0.1 s |

Added up, a 10 s file in one pass is about 1.2 s with CoreML on that busy machine. This is a sum of separate runs: I did not run the whole chain on CoreML. The output differed from the CPU by at most 2.3e-5. `cached_mf` in this table was measured before its attention was rearranged for the CPU. The Neural Engine option was slower than the GPU for the two graphs I tried (live shapes: `cached_mf` 166 ms against 81 ms, `vocoder` 141 ms against 42 ms, at different machine loads).

**Memory** of the Python process with ONNX Runtime: 2.55 GB live, flat after the first blocks, and 2.96 GB for files.

Suggestions for the Rust side:

- Create all sessions once. A session for `cached_mf` can serve every voice.
- Shapes are constant from the third block on (fourth at `B = 4`, second at `B = 12`), so buffers can be reused.
- Run on one inference thread, never in the audio callback.

## Golden vectors

`testdata/golden/chatterbox/`. Names start with `in_` and `out_`.

| File | Checks |
|---|---|
| `tokenizer`, `prompt_mel`, `speaker`, `encoder_mf`, `encoder_std`, `prompt_mf`, `cached_mf`, `estimator_mf`, `estimator_std`, `vocoder` | One run of each graph. In `cached_mf`, `in_keys`, `in_values` and `in_conv` are the outputs in `prompt_mf` |
| `tokenizer_logmel` | The log-mel inside the tokenizer, only needed if that front end is rewritten |
| `resample` | Input at 48 kHz, output at 16 and 24 kHz, back to 48 kHz, 24 to 16 kHz, and the four filter banks |
| `quiet` | Silence gate: levels, the mask for a file, and the mask of a live window (tokens 10 to 59 judged with `hist` = 0 to 59) |
| `voice_p276` | Clip samples in, `tokens`, `mel` and `xvector` out |
| `prompt_noise` | Same content as `prompt_noise.npy` |
| `stream` | Ten live blocks at the default setting with voice p276. `noise [80, frames]` lists the draws in time order, `tokens` and `block_mel` are the values per block, `prev_tail`, `head` and `fade` are the crossfade inputs, and `out_wav24` is the result |

Compare floats with a tolerance of about 1e-4. The thread count can change the last bits, and token ids can flip where the tokenizer rounds.

## Pitfalls

- **Noise in pauses.** The worst problem found. The scores do not show it, because the test clips have clean pauses. Keep the silence gate, and suppress noise before it.
- **Do not swap only the estimator to get the 2-step model.** The mean-flow release also changed the token encoder, the token embedding and the speaker projection (2 to 3 % relative difference). `weights.py` takes every `flow.*` tensor from it. Tokenizer, speaker encoder and vocoder matched byte for byte wherever I sampled them.
- **The model evens out pitch over each pass.** If two people talk in one file, a long pass gives the higher voice a higher output. Short blocks reduce this but do not remove it. Convert speakers separately when possible.
- **Very low, creaky voices stay creaky.** Butter (77 Hz) to a female voice gives a creaky female voice, with a pitch reading near 60 Hz.
- **Input level hardly matters.** 12 dB less level changes about 16 % of the tokens, but the live scores stay the same. Still, bring speech to about -23 dBFS, which is what the starting value `peak = 1.5` assumes.
- **1D convolutions are slow in ONNX Runtime on this CPU.** The vocoder and estimator convolutions are written as matrix products over shifted copies: same result to 5e-7, and about 2.6 times faster for the whole vocoder on one thread.
- **CoreML compiles slowly the first time**: 20 to 225 s per graph on the busy machine, under 1 s with `ModelCacheDirectory` set. It also needs fixed shapes.
- `spk` comes from the raw x-vector. The graph normalises it, so a blended x-vector needs no extra step.

## Licence and labelling

Code and weights are MIT (Resemble AI). Parts of the code come from CosyVoice (Apache-2.0). The app should show both notices.

Upstream's own tool adds an inaudible PerTh watermark to its output. The graphs do not. The app should tag exported files in their metadata instead, for example `comment=Voice converted with <app name>`.
