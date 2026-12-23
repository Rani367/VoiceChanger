"""Chatterbox S3Gen voice conversion: shared parts and the offline (file) converter.

usage: engine.py OUTDIR [--backend ort|cpu|mps] [--mode mf|std] [--steps N] [--cfg 0.7] [--prompt SECONDS] [--seed 0]
converts the 16 test pairs. `Engine` runs the same algorithm on ONNX Runtime or PyTorch.
"""
import argparse, pathlib, time
import numpy as np, soundfile as sf
from resample import resample

ROOT = pathlib.Path(__file__).resolve().parents[3]
ONNX = ROOT / "models/onnx/chatterbox"
SOURCES, TARGETS = ("Butter", "Antoni", "Andrea", "Blake"), ("p227", "p311", "p276", "p300")
TOK16, MEL24, TOK24 = 640, 480, 960  # samples per token (40 ms) and per mel frame (20 ms)
FADE = np.concatenate([np.zeros(480), (np.cos(np.linspace(np.pi, 0, 480)) + 1) / 2]).astype(np.float32)


SILENCE = 4299  # the token that upstream's text-to-speech uses for silence


def levels(wav16):
    """dBFS of each 40 ms token"""
    return 10 * np.log10((wav16.reshape(-1, TOK16).astype(np.float64) ** 2).mean(1) + 1e-18)


def quiet(lv, hist):
    """True where a token holds no speech. lv: levels to judge; hist: levels to learn from (the last 10 s live, the whole file offline).
    Without this the decoder, which cannot see loudness in the tokens, turns room noise in pauses into loud noise."""
    floor = np.convolve(hist, np.ones(5) / 5, "valid").min() if len(hist) >= 5 else hist.min()
    thr = max(-65.0, min(floor + 9.0, max(hist.max(), -28.0) - 22.0))
    v = np.pad(lv > thr, 2)
    return ~(v[:-4] | v[1:-3] | v[2:-2] | v[3:-1] | v[4:])       # speech within two tokens either way keeps a token


def read(path, sr):
    x, r = sf.read(path, dtype="float32", always_2d=True)
    return resample(x.mean(1), r, sr)


