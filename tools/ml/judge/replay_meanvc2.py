"""MeanVC 2 live path written from docs/engines/meanvc2.md only, checked against testdata/golden/meanvc2/stream_40 and stream_120."""
import numpy as np, onnxruntime as ort, pathlib
R = pathlib.Path(__file__).resolve().parents[3]; G = R / "testdata/golden/meanvc2"; f32 = np.float32
def S(n):
    o = ort.SessionOptions(); o.intra_op_num_threads = 1; s = ort.InferenceSession(str(R / f"models/onnx/meanvc2/{n}.onnx"), o, providers=["CPUExecutionProvider"]); return lambda **k: s.run(None, k)
fb = np.load(G / "fbank.npz"); print("fbank keys", {k: fb[k].shape for k in fb}); content, vocos = S("content"), S("vocos")
i = np.arange(400); povey = (0.5 - 0.5 * np.cos(2 * np.pi * i / 399)) ** 0.85; ml = lambda f: 1127 * np.log(1 + f / 700); e = np.linspace(ml(20), ml(8000), 82); mb = ml(np.arange(256) * 16000 / 512)
FB = np.stack([np.maximum(0, np.minimum((mb - e[k]) / (e[k + 1] - e[k]), (e[k + 2] - mb) / (e[k + 2] - e[k + 1]))) for k in range(80)])
def frame(x):
    x = x.astype(float) * 32768; x = x - x.mean(); y = x.copy(); y[1:] -= 0.97 * x[:-1]; y[0] = 0.03 * x[0]
    return np.log(np.maximum(FB @ (np.abs(np.fft.rfft(y * povey, 512))[:256] ** 2), 1.1920929e-7)).astype(f32)
for name, C in (("40", 4), ("120", 12)):
    z = np.load(G / f"stream_{name}.npz"); print(name, {k: z[k].shape for k in z}); k = [q for q in z]; x = z["samples"] if "samples" in z else z[k[0]]
    dit, voice = S(f"dit_{name}"), S(f"voice_{name}"); spk = z[[q for q in k if q.startswith("spk") or "embed" in q][0]].reshape(1, 256); tk, tv = voice(spk=spk); N = z[[q for q in k if "noise" in q][0]]
    H, ctxn = 32, 16; att, cnn, off = np.zeros((6, 4, H, 128), f32), np.zeros((6, 1, 256, 8), f32), H; cache, bias = np.zeros((4, 2, 2, 2 * C, 64), f32), np.full(2 * C, -1e9, f32)
    hist = np.full((ctxn, 80), -1, f32); old = np.zeros(160, f32); feats = []; made = 0; queue = []; last = None; used = 0; xfut = None; out = []; shifts = []; win = (0.5 - 0.5 * np.cos(2 * np.pi * np.arange(640) / 640)) ** 2
    pos = 0
    while pos < len(x):
        pos += 160 * C
        while 160 * made + 400 <= min(pos, len(x)): feats.append(frame(x[160 * made:160 * made + 400])); made += 1
        n = C // 4 + (last is None)
        if len(feats) < 4 * n + 3: continue
        bn, att, cnn = content(fbank=np.stack(feats[:4 * n + 3])[None], offset=np.array(off), att_cache=att, cnn_cache=cnn); feats = feats[4 * n:]; off += n
        for b in bn[0]:
            a = b if last is None else last; queue += [a + (b - a) * f32(q) for q in (.25, .5, .75, 1)]; last = b
        fresh = C + 4 if xfut is None else C; nw = N[used:used + fresh]; used += fresh; v = nw if xfut is None else np.concatenate([xfut, nw]); xfut = v[C:].copy(); v = v[None].copy()
        for t, r in ((1, .5), (.5, 0)): u, cn = dit(x=v, t=f32([t]), r=f32([r]), bn=np.stack(queue[:C + 4])[None], spk=spk, timbre_k=tk, timbre_v=tv, cache=cache, cache_bias=bias); v = v - f32(t - r) * u
        cache = cn; bias = np.concatenate([bias[C:], np.zeros(C, f32)]); queue = queue[C:]
        m = np.concatenate([hist, v[0], np.repeat(v[0][-1:], 3, 0)]); hist = np.concatenate([hist, v[0][:C]])[C:]; fr = vocos(mel=m.T[None])[0][0]
        en = ctxn + C - 1; first = en - (160 * C + 360) // 160 - 3; y = np.zeros((en + 2 - first) * 160 + 640); w = y.copy()
        for j in range(first, en + 3): y[(j - first) * 160:][:640] += fr[j]; w[(j - first) * 160:][:640] += win
        stop = (en - first) * 160 + 320; y = (y[:stop] / np.maximum(w[:stop], 1e-3)); st = stop - 160 - 160 * C
        c = [old @ y[st - q:st - q + 160] / np.sqrt((y[st - q:st - q + 160] ** 2).sum() + 1e-8) for q in range(201)]; q = int(np.argmax(c)); shifts.append(q); s = y[st - q:stop - q].copy()
        up = 0.5 - 0.5 * np.cos(np.pi * (np.arange(160) + 0.5) / 160); s[:160] = s[:160] * up + old * (1 - up); out.append(s[:160 * C]); old = s[160 * C:]
    y = np.concatenate(out)[320:]; ref = [z[q] for q in k if z[q].ndim == 1 and len(z[q]) > 1000 and q not in (k[0], "samples")][0]; n = min(len(y), len(ref))
    print(f"stream_{name}: max |error| {np.abs(y[:n] - ref[:n]).max():.2g} over {n} of {len(ref)} samples (peak {np.abs(ref).max():.2f})", {q: bool((np.array(shifts)[:len(z[q])] == z[q][:len(shifts)]).all()) for q in k if "shift" in q})
