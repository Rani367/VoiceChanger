"""Fair streaming runs. usage: fair.py ENGINE OUTDIR [--sources a,b] [--targets p227,..] [--half] [key=value ...]
rvc        pitch ratio from a running median of the frames received so far (the author used the whole file's median: --profile restores that)
chatterbox --half makes the voice from the first half of the clip only, so that the second half can serve as an unseen reference
meanvc2    --half needs voices fitted on the first half: voices=FILE.npz"""
import argparse, json, pathlib, sys
import numpy as np, soundfile as sf
HERE = pathlib.Path(__file__).resolve(); ROOT = HERE.parents[3]; ML = HERE.parents[1]
A = argparse.ArgumentParser(); A.add_argument("engine"); A.add_argument("out"); A.add_argument("--sources", default="Butter,Antoni,Andrea,Blake"); A.add_argument("--targets", default="p227,p311,p276,p300")
A.add_argument("--half", action="store_true"); A.add_argument("--profile", action="store_true"); A.add_argument("kv", nargs="*")


def causal_rvc():
    import stream
    class Causal(stream.Stream):
        """`ratio` is read inside push() after the newest pitch frames arrived: exactly what a live app knows at that moment."""
        target, start = None, 160.0
        def __init__(s, *a, **k): s.seen = []; super().__init__(*a, **k)
        @property
        def ratio(s):
            new = s.f0[-s.B:]; s.seen += [v for v in new if v > 0]
            m = np.exp(np.median(np.log(s.seen[-3000:]))) if len(s.seen) >= 5 else s.start
            return float(s.target / m)
        @ratio.setter
        def ratio(s, v): pass
    return stream, Causal


def main():
    a = A.parse_args(); sys.path.insert(0, str(ML / a.engine)); out = pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True)
    kv = dict(q.split("=") for q in a.kv); voices = kv.pop("voices", None); kv = {k: float(v) if "." in v else int(v) for k, v in kv.items()}; S, T = a.sources.split(","), a.targets.split(",")
    src = lambda s: ROOT / f"testdata/sources/{s}.wav"
    if a.engine == "rvc":
        st, Causal = causal_rvc(); m = st.Models(1); V = {v["speaker"]: v for v in json.loads((st.MODELS / "speakers.json").read_text())["voices"]}; med = json.loads((st.MODELS / "source_f0.json").read_text())
        for s in S:
            x = st.load48(src(s))
            for t in T:
                if a.profile: q = st.Stream(m, m.emb[V[t]["id"]], V[t]["median_f0"] / med[s], **kv)
                else: Causal.target = V[t]["median_f0"]; q = Causal(m, m.emb[V[t]["id"]], 1.0, **kv)
                sf.write(out / f"{s}__{t}.wav", st.run(q, x), 48000, subtype="PCM_16")
    elif a.engine == "chatterbox":
        import engine, stream as st; e = engine.Engine("mf", "ort", 1)
        def voice(t):
            p = ROOT / f"models/voices/vctk/{t}_023.wav"; w24, w16 = engine.read(p, 24000), engine.read(p, 16000)
            if a.half: w24, w16 = w24[:len(w24) // 2], w16[:len(w16) // 2]
            return e.voice(w24[:240000], w16[:160000], 10.0)
        vs = {t: voice(t) for t in T}
        for s in S:
            w = engine.read(src(s), 16000)
            for t in T: sf.write(out / f"{s}__{t}.wav", st.run_file(st.Stream(e, vs[t], **{**st.LIVE, **kv}), w), 24000, subtype="PCM_16")
    else:
        import stream as st; from dsp import load16; m = st.Models(kv.pop("chunk", 4), 1); v = np.load(voices or st.ONNX / "voices_vctk_40.npz")
        for s in S:
            x = load16(src(s))
            for t in T: sf.write(out / f"{s}__{t}.wav", st.run_file(m, st.Voice(m, v["spk"][list(v["ids"]).index(t)]), x, rng=np.random.default_rng(42), **kv)[0], 16000, subtype="FLOAT")


if __name__ == "__main__": main()
