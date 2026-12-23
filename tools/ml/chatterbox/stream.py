"""Live conversion, block by block, driven only by the ONNX graphs (or the same nets in PyTorch with --backend mps/cpu).

usage: stream.py OUTDIR [--block 8] [--look 5] [--quick] ...      converts the 16 test pairs and prints the time per block
All lengths are tokens (40 ms) unless noted. A sample leaves (block + look) * 40 ms after it entered, plus the compute time.
"""
import argparse, pathlib, time
import numpy as np, soundfile as sf
from engine import ROOT, SILENCE, SOURCES, TARGETS, TOK16, MEL24, Engine, levels, load_voice, quiet, read

LIVE = dict(block=8, look=5, ctx=12, tok=32, steps=2, xfade=480, voc=10)     # 520 ms; block=4 look=4 gives 320 ms, block=12 look=8 800 ms
PROMPT = 10.0                                                                # seconds of the voice clip


class Stream:
    """push(block*640 samples at 16 kHz) -> block*960 samples at 24 kHz"""
    def __init__(s, e, voice, block, look, ctx, tok, steps, xfade, voc, seed=0, peak=1.5, record=False):
        assert look > 3 and xfade <= (look - 3) * 960 and tok >= ctx + block + look
        s.e, s.B, s.L, s.C, s.W, s.steps, s.V = e, block, look, ctx, tok, steps, voc
        s.rng = np.random.default_rng(seed)
        s.wav = np.zeros(tok * TOK16, np.float32)            # tokenizer window; silence before the start
        s.lv = np.zeros(0)                                   # token levels of the last 10 s
        s.peak = peak                                        # loudest log-mel power so far
        s.mel = np.zeros((1, 80, 0), np.float32)             # finished mel, newest last
        s.noise = np.zeros((1, 80, 0), np.float32)           # one draw per absolute frame, from the first context frame on
        s.tail = None                                        # provisional audio after the last block
        s.fade = (0.5 - 0.5 * np.cos(np.pi * (np.arange(xfade) + 0.5) / xfade)).astype(np.float32)
        s.c, s.times, s.rec = 0, [], dict(noise=[], tokens=[], mel=[], tail=[], head=[]) if record else None
        s.set_voice(voice)

    def set_voice(s, voice):
        """Takes effect with the next block. The old voice's mel must not stay in the context, so the context restarts."""
        s.voice, s.prefix = voice, s.e.prefix(voice, s.steps); k = min(s.e.enc, voice["tokens"].shape[1])
        s.ptok = voice["tokens"][:, voice["tokens"].shape[1] - k:]
        s.noise = s.noise[..., 2 * s.c:]; s.c = 0            # c = context tokens the next block may use

    def push(s, x):
        e, B, L, c = s.e, s.B, s.L, s.c; T = [time.perf_counter()]; lap = lambda: T.append(time.perf_counter())
        # 1. tokens of the last W*40 ms; frames without speech become the silence token
        s.wav = np.concatenate([s.wav[len(x):], x])
        tk, top = e.tokens(s.wav, s.peak); s.peak = max(s.peak, top)
        s.lv = np.concatenate([s.lv, levels(x)])[-250:]
        n = min(s.W, len(s.lv)); mute = np.ones(s.W, bool); mute[s.W - n:] = quiet(s.lv[-n:], s.lv)
        tk = np.where(mute, SILENCE, tk)[:, s.W - (c + B + L):]                          # context | block | lookahead
        lap()
        # 2. token encoder, behind the last tokens of the voice clip; its last 3 tokens lack their own lookahead
        mu, spk = e.run("encoder_mf", np.concatenate([s.ptok, tk], 1), s.voice["xvector"])
        mu = mu[..., 2 * s.ptok.shape[1]:-6]; F = mu.shape[2]                            # F = 2*(c + B + L - 3)
        lap()
        # 3. mean-flow, two steps, with the finished mel as the condition for the context
        z = s.rng.standard_normal((1, 80, F - s.noise.shape[2]), np.float32); s.noise = np.concatenate([s.noise, z], 2)
        y, cond = s.noise, np.zeros_like(mu); cond[..., :2 * c] = s.mel[..., s.mel.shape[2] - 2 * c:]
        for t, r, *state in s.prefix: y = y + (r - t) * e.run("cached_mf", y, mu, spk, cond, t, r, *state)
        y = y[..., 2 * c:]                                                               # block | provisional lookahead
        lap()
        # 4. vocoder with V finished frames on the left and the provisional ones on the right
        h = min(s.V, s.mel.shape[2])
        a = e.run("vocoder", np.concatenate([s.mel[..., s.mel.shape[2] - h:], y], 2))[0][h * MEL24:]
        lap()
        # 5. crossfade from the audio the previous block guessed for this place
        out, X = a[:2 * B * MEL24].copy(), len(s.fade)
        if s.rec: s.rec["noise"].append(z); s.rec["tokens"].append(tk[0, c:]); s.rec["mel"].append(y[0]); s.rec["head"].append(out[:X].copy()); s.rec["tail"].append(np.zeros(X, np.float32) if s.tail is None else s.tail)
        if s.tail is not None: out[:X] = s.tail * (1 - s.fade) + out[:X] * s.fade
        s.tail = a[2 * B * MEL24:2 * B * MEL24 + X].copy()
        # 6. carry over
        s.mel = np.concatenate([s.mel, y[..., :2 * B]], 2)[..., -max(2 * s.C, s.V):]
        s.c = min(s.C, c + B); s.noise = s.noise[..., 2 * (c + B - s.c):]
        s.times.append(np.diff(T)); return out


