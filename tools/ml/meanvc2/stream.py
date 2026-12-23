"""Streaming MeanVC 2 driven only by the ONNX files: 16 kHz samples in, 16 kHz samples out, block by block.

Every step uses past input only; what it waits for is counted in latency_samples(). docs/engines/meanvc2.md explains it.
usage: python stream.py OUTDIR VOICES.npz [--chunk 4|12] [--steps N] [--look R] [--history H] [--context L] [--tail P]"""
import argparse, pathlib, time
import numpy as np, onnxruntime as ort
from dsp import FRAME, HOP, fbank

ROOT = pathlib.Path(__file__).resolve().parents[3]
ONNX = ROOT / "models/onnx/meanvc2"
HANN2 = ((0.5 - 0.5 * np.cos(2 * np.pi * np.arange(640) / 640)) ** 2).astype(np.float32)  # the vocoder window, squared


def session(name, threads=1, spin=False):
    o = ort.SessionOptions(); o.intra_op_num_threads = threads; o.inter_op_num_threads = 1
    o.add_session_config_entry("session.intra_op.allow_spinning", "1" if spin else "0")  # idle workers must not burn a core per session
    return ort.InferenceSession(str(ONNX / name), o, providers=["CPUExecutionProvider"])


class Models:
    def __init__(s, chunk=4, threads=1):
        n = {12: "120", 4: "40"}[chunk]
        s.chunk, s.content, s.voice, s.dit, s.vocos = chunk, session("content.onnx", threads), session(f"voice_{n}.onnx", 1), session(f"dit_{n}.onnx", threads), session("vocos.onnx", threads)


class Voice:  # runs once per voice (or per blend of embeddings), never per block
    def __init__(s, models, spk):
        s.spk = np.asarray(spk, np.float32).reshape(1, 256); s.k, s.v = models.voice.run(None, {"spk": s.spk})


