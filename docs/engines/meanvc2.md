# MeanVC 2 engine

Streaming zero-shot conversion, 16 kHz in and out. Code: `tools/ml/meanvc2/`. Graphs: `models/onnx/meanvc2/`. Golden vectors: `testdata/golden/meanvc2/`.
Upstream: github.com/ASLP-lab/MeanVC2 at 13acf84c1bf135ea5edad9c245b345289b06b33e, weights huggingface.co/ASLP-lab/MeanVC2 (Apache-2.0).

## Verdict

- **High naturalness scores and low latency, but it drops English words.** MOS is 4.16 to 4.40 and latency 145 ms plus compute. English word
  error is 21 to 28 % on the 12 scorable test files. It depends on the speaker: about 1 % for Butter, 12 to 23 % for Antoni, 48 to 68 % for Blake.
- **The likely cause is the content encoder**, which was trained on Mandarin (WenetSpeech), as was the converter (10,000 h of Mandarin). Passing the same
  recordings through the vocoder alone costs 0 to 4 % for 6 of 7 sources (Glenn: 19 %).
- **The official speaker encoder is not used.** It could not be obtained, so voices are fitted instead (see "Voices"). 106 VCTK voices are ready.
  A new voice needs a fitting run in Python; there is no instant cloning from a clip in the app yet.
- **16 kHz output.** Nothing above 8 kHz. In the 48 kHz reference clips that band holds 5 % of the energy for the two women (6 to 8 % of active frames have
  most of their energy there, so "s" sounds lose the most) and 0.05 to 0.1 % for the two men.

## Scores

`score.py`, 16 files (4 sources x 4 VCTK targets). Machine shared with other jobs, which does not affect these numbers.

| Output folder | Settings | Latency | mos | ovrl | tgt | src | f0r | wer, 12 English files | wer as printed (16) |
|---|---|---|---|---|---|---|---|---|---|
| `meanvc2-offline` | official: 120 ms model, 160 ms encoder chunks, memory 8, 3 steps, whole-file vocoder | - | 4.34 | 3.39 | 0.67 | 0.13 | 0.63 | 27.7 | 220.81 |
| `meanvc2-offline-memory32` | same, 120 ms encoder chunks, memory 32 | - | 4.40 | 3.40 | 0.68 | 0.12 | 0.60 | 24.3 | 18.23 |
| `meanvc2-stream-225ms` | C = 12, look 0 | 225 ms | 4.22 | 3.34 | 0.67 | 0.12 | 0.57 | 21.2 | 203.41 |
| `meanvc2-stream-165ms` | C = 4, look 2 | 165 ms | 4.21 | 3.33 | 0.67 | 0.12 | 0.63 | 26.5 | 369.86 |
| **`meanvc2-stream`** | **C = 4, look 0 (default)** | **145 ms** | **4.16** | **3.35** | **0.67** | **0.12** | **0.64** | **26.0** | 244.51 |
| `meanvc2-stream-125ms` | C = 4, look -2 | 125 ms | 4.09 | 3.32 | 0.67 | 0.12 | 0.62 | 26.7 | 107.52 |

All streams: 2 DiT steps, memory 32, vocoder context 16, tail 3. Differences of a few WER points are noise: 12 files hold about 260 words.

**The printed 16-file WER is not usable for any engine.** Whisper returns "(speaking in foreign language)" for the source Andrea, which leaves an empty reference:
her files score 0 % or, if Whisper writes any words, thousands of percent. Use the 12 files from Butter, Antoni and Blake. Blake's own reference transcript also
contains visible errors.

Similarity caveat: the `tgt` reference is the clip the voice was fitted on. In a check with 6 other voices fitted on the first half of their clip only, similarity was 0.62 to the
unseen half and 0.64 to the fitted half (the two real halves: 0.76 to 0.87), so this inflates the score only slightly.

## Latency

    samples = 160 (C + 7 + look) + 400 + 160 = 160 C + 1680 + 160 look        ms = 10 C + 105 + 10 look, plus compute time per block

