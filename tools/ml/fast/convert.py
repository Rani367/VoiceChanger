"""Stream the score set through settings of the fast engine: python convert.py OUTDIR name:key=val,... ...
Six sources x four voices, as the approved 146 ms stream (`approved:` runs that one). prime=1: the engine has heard the last 4 s of the speaker before.
Keys: sizes of engine.py, tracker (fcpe, rmvpe, or dsp: the detector of crates/vc-dsp), q8, thr, floor, hold, kind, snr (pink noise added to the source), parts=onnx (the exported files instead of PyTorch)."""
import hashlib, json, sys
from engine import *
import soundfile as sf, soxr, stream, sweep
SRC = ("Butter", "Antoni", "Andrea", "Blake", "Darius", "english_with_german_accent"); TGT = ("p227", "p311", "p276", "p300")
V = {v["speaker"]: v for v in json.loads((MODELS / "speakers.json").read_text())["voices"]}; MED = json.loads((MODELS / "source_f0.json").read_text()); EMB = np.load(MODELS / "speakers48.npy")


def memo(parts):
    """pitch and content do not depend on the voice: compute them once per source"""
    d = {}
    def wrap(f):
        def g(*a):
            k = (f.__name__,) + tuple(hashlib.blake2b(np.ascontiguousarray(x)[..., :1 << 16].tobytes(), digest_size=16).digest() for x in a)
            if k not in d: d[k] = f(*a)
            r = d[k]; return tuple(q.copy() for q in r) if isinstance(r, (list, tuple)) else r.copy()
        return g
    for n in ("content", "fcpe", "rmvpe"):
        if hasattr(parts, n): setattr(parts, n, wrap(getattr(parts, n)))
    return parts


def noisy(x, snr, seed=5):
    n = len(x); f = np.fft.rfftfreq(n, 1 / 48000); z = np.fft.irfft(np.fft.rfft(np.random.default_rng(seed).standard_normal(n)) / np.sqrt(np.maximum(f, 30)), n)
    return (x + z / z.std() * np.sqrt(np.mean(x ** 2)) * 10 ** (-snr / 20)).astype(np.float32)


if __name__ == "__main__":
    out = pathlib.Path(sys.argv[1])
    for spec in sys.argv[2:]:
        name, kv = spec.split(":"); kv = dict(q.split("=") for q in kv.split(",") if q); kv = {k: v if k in ("tracker", "kind", "parts") else float(v) if k in ("thr", "floor", "snr", "gate") else int(v) for k, v in kv.items()}
        (out / name).mkdir(parents=True, exist_ok=True); snr, prime, old = kv.pop("snr", None), kv.pop("prime", 0), name.startswith("approved"); t0 = time.time()
        if old: m = stream.Models(2); m.fr, m.cv, m.rm = map(sweep.Memo, (m.fr, m.cv, m.rm))
        else:
            size = {k: kv.pop(k) for k in list(kv) if k in SIZES or k in ("kind", "q8")}
            if kv.pop("parts", "") == "onnx": from parts import Onnx; P = memo(Onnx(**size))
            else: P = memo(Torch(**size))
        for s in SRC:
            x = load48(ROOT / f"testdata/sources/{s}.wav"); x = noisy(x, snr) if snr else x
            for t in TGT:
                g, r = EMB[V[t]["id"]], V[t]["median_f0"] / MED[s]
                if old: st = stream.Stream(m, g, r, **kv)
                else:
                    if kv.get("tracker") == "dsp": from pitchlab import tap; f0 = tap([soxr.resample(x, 48000, 16000).astype(np.float32)], delay=1.5)[0]; st = Fast(P, g, r, f0=np.concatenate([f0, np.zeros(400, np.float32)]), **{k: v for k, v in kv.items() if k != "tracker"})
                    else: st = Fast(P, g, r, **kv)
                    if prime: st.prime(x[-4 * 48000:])
                sf.write(out / name / f"{s}__{t}.wav", run(st, x), 48000, subtype="PCM_16")
        print(f"{name}: {st.latency_ms:.0f} ms, {time.time() - t0:.0f} s", flush=True)
