"""The fast engine written again from docs/engines/speed.md (step numbers are the document's) without engine.py, checked against the golden streams.
Decimator, pitch tokens, excitation and gate are rvc.md's and come from ../rvc/dsp.py, which has golden vectors of its own.   python replay_fast.py [stream ...]"""
import pathlib, sys
import numpy as np, onnxruntime as ort
sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rvc")); import dsp
M = pathlib.Path(__file__).resolve().parents[3] / "models/onnx/rvc-fast"; f32 = np.float32
def graph(n):
    o = ort.SessionOptions(); o.intra_op_num_threads = 1; s = ort.InferenceSession(str(M / f"{n}.onnx"), o, providers=["CPUExecutionProvider"]); return lambda **k: s.run(None, k)


def replay(name):
    z = np.load(M / f"golden/{name}.npz"); B, R, N, A, P, C, D, Q, F = map(int, z["sizes"]); S = B // 2; tag = f"{B}_{R}"; t = np.load(M / "golden/fcpe.npz"); q = np.load(M / "quiet.npz")
    front, fcpe, content, latent, decoder = map(graph, (f"front_{B}", "fcpe", f"content_{tag}", f"latent_{tag}", f"decoder_{tag}"))
    rows = lambda k, n, ax=0: np.repeat(q[k], n, ax); feats, old, mid, phone, cache, ctx = rows("feats", 64 + A), rows("kv", C, 2), rows("kv", A - N - S, 2), rows("phone", A), rows("text", D, 2), q["ctx"]; dctx = np.zeros((1, 118134), f32); seen = 50
    audio, dec, gate = np.zeros(48000, f32), dsp.Decimator(), dsp.Gate(float(z["gate_db"])); count, acc = 3200.0, np.load(M / "front_prior.npy") * f32(3200); decay = np.exp(-0.01 * B / 4.0); f0 = np.zeros(2 * A, f32); zn, wn = np.zeros((192, B + R), f32), np.zeros(480 * (B + R), f32); level = phase = 0.0; still = i = j = 0; x = z["input"]; pre = 0
    if "prime" in z: x = np.concatenate([z["prime"][:len(z["prime"]) // (480 * B) * 480 * B], np.zeros(56 // B * 480 * B, f32), x]); pre = (len(x) - len(z["input"])) // (480 * B)
    worst = 0
    for b in range(len(x) // (480 * B)):
        k = b - pre; new = k >= int(z["switch_block"]) >= 0; g, ratio = z["g1" if new else "g0"].reshape(1, 256, 1), z["ratio"][int(new)]
        audio = np.concatenate([audio, dec.push(x[b * 480 * B:(b + 1) * 480 * B])])[-48000:]; grid = 48000 - 80; zn = np.concatenate([zn, z["znoise"][:, b * B:(b + 1) * B]], 1)[:, B:]; wn = np.concatenate([wn, z["wnoise"][b * 480 * B:(b + 1) * 480 * B]])[480 * B:]  # 1
        e = (audio.reshape(-1, 160)[-B - 1:] ** 2).mean(1); still = still + B if 10 * np.log10(e.max() + 1e-30) <= float(z["gate_db"]) else 0                                                    # 2
        if still >= int(z["hold"]): out = np.zeros(480 * B, f32)
        else:
            y = np.concatenate([audio[grid - 160 * (F - 1) - 512:], np.zeros(432, f32)]); level = max(np.sqrt(np.mean(y ** 2)), 0.97 * level)                                                 # 3
            mel = np.stack([t["filters"] @ np.sqrt(np.abs(np.fft.rfft(y[160 * n:160 * n + 1024] * t["hann"])) ** 2 + 1e-9) for n in range(F)]); mel = np.log(np.maximum(np.sqrt(mel ** 2 + (level * 10 ** (-24 / 20) * t["pink"]) ** 2), 1e-5)); hz = []
            for r in fcpe(mel=mel[None].astype(f32))[0][0]: c = np.clip(r.argmax() + np.arange(-4, 5), 0, 359); hz.append(10 * 2 ** ((r[c].astype(float) * t["cents"][c]).sum() / r[c].astype(float).sum() / 1200) if r.max() > 0.05 else 0.0)
            f0 = np.concatenate([f0[B:], np.zeros(B, f32)]); f0[-28:] = hz[3:31]; h = (f0 * f32(ratio)).astype(f32)
            fe, acc = front(audio=audio[None, grid - 160 * B:], acc=acc * f32(decay), count=np.array(count * decay, f32)); count = count * decay + 32 * B; feats = np.concatenate([feats[S:], fe[0, :S]])  # 4
            ph, fresh = content(feats=np.concatenate([feats, fe[0, S:S + 1]] + [fe[0, S + 1:S + 2]] * (P - 1))[None], old=old, mid=mid); old[:, :, i:i + S] = fresh[:, :, :S]; i = (i + S) % C; mid[:, :, j:j + S] = fresh[:, :, S:]; j = (j + S) % (A - N - S)
            phone = np.concatenate([phone[S:], phone[:S]]); phone[:S] = ph[0, :S]; phone[A - N:] = ph[0, S:S + N]
            lat, cache, ctx = latent(phone=np.repeat(np.concatenate([phone, ph[0, S + N:]]), 2, 0)[None], pitch=np.concatenate([dsp.coarse(h), np.ones(2 * P, np.int64)])[None], g=g, noise=np.concatenate([zn * f32(.5), np.zeros((192, Q), f32)], 1)[None], cache=cache, ctx=ctx, seen=np.array(seen, f32)); seen = min(seen + B, D)  # 5
            src, p = dsp.excitation(h[-(B + R):], 480, 48000, phase, wn); phase = p[B]; y, dctx = decoder(z=lat, source=src[None], g=g, ctx=dctx)                                              # 6
            out = gate((audio[grid - 160 * (B + R + 1):grid - 160 * (R - 1)].reshape(-1, 160) ** 2).mean(1), y[0])
        if k >= 0: worst = max(worst, np.abs(out - z["output"][k]).max())
    print(f"{name}: largest difference {worst:.1e} (peak {np.abs(z['output']).max():.2f})")


for n in sys.argv[1:] or ("stream_8_6", "stream_primed_8_6", "stream_4_3"): replay(n)
