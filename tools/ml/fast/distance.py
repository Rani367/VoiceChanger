"""How far a setting is from the best this model can do live, and from the stream the user approved: mean log-mel distance in dB, equal noise.
`best` = the approved engine with 400 ms of lookahead and 4 s of window.   python distance.py name:key=val,... ..."""
import sys, pickle, os, json
from engine import *
import librosa, stream
from golden import Replay
from sweep import Memo
from onnxio import SCRATCH
CACHE = SCRATCH / "distance"; CACHE.mkdir(exist_ok=True)
PAIRS = [("Antoni", "p276"), ("Blake", "p311"), ("Darius", "p227"), ("Midlands_Bedfordshire_Dialect", "p300")]; SEC = 7
V = {v["speaker"]: v for v in json.loads((MODELS / "speakers.json").read_text())["voices"]}; MED = json.loads((MODELS / "source_f0.json").read_text()); EMB = np.load(MODELS / "speakers48.npy")
rng = np.random.default_rng(3); Z, W = rng.standard_normal((192, 1200), np.float32), rng.standard_normal(1200 * 480, np.float32)
mel = lambda y: 10 * np.log10(librosa.feature.melspectrogram(y=y, sr=48000, n_fft=1024, hop_length=480, n_mels=80, fmax=12000, power=2.0) + 1e-6)
source = lambda s: load48(ROOT / f"testdata/sources/{s}.wav")[:48000 * SEC]


def reference(s, t, key, **kv):
    p = CACHE / f"{s}__{t}__{key}.npy"
    if not p.exists(): st = stream.Stream(reference.m, EMB[V[t]["id"]], V[t]["median_f0"] / MED[s], **kv); st.rng = Replay(Z, W); np.save(p, run(st, source(s)))
    return np.load(p)


def compare(y, s, t):
    best = mel(reference(s, t, "best", block=8, look=40, window=400, fresh=400, text=400)); app = mel(reference(s, t, "approved")); m = mel(y); loud = best.max(0) > best.max() - 45
    k = np.arange(len(loud)); return [np.abs(a - b).mean(0)[w].mean() for w in (loud, loud & (k < 200), loud & (k >= 200)) for a, b in ((m, best), (m, app), (app, best))]


def parse(q): return {k: v if k in ("tracker", "kind") else float(v) if k in ("thr", "floor", "noise") else int(v) for k, v in (x.split("=") for x in q.split(",") if x)}


if __name__ == "__main__":
    reference.m = stream.Models(1); pairs = PAIRS
    if sys.argv[1] == "--quick": pairs = PAIRS[:2]; del sys.argv[1]
    for spec in sys.argv[1:]:
        name, kv = spec.split(":"); kv = parse(kv); size = {k: kv.pop(k) for k in list(kv) if k in SIZES or k == "kind"}; parts = Torch(**size); r = []
        for s, t in pairs: st = Fast(parts, EMB[V[t]["id"]], V[t]["median_f0"] / MED[s], **kv); st.rng = Replay(Z, W); r.append(compare(run(st, source(s)), s, t))
        r = np.array(r).mean(0); print(f"{name:22} {st.latency_ms:.0f} ms   to best {r[0]:.2f} (approved {r[2]:.2f})   to approved {r[1]:.2f} | first 2 s {r[3]:.2f} ({r[5]:.2f})   later {r[6]:.2f} ({r[8]:.2f})", flush=True)
