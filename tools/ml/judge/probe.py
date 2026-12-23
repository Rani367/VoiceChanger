"""Black-box causality test: change the input from time t0 on and find the first output sample that differs.
t0 - (that sample's time) is how far ahead the engine really looks; its maximum over block phases is the true algorithmic latency."""
import json, pathlib, sys
import numpy as np
import fair
eng = sys.argv[1]; sys.path.insert(0, str(fair.ML / eng)); src = lambda s: fair.ROOT / f"testdata/sources/{s}.wav"; res = []
def test(name, f, x, other, sr_in, sr_out, block, declared, secs=4):
    x = x[sr_in:sr_in * (1 + secs)]; y0 = f(x); L = []
    for t0 in [2 * sr_in // block * block + d for d in (0, 1, block // 3, block // 2, block - 1)]:
        z = x.copy(); z[t0:] = other[t0:len(z)] * 1.7 + 0.01; y = f(z); k = np.flatnonzero(y != y0)[0]; L.append(1e3 * (t0 / sr_in - k / sr_out))
    print(f"{name}: first change precedes the edit by {min(L):.1f} .. {max(L):.1f} ms, declared {declared:.0f} ms", flush=True)
if eng == "rvc":
    st, C = fair.causal_rvc(); m = st.Models(1); C.target = 200.0; x, o = st.load48(src("Antoni")), st.load48(src("Andrea"))
    for B, R in ((8, 6), (4, 3)): test(f"rvc B={B} R={R} causal pitch", lambda q: st.run(C(m, m.emb[3], 1.0, B, R), q), x, o, 48000, 48000, 480 * B, 10 * (B + R) + 6)
elif eng == "chatterbox":
    import engine, stream as st; e = engine.Engine("mf", "ort", 1); v = engine.load_voice(e, "p276"); x, o = (engine.read(src(s), 16000) for s in ("Antoni", "Andrea"))
    for B, L in ((8, 5), (4, 4)): test(f"chatterbox B={B} L={L}", lambda q: st.run_file(st.Stream(e, v, **{**st.LIVE, "block": B, "look": L}), q), x, o, 16000, 24000, 640 * B, 40 * (B + L))
else:
    import stream as st; from dsp import load16; v = np.load(st.ONNX / "voices_vctk_40.npz")["spk"][0]; v2 = np.load(st.ONNX / "voices_vctk_120.npz")["spk"][0]; x, o = load16(src("Antoni")), load16(src("Andrea"))
    for C, look, sp in ((4, 0, v), (4, -2, v), (12, 0, v2)):
        m = st.Models(C, 1); test(f"meanvc2 C={C} look={look}", lambda q: st.run_file(m, st.Voice(m, sp), q, look=look, rng=np.random.default_rng(1))[0], x, o, 16000, 16000, 160 * C, 10 * C + 105 + 10 * look)