C block; 7 frames = the DiT's 40 ms of future plus the encoder's convolution reach; 400 = fbank window; 160 = crossfade. The official "110 ms" counts neither the
encoder's right context nor the vocoder. Audio events come out a further 14 to 23 ms after their nominal position (envelope correlation, 3 sources x 2 voices), so a
clap-to-clap measurement will read about 165 ms for the default. Device buffers and resampling come on top.

**Compute, provisional** (other jobs running, load average 20 to 70 on 10 cores; ONNX Runtime 1.32 CPU, spinning off). Re-time alone with
`python tools/ml/meanvc2/bench.py [--chunk 12] [--paced]`.

| Block | Threads | p50 | p99 | Content / DiT x2 / vocoder p50 |
|---|---|---|---|---|
| 40 ms, load ~21 | 1 | 20.5 ms | 73.7 ms | 5.6 / 8.5 / 5.3 |
| | 2 | 18.4 ms | 129.3 ms | 5.2 / 7.9 / 4.8 |
| | 4 | 20.7 ms | 61.6 ms | 5.6 / 8.7 / 4.9 |
| 40 ms, load ~65 | 1 | 13.1 ms | 66.8 ms | 3.3 / 4.8 / 3.1 |
| | 2 | 21.9 ms | 69.9 ms | 5.4 / 9.0 / 4.3 |
| | 4 | 11.9 ms | 60.7 ms | 3.3 / 5.3 / 3.1 |
| 40 ms, load ~40 | 1 | 14.5 ms | 134.9 ms | 4.3 / 6.1 / 4.0 |
| | 2 | 14.2 ms | 133.5 ms | 4.0 / 6.1 / 3.9 |
| | 4 | 10.6 ms | 88.1 ms | 2.9 / 4.7 / 2.9 |
| 40 ms, load ~40, paced in real time | 1 | 12.2 ms | 30.3 ms | 3.6 / 5.1 / 3.1 |
| 120 ms, load ~65 | 1 | 14.6 ms | 84.2 ms | 4.7 / 5.5 / 4.3 |
| | 2 | 18.3 ms | 60.9 ms | 5.7 / 6.2 / 4.7 |
| | 4 | 17.1 ms | 42.8 ms | 5.4 / 6.2 / 4.3 |

Most of these p99 values exceed the 40 ms budget. Other jobs were competing for the cores, and p99 of the paced run was 30 ms once and 168 ms
another time, so whether it fits on a quiet machine is not tested. Fastest single calls on one thread: content 2.9, one DiT step
2.0, vocoder 2.2 ms, or about 9 ms per 40 ms block. Extra threads showed no reliable gain. `voice_*.onnx` takes about 1 ms and runs only when the voice changes.

## Signal path

    16 kHz samples -> fbank -> content.onnx -> 4x line -> dit_40.onnx x2 -> vocos.onnx -> overlap-add -> phase-aligned crossfade -> 16 kHz samples
                      (Rust)   40 ms frames    (Rust)     10 ms mel frames   windowed frames   (Rust)          (Rust)

All tensors are float32 unless noted. `C` is the DiT chunk in 10 ms frames: 4 for `dit_40`, 12 for `dit_120`. The two DiT checkpoints
are separate trainings: each has its own `voice_*.onnx` and its own voice file. `content.onnx` and `vocos.onnx` are shared.

## Graphs (`models/onnx/meanvc2`, opset 18, f32)

| File | Inputs | Outputs |
|---|---|---|
| `content.onnx` | `fbank` [1, 4n+3, 80]; `offset` int64 scalar; `att_cache` [6, 4, H, 128]; `cnn_cache` [6, 1, 256, 8] | `bn` [1, n, 256]; `att_cache_out`, `cnn_cache_out` (same shapes as in) |
| `voice_40.onnx`, `voice_120.onnx` | `spk` [1, 256] | `timbre_k`, `timbre_v` [1, 4, 32, 32] |
| `dit_40.onnx`, `dit_120.onnx` | `x` [1, C+4, 80]; `t` [1]; `r` [1]; `bn` [1, C+4, 256]; `spk` [1, 256]; `timbre_k`, `timbre_v`; `cache` [4, 2, 2, 2C, 64]; `cache_bias` [2C] | `u` [1, C+4, 80]; `cache_out` (same shape as `cache`) |
| `vocos.onnx` | `mel` [1, 80, T] in the DiT's -1..1 range | `frames` [1, T, 640], already inverse-transformed and windowed |

