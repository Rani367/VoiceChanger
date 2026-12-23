"""RVC live path written from docs/engines/rvc.md only (step numbers are the doc's), checked against testdata/golden/rvc/stream.npz and the step vectors."""
import numpy as np, onnxruntime as ort, pathlib
R = pathlib.Path(__file__).resolve().parents[3]; G = R / "testdata/golden/rvc"
def S(n):
    o = ort.SessionOptions(); o.intra_op_num_threads = 1; s = ort.InferenceSession(str(R / f"models/onnx/rvc/{n}.onnx"), o, providers=["CPUExecutionProvider"]); return lambda **k: s.run(None, k)
front, content, rmvpe, latent, decoder = map(S, ("front", "content", "rmvpe", "latent48", "decoder48"))
f32 = np.float32; z = {k: v.squeeze() for k, v in np.load(G / "stream.npz").items()}; B, L, X, W, U, T, F = map(int, z["settings"])
n = np.arange(97) - 48; fir = 2 * 7600 / 48000 * np.sinc(2 * 7600 / 48000 * n) * np.kaiser(97, 8.0); fir = (fir / fir.sum()).astype(f32)
hann = 0.5 - 0.5 * np.cos(2 * np.pi * np.arange(1024) / 1024); mm = np.load(G / "mel.npz"); MEL = mm["filters"]
print("fir vs golden", np.abs(fir - np.load(G / "decimator.npz")["fir"]).max(), "mel matrix shape", MEL.shape)
def f0dec(sal):
    out = []
    for row in sal:
        c = int(row.argmax())
        if row[c] <= 0.03: out.append(0.0); continue
        i = np.arange(max(0, c - 4), min(359, c + 4) + 1); w = row[i].astype(float); cents = (w * (20 * i + 1997.3794084376191)).sum() / w.sum(); out.append(10 * 2 ** (cents / 1200))
    return np.array(out)
m0, m1 = 1127 * np.log(1 + 50 / 700), 1127 * np.log(1 + 1100 / 700)
P = lambda hz: np.rint(np.clip((1127 * np.log(1 + hz / 700) - m0) * 254 / (m1 - m0) + 1, 1, 255)).astype(np.int64)
dh = np.zeros(96, f32); audio = np.zeros(48000, f32); feats = phone = None; count = 3200.0; acc = np.load(R / "models/onnx/rvc/front_prior.npy") * f32(3200); f0 = np.zeros(T)
zn = np.zeros((192, 24 + B + L), f32); wn = np.zeros(480 * (B + L), f32); phase = 0.0; ctx = np.zeros((1, 53492), f32); tail = np.zeros(480 * X, f32); gdb, cnt = -80.0, 0
g, ratio = z["g0"], float(z["ratio"][0]); scale = f32(z["noise_scale"]); thr = float(z["gate_db"]); errs = []; ferr = 0
for b in range(len(z["output"])):
    if b == int(z["switch_block"]): g, ratio = z["g1"], float(z["ratio"][1])
    x = np.concatenate([dh, z["input"][b * 480 * B:(b + 1) * 480 * B]]); dh = x[-96:]                                        # 1
    new = np.array([x[96 + 3 * k - 96:96 + 3 * k + 1] @ fir[::-1] for k in range(160 * B)], f32); audio = np.concatenate([audio, new])[-48000:]; end = len(audio); grid = end - 80
    y = np.concatenate([audio[grid - 160 * 31 - 512:end], np.zeros(432, f32)]); assert len(y) == 5984                         # 2
    mag = np.abs(np.fft.rfft(np.stack([y[160 * k:160 * k + 1024] * hann for k in range(32)]), axis=1)); mel = np.log(np.maximum(MEL @ mag.T, 1e-5)).astype(f32)
    r = f0dec(rmvpe(mel=mel[None])[0][0]); f0 = np.concatenate([f0[B:], np.zeros(B)]); f0[-28:] = r[3:31]; ferr = max(ferr, np.abs(f0 - z["f0"][b]).max())
    hz = f0 * ratio; pitch = P(hz)                                                                                           # 3
    d = np.exp(-0.01 * B / 4.0); fo, acc = front(audio=audio[None, grid - 160 * B:end], acc=(acc * d).astype(f32), count=np.array(count * d, f32)); count = count * d + 32 * B   # 4
    edge, silence = fo[:, B // 2:B // 2 + 1], fo[:, B // 2 + 1:B // 2 + 2]
    if feats is None: feats = np.repeat(silence, W // 2, 1)
    feats = np.concatenate([feats[:, B // 2:], fo[:, :B // 2]], 1)
    c = content(feats=np.concatenate([feats, edge] + [silence] * 9, 1))[0]                                                    # 5
    if phone is None: phone = np.repeat(c[:, W // 4:W // 4 + 1], T // 2, 1)
    phone = np.concatenate([phone[:, B // 2:], np.zeros((1, B // 2, 768), f32)], 1); phone[:, T // 2 - U // 2:] = c[:, W // 2 - U // 2:W // 2]
    ph = np.repeat(np.concatenate([phone, c[:, W // 2:]], 1), 2, 1)
    zn = np.concatenate([zn[:, B:], z["znoise"][:, b * B:(b + 1) * B]], 1)                                                    # 6
    lat = latent(phone=ph, pitch=np.concatenate([pitch, np.ones(20, np.int64)])[None], g=g.reshape(1, 256, 1), noise=np.concatenate([zn * scale, np.zeros((192, 20), f32)], 1)[None], flow_head=np.array(T - (24 + B + L)))[0][:, :B + L]
    wn = np.concatenate([wn[480 * B:], z["wnoise"][b * 480 * B:(b + 1) * 480 * B]]); src = []; p = phase                      # 7
    for i, h in enumerate(hz[-(B + L):]):
        if i == B: phase = p % 1.0
        q = wn[480 * i:480 * i + 480]; src.append(0.1 * np.sin(2 * np.pi * (p + h / 48000 * np.arange(1, 481))) + 0.003 * q if h > 0 else q * 0.1 / 3); p += h / 100
    y, ctx = decoder(z=lat, source=np.concatenate(src).astype(f32)[None], g=g.reshape(1, 256, 1), ctx=ctx, advance=np.array(B)); y = y[0].copy()                       # 8
    a = np.pi / 2 * (np.arange(480 * X) + 0.5) / (480 * X); y[:480 * X] = y[:480 * X] * np.sin(a) ** 2 + tail * np.cos(a) ** 2; tail = y[480 * B:480 * (B + X)].copy()        # 9
    e = (audio[grid - 160 * (B + L + 1):grid - 160 * (L - 1)].reshape(B + 2, 160) ** 2).mean(1); out = y[:480 * B].copy(); prev = 10 ** (gdb / 20) if b else 10 ** (-80 / 20)  # 10
    for i in range(B):
        v = min(0, max(-80, 2 * (10 * np.log10(max(e[i:i + 3].max(), 1e-12)) - thr)))
        if v >= gdb: gdb, cnt = v, 15
        elif cnt > 0: cnt -= 1
        else: gdb = max(v, gdb - 3)
        now = 10 ** (gdb / 20); out[480 * i:480 * i + 480] *= prev + (now - prev) * np.arange(1, 481) / 480; prev = now
    errs.append(np.abs(out - z["output"][b]).max())
print(f"stream: max |f0 error| {ferr:.2g} Hz, max |audio error| {max(errs):.2g} (peak {np.abs(z['output']).max():.2f}), first bad block", next((i for i, e in enumerate(errs) if e > 1e-3), None))