class Engine:
    def __init__(s, mode="mf", backend="ort", threads=3, models=ONNX, cache=True, enc=25, gate=True):
        s.mode, s.backend = mode, backend
        s.load = s._ort if backend == "ort" else s._torch
        s.threads, s.models, s.nets, s.cache, s.enc, s.gate = threads, models, {}, cache, enc, gate

    def run(s, name, *a):
        if name not in s.nets: s.nets[name] = s.load(name)
        return s.nets[name](*a)

    def tokens(s, wav16, peak=-10.0):
        """wav16 [N] -> tokens [1,N/640], loudest log10 mel power"""
        t, top = s.run("tokenizer", wav16[None], np.array([peak], np.float32)); return t, float(top[0])

    def _ort(s, name):
        import onnxruntime as ort
        o = ort.SessionOptions(); o.intra_op_num_threads = s.threads
        q = ort.InferenceSession(str(s.models / f"{name}.onnx"), o, providers=["CPUExecutionProvider"])
        names = [i.name for i in q.get_inputs()]
        def f(*a):
            r = q.run(None, dict(zip(names, a))); return r if len(r) > 1 else r[0]
        return f

    def _torch(s, name):
        import torch, net, weights
        torch.set_num_threads(s.threads)
        sd = weights.state("mf" if name.endswith("_mf") else "std")
        m = dict(tokenizer=lambda: net.Tokenizer(sd), prompt_mel=net.PromptMel, vocoder=lambda: net.Hift(sd),
                 speaker=lambda: net.Speaker(sd, weights.official("std").speaker_encoder),
                 encoder=lambda: net.FlowEncoder(sd), estimator=lambda: net.Estimator(sd, s.mode == "mf"),
                 prompt=lambda: net.Prompt(net.Estimator(sd, True)), cached=lambda: net.Cached(net.Estimator(sd, True)))[name.removesuffix("_std").removesuffix("_mf")]().eval().to(s.backend)
        def f(*a):
            with torch.inference_mode(): r = m(*(x if torch.is_tensor(x) else torch.from_numpy(np.asarray(x)).to(s.backend) for x in a))
            if name == "prompt_mf": return r[0].cpu().numpy(), *r[1:]    # leave the stored state on the device
            return [x.cpu().numpy() for x in r] if isinstance(r, tuple) else r.cpu().numpy()
        return f

    # ------------------------------------------------------------ voice = everything the decoder needs to know about a target
    def voice(s, wav24, wav16, seconds=10.0):
        """prompt tokens [1,P], prompt mel [1,80,2P], x-vector [1,192]"""
        n = min(int(seconds * 25), len(wav24) // TOK24, len(wav16) // TOK16)
        xv = s.run("speaker", wav16[None, :160000])
        return dict(tokens=s.tokens(wav16[:n * TOK16])[0], mel=s.run("prompt_mel", wav24[None, :n * TOK24]), xvector=xv)

    def prefix(s, voice, steps):
        """Mean-flow over the prompt alone. Returns the state later frames need, one (t, r, keys, values, conv) per step."""
        P = voice["mel"].shape[2]; x, out = prompt_noise(P), []
        mu, spk = s.run("encoder_mf", voice["tokens"], voice["xvector"])
        ts = np.linspace(0, 1, steps + 1, dtype=np.float32)
        for t, r in zip(ts, ts[1:]):
            v, *state = s.run("prompt_mf", x, mu, spk, voice["mel"], t[None], r[None]); x = x + (r - t) * v
            out.append((t[None], r[None], *state))
        return out

    def flow(s, tokens, voice, noise, steps, cfg=0.7, tail=0, past=None):
        """source tokens [1,T], noise [1,80,2T] -> mel [1,80,2T-tail]. The prompt part of the noise is drawn from a fixed seed."""
        P = voice["mel"].shape[2]
        if s.cache and s.mode == "mf":                                           # mean-flow with the prompt handled once per voice
            if len(voice.setdefault("prefix", [])) != steps: voice["prefix"] = s.prefix(voice, steps)
            k = min(s.enc, P // 2)                               # the token encoder still sees the prompt's last k tokens
            mu, spk = s.run("encoder_mf", np.concatenate([voice["tokens"][:, P // 2 - k:], tokens], 1), voice["xvector"])
            mu = mu[..., 2 * k:mu.shape[2] - tail]; x, cond = noise[..., :mu.shape[2]], np.zeros_like(mu)
            if past is not None: cond[..., :past.shape[2]] = past
            for t, r, *state in voice["prefix"]: x = x + (r - t) * s.run("cached_mf", x, mu, spk, cond, t, r, *state)
            return x
        mu, spk = s.run(f"encoder_{s.mode}", np.concatenate([voice["tokens"], tokens], 1), voice["xvector"])
        mu = mu[..., :mu.shape[2] - tail]
        x = np.concatenate([prompt_noise(P), noise[..., :mu.shape[2] - P]], 2)
        cond = np.zeros_like(mu); cond[..., :P] = voice["mel"]
        if past is not None: cond[..., P:P + past.shape[2]] = past
        if s.mode == "mf":
            ts = np.linspace(0, 1, steps + 1, dtype=np.float32)
            for t, r in zip(ts, ts[1:]): x = x + (r - t) * s.run("estimator_mf", x, mu, spk, cond, t[None], r[None])
        else:
            ts = (1 - np.cos(np.linspace(0, 1, steps + 1) * 0.5 * np.pi)).astype(np.float32)
            two = lambda a: np.concatenate([a, np.zeros_like(a)])
            mu, spk, cond = two(mu), two(spk), two(cond)
            for t, r in zip(ts, ts[1:]):
                v = s.run("estimator_std", np.concatenate([x, x]), mu, spk, cond, np.array([t, t], np.float32))
                x = x + (r - t) * ((1 + cfg) * v[:1] - cfg * v[1:])
        return x[..., P:]

    def tokens_long(s, wav16):
        """Whole-file tokens from 30 s windows that overlap by 4 s (upstream keeps the middle), all with the file's own peak."""
        W, H = 750, 650; n = len(wav16) // TOK16
        starts = range(0, max(1, n - (W - H)), H); part = [wav16[a * TOK16:(a + W) * TOK16] for a in starts]
        got = [s.tokens(p) for p in part]; peak = max(top for _, top in got); out = []
        for i, (p, (t, top)) in enumerate(zip(part, got)):
            if top < peak: t = s.tokens(p, peak)[0]
            out.append(t[:, (W - H) // 2 if i else 0:t.shape[1] - ((W - H) // 2 if i < len(part) - 1 else 0)])
        t = np.concatenate(out, 1)
        if s.gate: lv = levels(wav16); t[0, quiet(lv, lv)] = SILENCE
        return t

    def vocode(s, mel, hop=96, V=16):
        """mel [1,80,T] -> wav [480T], in pieces with V frames of margin. The network reaches 12 frames, so this equals one big run."""
        T, out = mel.shape[2], []
        for a in range(0, T, hop):
            l = max(0, a - V); out.append(s.run("vocoder", mel[..., l:a + hop + V])[0][(a - l) * MEL24:(min(T, a + hop) - l) * MEL24])
        return np.concatenate(out)

    def convert(s, wav16, voice, steps, cfg=0.7, seed=0, block=None, ctx=25, look=25):
        """Any length, bounded memory: yields 24 kHz audio in pieces, 960 samples per input token.
        Files up to block+look tokens run in one pass. Longer ones: each pass decodes [voice | ctx | block | look],
        where ctx is conditioned on the mel already produced, so there is nothing to crossfade.
        Short blocks stay closer to the target voice: similarity 0.67 at 2 s against 0.60 at 15 s on 40 s files, same naturalness.
        The std mode has no prompt cache, so there each pass is long to keep the repeated prompt affordable."""
        block = block or (50 if s.mode == "mf" and s.cache else 375)
        n = -(-len(wav16) // TOK16); wav16 = np.pad(wav16, (0, n * TOK16 - len(wav16)))
        tok = s.tokens_long(wav16); rng = np.random.default_rng(seed); noise = np.zeros((1, 0, 80), np.float32)
        past, wait, V, a, c, h = np.zeros((1, 80, 0), np.float32), np.zeros((1, 80, 0), np.float32), 16, 0, 0, 0
        while a < n:
            b = n if n - a <= block + look else a + block           # this pass finishes tokens [a, b)
            z = min(n, b + look); last = b == n
            noise = np.concatenate([noise, rng.standard_normal((1, 2 * (z - a + c) - noise.shape[1], 80), np.float32)], 1)
            mel = s.flow(tok[:, a - c:z], voice, noise.transpose(0, 2, 1), steps, cfg, 0 if last else 6, past)
            mel = mel[..., 2 * c:2 * (c + b - a)]                   # drop the context and the provisional lookahead
            past = np.concatenate([past, mel], 2)[..., -2 * ctx:]
            # The vocoder reaches 12 frames either way. Hold back V finished frames so that every sample is made with final
            # mel on both sides: the audio is then the same as vocoding the whole file at once.
            wait = np.concatenate([wait, mel], 2); done = wait.shape[2] if last else wait.shape[2] - V
            y = s.vocode(wait)[h * MEL24:done * MEL24].copy()
            if a == 0: y[:960] *= FADE[:len(y)]
            yield y
            c2 = min(ctx, b); noise = noise[:, 2 * (b - c2 - a + c):]
            h = min(V, done); wait = wait[..., done - h:]
            a, c = b, c2


_noise = np.random.default_rng(1234).standard_normal((1, 500, 80), np.float32).transpose(0, 2, 1)
def prompt_noise(P): return _noise[..., :P]


def load_voice(e, name, seconds=10.0):
    p = ROOT / f"models/voices/vctk/{name}_023.wav"
    w24 = read(p, 24000)[:240000]
    return e.voice(w24, read(p, 16000)[:160000], seconds)


def main():
    a = argparse.ArgumentParser(); a.add_argument("out"); a.add_argument("--backend", default="ort"); a.add_argument("--mode", default="mf")
    a.add_argument("--steps", type=int); a.add_argument("--cfg", type=float, default=0.7); a.add_argument("--prompt", type=float, default=10.0); a.add_argument("--seed", type=int, default=0)
    a.add_argument("--nocache", action="store_true", help="mf: one pass over prompt and speech, as upstream does"); a.add_argument("--enc", type=int, default=25); a.add_argument("--nogate", action="store_true")
    a = a.parse_args(); out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True)
    steps = a.steps or (2 if a.mode == "mf" else 10)
    e = Engine(a.mode, a.backend, cache=not a.nocache, enc=a.enc, gate=not a.nogate); voices = {t: load_voice(e, t, a.prompt) for t in TARGETS}; dt = []
    for s in SOURCES:
        w = read(ROOT / f"testdata/sources/{s}.wav", 16000)
        for t in TARGETS:
            t0 = time.perf_counter(); y = np.concatenate(list(e.convert(w, voices[t], steps, a.cfg, a.seed))); dt.append(time.perf_counter() - t0)
            sf.write(out / f"{s}__{t}.wav", y, 24000, subtype="PCM_16")
    print(f"{a.mode} {steps} steps on {a.backend}: median {np.median(dt):.2f} s per {len(y) / 24000:.0f} s file")


if __name__ == "__main__": main()