- `H` is the encoder's memory in 40 ms frames and is free to choose; the graph keeps whatever length it is given. Use 32.
- `cache` axes: layer, key (0) or value (1), head, past frame (oldest first), dimension. Keys are stored before rotation, so no position is needed.
- `cache_bias` is 0 where a past frame exists and -1e9 where it does not. Start with all -1e9 and zeros in `cache`.
- Random noise (`x` at the first step) and the voice (`spk`, `timbre_k`, `timbre_v`) are inputs. Changing the three voice tensors between two
  blocks switches the voice at once; all other state is voice-neutral enough to keep. To blend voices, mix the 256-number embeddings and rerun
  `voice_*.onnx`; do not mix `timbre_k` or `timbre_v`.

## Streaming algorithm

State at start: `offset = H`; caches zero; `cache_bias` all -1e9; mel history = `context` + max(`look`, 0) frames of -1; `old_tail` = 160 zeros.

1. **Resample** the microphone to 16 kHz mono. Any good resampler works; this one is not part of the bit-exact path.
2. **fbank** (Kaldi, 80 bins). Frame k covers samples 160k .. 160k+399. Scale samples by 32768; subtract the frame mean; pre-emphasis
   `y[i] = x[i] - 0.97 x[i-1]`, `y[0] = 0.03 x[0]`; multiply by the Povey window `(0.5 - 0.5 cos(2 pi i / 399))^0.85`; zero-pad to 512; power
   spectrum; bins 0..255 only (bin 256 is unused); triangular filters equally spaced on `1127 ln(1 + f/700)` from 20 to 8000 Hz, triangles linear
   in mel; `ln(max(e, 1.1920929e-7))`. No dither, no mean normalisation. `testdata/golden/meanvc2/fbank.npz` holds the window and filter matrix.
   Keep the samples from 160 * (frames made) on for the next call.
3. **Content encoder.** The first call takes n = C/4 + 1 output frames, every later call n = C/4. A call needs 4n+3 fbank frames and consumes 4n:
   the last 3 are seen again by the next call. Feed back both caches. Then `offset += n`; if `offset > 4000`, `offset -= 3000` (the position
   table has 5000 rows).
4. **40 ms to 10 ms.** For each new `bn` frame b with predecessor a, append `a + (b - a) * {0.25, 0.5, 0.75, 1}` to a queue. The very first
   frame has no predecessor: append it 4 times.
5. **Noise.** `x` = C+4 rows of standard normal noise. Its first 4 rows are the last 4 rows of the previous block's noise (as drawn, before any
   DiT step); only C rows are new.
6. **DiT.** `bn` = the first C+4 rows of the queue. For steps N = 2: (t, r) = (1, 0.5) then (0.5, 0): `x = x - (t - r) * u`. Every step gets the same
   `cache`; keep only the `cache_out` of the last step. Then shift `cache_bias` left by C and append C zeros, and drop C rows from the queue.
   Rows 0..C-1 of `x` are finished mel; rows C..C+3 are the model's estimate of the next 40 ms.
7. **Vocoder.** Input = the mel history, the C new frames, the 4 estimated ones, then 3 copies of the last estimated one. Then drop
   the oldest C frames of the history.
8. **Overlap-add.** `end = context + C - 1 - min(look, 0)` is the newest frame committed: with `look = 0` the newest finished frame, with `look = -2` the
   second estimated one. `first = end - floor((160 C + 360) / 160) - 3` and `last = end + 2` (for `look = -4` nothing lies beyond `end`, so `last = end`).
   Add frames first..last at 160-sample steps and divide by the equally shifted sum of `(0.5 - 0.5 cos(2 pi i / 640))^2`, floored at 1e-3.
   This run's audio stops at the centre of frame `end`: `stop = (end - first) * 160 + 320`.