def run_file(st, wav16):
    """Whole file through a Stream, then remove the known delay so that input and output line up."""
    k = st.B * TOK16; n = -(-(len(wav16) + st.L * TOK16) // k) * k
    x = np.pad(wav16, (0, n - len(wav16)))
    return np.concatenate([st.push(x[i:i + k]) for i in range(0, n, k)])[st.L * 960:][:len(wav16) * 3 // 2]


def main():
    a = argparse.ArgumentParser(); a.add_argument("out"); a.add_argument("--backend", default="ort"); a.add_argument("--threads", type=int, default=3)
    for k, v in LIVE.items(): a.add_argument("--" + k, type=int, default=v)
    a.add_argument("--prompt", type=float, default=PROMPT); a.add_argument("--seed", type=int, default=0); a.add_argument("--peak", type=float, default=1.5)
    a.add_argument("--gain", type=float, default=0.0, help="dB applied to the input"); a.add_argument("--quick", action="store_true", help="8 of the 16 pairs")
    a = a.parse_args(); out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True)
    e = Engine("mf", a.backend, a.threads); voices = {t: load_voice(e, t, a.prompt) for t in TARGETS}; tm = []
    for s in SOURCES:
        w = read(ROOT / f"testdata/sources/{s}.wav", 16000) * np.float32(10 ** (a.gain / 20))
        for t in TARGETS:
            if a.quick and (SOURCES.index(s) + TARGETS.index(t)) % 2: continue
            st = Stream(e, voices[t], **{k: getattr(a, k) for k in LIVE}, seed=a.seed, peak=a.peak); y = run_file(st, w); tm += st.times[2:]
            sf.write(out / f"{s}__{t}.wav", y, 24000, subtype="PCM_16")
    tm = 1000 * np.array(tm); q = lambda x: f"{np.percentile(x, 50):.0f}/{np.percentile(x, 99):.0f}"
    print(f"{out.name}: latency {(a.block + a.look) * 40} ms + compute; ms per {a.block * 40} ms block p50/p99: total {q(tm.sum(1))}, "
          + ", ".join(f"{n} {q(tm[:, i])}" for i, n in enumerate(("tokenizer", "encoder", "flow", "vocoder"))), flush=True)


if __name__ == "__main__": main()