class Stream:
    def __init__(s, models, voice, steps=2, look=0, history=32, context=16, tail=3, guess=True, fade=160, search=200, rng=None, noise=None):
        """steps: DiT evaluations per block. look: mel frames (10 ms each) the vocoder waits for;
        negative plays that many of the DiT's estimated future frames instead of waiting (needs guess, down to -4). history:
        content-encoder memory in 40 ms frames. context: past mel frames given to the vocoder. The vocoder also gets
        a stand-in for the future it cannot see: the DiT's own estimate of the next 4 frames (guess), then `tail`
        copies of the newest one. fade, search: joining of consecutive vocoder runs, in samples; search=-1 turns the
        alignment off. noise: fixed noise [T,80] for exact tests."""
        s.m, s.voice, s.steps, s.look, s.history, s.context, s.tail, s.guess, s.fade, s.search = models, voice, steps, look, history, context, tail, guess, fade, search
        C = s.C = models.chunk
        s.rng, s.noise = rng or np.random.default_rng(0), noise
        s.pcm, s.feats = np.zeros(0, np.float32), np.zeros((0, 80), np.float32)
        s.att, s.cnn = np.zeros((6, 4, history, 128), np.float32), np.zeros((6, 1, 256, 8), np.float32)
        s.offset, s.last_bn, s.cond = history, None, np.zeros((0, 256), np.float32)
        s.x_future, s.drawn = None, 0
        s.cache, s.bias = np.zeros((4, 2, 2, 2 * C, 64), np.float32), np.full(2 * C, -1e9, np.float32)
        s.mel = np.full((context + max(look, 0), 80), -1, np.float32)       # -1 is digital silence in the DiT's mel scale
        s.old_tail, s.skip, s.times, s.shifts = np.zeros(fade, np.float32), fade + (1 + look) * HOP, [], []
        s.up = (0.5 - 0.5 * np.cos(np.pi * (np.arange(fade) + 0.5) / fade)).astype(np.float32)

    def latency_samples(s): return (s.C + 6 + 1 + s.look) * HOP + s.fade + FRAME   # arrival of a sample to its playback, compute excluded

    def draw(s, n):
        if s.noise is None: return s.rng.standard_normal((n, 80), np.float32)
        a = s.noise[s.drawn:s.drawn + n]; s.drawn += n; return a

    def push(s, x):
        """Any number of samples in; returns whatever became final. Output sample n lines up with input sample n."""
        s.pcm = np.concatenate([s.pcm, x]); f = fbank(s.pcm)
        s.pcm = s.pcm[len(f) * HOP:]; s.feats = np.concatenate([s.feats, f]); out = [np.zeros(0, np.float32)]
        while True:
            n = s.C // 4 + (s.last_bn is None)          # the first call makes one extra frame: the DiT's 40 ms of future
            if len(s.feats) < 4 * n + 3: return np.concatenate(out)
            t0 = time.perf_counter(); s.encode(n); t1 = time.perf_counter(); mel = s.convert(); t2 = time.perf_counter()
            y = s.vocode(mel); s.times.append((t1 - t0, t2 - t1, time.perf_counter() - t2))
            if s.skip < 0: y = np.concatenate([np.zeros(-s.skip, np.float32), y]); s.skip = 0   # look < -2 starts after sample 0
            k = min(s.skip, len(y)); s.skip -= k; out.append(y[k:])

    def encode(s, n):
        bn, s.att, s.cnn = s.m.content.run(None, {"fbank": s.feats[None, :4 * n + 3], "offset": np.array(s.offset), "att_cache": s.att, "cnn_cache": s.cnn})
        s.feats, s.offset = s.feats[4 * n:], s.offset + n
        if s.offset > 4000: s.offset -= 3000             # table has 5000 rows; the features barely depend on it
        for b in bn[0]:                                  # 40 ms -> 10 ms: straight line from the previous frame to this one
            a = b if s.last_bn is None else s.last_bn
            s.cond = np.concatenate([s.cond, a + (b - a) * np.array([[.25], [.5], [.75], [1]], np.float32)]); s.last_bn = b

    def convert(s):
        C, T = s.C, s.C + 4
        x = s.draw(T) if s.x_future is None else np.concatenate([s.x_future, s.draw(C)])
        s.x_future = x[C:].copy()                        # the same noise is used again when these frames become current
        x = x[None]; ts = np.linspace(1, 0, s.steps + 1, dtype=np.float32)
        for t, r in zip(ts[:-1], ts[1:]):
            u, new = s.m.dit.run(None, {"x": x, "t": t[None], "r": r[None], "bn": s.cond[None, :T], "spk": s.voice.spk, "timbre_k": s.voice.k,
                                        "timbre_v": s.voice.v, "cache": s.cache, "cache_bias": s.bias})
            x = x - (t - r) * u
        s.cache = new; s.bias = np.concatenate([s.bias[C:], np.zeros(C, np.float32)]); s.cond = s.cond[C:]
        return x[0]

    def vocode(s, x):
        """x [C+4,80]: the finished chunk, then the DiT's estimate of the next 4 frames."""
        C = s.C; s.mel = np.concatenate([s.mel, x[:C]]); w = np.concatenate([s.mel, x[C:]]) if s.guess else s.mel
        w = np.concatenate([w, np.repeat(w[-1:], s.tail, 0)])
        frames = s.m.vocos.run(None, {"mel": w.T[None]})[0][0]
        end = s.context + C - 1 + max(-s.look, 0)        # newest frame we commit to; its centre is the end of this run's audio
        right = min(2, len(w) - s.tail - 1 - end)        # finished or estimated frames beyond it whose windows still reach back
        first = end - (C * HOP + s.fade + max(s.search, 0)) // HOP - 3
        y, norm = np.zeros((end + right - first) * HOP + 640, np.float32), np.zeros((end + right - first) * HOP + 640, np.float32)
        for i in range(first, end + right + 1): y[(i - first) * HOP:][:640] += frames[i]; norm[(i - first) * HOP:][:640] += HANN2
        stop = (end - first) * HOP + 320                 # sample index of that centre
        y = y[:stop] / np.maximum(norm[:stop], 1e-3); s.mel = s.mel[C:]
        start = stop - s.fade - C * HOP; k = s.align(y, start) if s.search > 0 else 0
        s.shifts.append(k); y = y[start - k:stop - k].copy()
        y[:s.fade] = y[:s.fade] * s.up + s.old_tail * (1 - s.up); s.old_tail = y[C * HOP:].copy()
        return y[:C * HOP]

    def align(s, y, start):
        """How many samples earlier (0..search) the new run has to be read so that it continues the old one in phase."""
        a = s.old_tail; best, shift = -np.inf, 0
        for k in range(s.search + 1):
            b = y[start - k:start - k + s.fade]; c = float(a @ b) / np.sqrt(float(b @ b) + 1e-8)
            if c > best: best, shift = c, k
        return shift


def run_file(models, voice, x, block=None, **kw):
    """Feed a file in equal blocks, then silence until its last sample has come out."""
    s = Stream(models, voice, **kw); block = block or models.chunk * HOP
    z = np.concatenate([x, np.zeros(s.latency_samples() + block, np.float32)])
    y = np.concatenate([s.push(z[i:i + block]) for i in range(0, len(z), block)])
    return y[:len(x)], s


if __name__ == "__main__":
    import soundfile as sf
    from dsp import load16
    p = argparse.ArgumentParser(); p.add_argument("out"); p.add_argument("voices"); p.add_argument("--chunk", type=int, default=4); p.add_argument("--steps", type=int, default=2)
    p.add_argument("--look", type=int, default=0); p.add_argument("--history", type=int, default=32); p.add_argument("--context", type=int, default=16)
    p.add_argument("--tail", type=int, default=3); p.add_argument("--threads", type=int, default=1); a = p.parse_args()
    out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True); v = np.load(a.voices); m = Models(a.chunk, a.threads)
    for i, src in enumerate(("Butter", "Antoni", "Andrea", "Blake")):
        x = load16(ROOT / f"testdata/sources/{src}.wav")
        for t in ("p227", "p311", "p276", "p300"):
            y, s = run_file(m, Voice(m, v["spk"][list(v["ids"]).index(t)]), x, steps=a.steps, look=a.look, history=a.history, context=a.context, tail=a.tail, rng=np.random.default_rng(42))
            sf.write(out / f"{src}__{t}.wav", y, 16000, subtype="FLOAT")
    t = np.array(s.times).sum(1) * 1e3
    print(f"latency {s.latency_samples() / 16:.0f} ms + compute; last file p50 {np.median(t):.1f} ms per {a.chunk * 10} ms block")