9. **Join.** `start = stop - 160 - 160 C`. For k = 0..200 compute `c(k) = sum(old_tail * y[start-k ..][..160]) / sqrt(sum(y[start-k ..][..160]^2) + 1e-8)` and take the
   first k with the largest c. Read `z = y[start-k .. stop-k]`. Its first 160 samples fade in over `old_tail` with
   `up[i] = 0.5 - 0.5 cos(pi (i + 0.5) / 160)`. Output `z[0 .. 160 C)`; the last 160 samples become the next `old_tail`.
   k never accumulates: each block is read relative to its nominal position.
10. **First output.** Drop the first `160 + 160 (1 + look)` samples so that output sample n lines up with input sample n (if this is negative, insert zeros).

## Voices

The converter expects a raw 256-number embedding from WavLM-Large + ECAPA-TDNN (`wavlm_large_finetune.pth`, microsoft/UniSpeech, CC BY-SA 3.0). The official code links
only a Google Drive file for it. That host is not approved here and the checkpoint is over 1.2 GB, more than the download budget had left. Third-party ONNX copies exist (353 and
387 MB in int8); they are not official and were not downloaded.

`fit_voice.py` instead finds the embedding by gradient descent: the converter is frozen and the 256 numbers are the only unknowns in the official training loss (r = t,
guidance 2) on the voice's own reference clip, 150 Adam steps, starting from zero. This took about 11 s per voice in groups of 10 on the shared GPU.

- `voices_vctk_40.npz`, `voices_vctk_120.npz`: `ids` [106], `spk` float32 [106, 256]. Embeddings belong to one checkpoint. A 120 ms embedding on the 40 ms model
  lowers similarity from about 0.72 to 0.60.
- Quality of all 106 on the 40 ms model (one 5 s source, `voices_vctk_40_quality.json`): similarity mean 0.69, lowest 0.50; for every voice the closest of the 106 references
  is the right one. MOS mean 3.91, 10th percentile 3.48, lowest 2.55 (p298). Several deep voices are weak (p298, p347, p363): even with full lookahead they
  reach only 3.4 to 3.8, so this is the model, not the block joins. Rank or hide voices by this file.
- The same check on the 120 ms model (`voices_vctk_120_quality.json`): similarity mean 0.69, lowest 0.40; closest reference right for 98 %; MOS mean 4.00, lowest 2.69 (p364).
- Blending: halfway between p225 and p229, similarity is 0.33 and 0.38 to the two, MOS 4.40. Switching voice in mid-stream produced no jump in the waveform.

## Tuning results

All with 6 voices outside the test set. The encoder and step rows use 6 sources x 4 voices, three of the sources being the test sources Butter, Antoni and
Blake; the block-latency rows use 5 sources x 3 voices, including Butter and Antoni. Only the joining rows use no test source.

| Choice | Result |
|---|---|
| Encoder memory 8 (official), 16, 32, 64 | wer 22.3, 17.0, 17.1, 16.3; mos and similarity unchanged. Costs no latency. |
| Encoder chunk 40, 80, 120 ms at memory 32 | wer 19.4, 15.9, 17.1: no clear trend |
| DiT steps 1, 2, 3, 5 | mos 4.15, 4.38, 4.41, 4.36; similarity 0.69, 0.71, 0.72, 0.71 |
| Joining 120 ms blocks: plain crossfade; plus the DiT's estimated future; plus phase alignment; full lookahead | mos 3.71; 3.80; 4.08; 4.12 |
| 40 ms blocks at 105, 125, 145, 165 ms (look -4, -2, 0, 2) | mos 3.93, 4.21, 4.29, 4.34 |
| Vocoder context 24 or 16 frames | mos 4.29, 4.28 |
| Matching over 20 or 30 ms instead of 10 ms in the join | mos lower by 0.04 and 0.11 on 5 deep voices: not used |

## Parity

| Check | Largest absolute error |
|---|---|
| `model.py` DiT against the official code, streaming, both checkpoints | 3.7e-6 |
| ONNX against PyTorch: content / voice / DiT output / DiT cache | 8.6e-6 / 2.9e-6 / 5.7e-6 / 2.8e-5 |
| ONNX against PyTorch: vocoder frames | 3.8e-4 on random mels |
| Whole stream, ONNX against PyTorch, 4 runs of 6 s | 5.9e-4, SNR 72 to 86 dB, same join decisions |
| fbank against torchaudio | 7.8e-3 in natural-log units, near silence |
| Independent rewrite from this document against `stream_40`, `stream_120` | 9.4e-8 |

**Not checked:** the content encoder and the vocoder against the original TorchScript files. torch 2.16 no longer loads them with `weights_only`, and the remaining loader can execute
code from the file, so `torchscript_weights.py` reads only the tensors and `model.py` was transcribed from the TorchScript source text (constants included).

## Golden vectors

`fbank`; `content`, `voice_40`, `voice_120`, `dit_40`, `dit_120`, `vocos` (keys `in_<input>`, `out_<output>`); `join_40`, `join_120` (`vocoder_frames`, `previous_tail` -> `shift`, `block`,
`next_tail`); `stream_40`, `stream_120` (4 s of samples, embedding and noise -> output, join shifts, mel). In the streams, noise row n is mel frame n. Settings: 2 steps, memory 32,
context 16, look 0, tail 3.

## Pitfalls

1. **Silence is not silent.** Digital silence gives -46 dBFS of output, noise at -70 dBFS gives -38, noise at -50 gives -33. Gate the output from the input level.
2. **Loudness is lost.** Speech 30 dB quieter comes out only 2.5 dB quieter. Quiet input still works (wer 10 to 14 from -37 to -21 dBFS, 24 to 33 at -47 and -57).
   To keep dynamics, apply the input's envelope afterwards.
3. **The vocoder's phase is arbitrary near the edge.** It only starts to settle about 14 frames (140 ms) back from the newest frame, so consecutive runs do not line up. The official runtime just
   crossfades. Without step 9, MOS drops by about 0.3.
4. **No pitch input.** Pitch and intonation come from the model, so automatic pitch and a pitch slider do not apply. Contour correlation with the source is about 0.6.
5. **Official encoder memory (8) is too short for English**; use 32.
6. **Reuse the noise of the 4 overlapping frames.** The next block must start from the same rows.
7. The official runtime clears the DiT cache every 4000 frames (40 s) and so loses all history there. This is not needed: keys are stored unrotated, and this port has no position input.
8. Encoder position hardly matters: starting at offset 1500 or 3900 instead of 32 changed neither MOS nor WER beyond noise.
9. `fastu2pp_80ms.pt` and `fastu2pp_160ms.pt` hold byte-identical weights (all 721 CRCs match). `content.onnx` covers both. `fastu2pp_80ms.tail` is only the byte range used for that check.
10. Turn ONNX Runtime's thread spinning off, or idle workers keep cores busy: with two threads per session one run used 3.7 cores.

## Rebuild

    cd tools/ml
    .venv/bin/python meanvc2/export.py                                  # ONNX graphs and parity
    .venv/bin/python meanvc2/fit_voice.py VOICES.npz [ID...] --model 40ms    # embeddings
    .venv/bin/python meanvc2/stream.py OUTDIR VOICES.npz [--chunk 12] [--look -2]
    .venv/bin/python meanvc2/offline.py OUTDIR VOICES_120.npz
    .venv/bin/python meanvc2/golden.py VOICES.npz                       # its first voice (p227) is used
    uv run --no-sync --with x-transformers==2.2.11 python meanvc2/check_official.py CLONE_OF_MEANVC2
    .venv/bin/python meanvc2/check_stream.py VOICES.npz
