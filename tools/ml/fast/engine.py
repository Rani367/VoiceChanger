"""The fast live engine, block by block: the signal path of ../rvc/stream.py with the repeated work taken out. Reference for the Rust port.

Settings, in 10 ms frames unless noted
  B block, R lookahead          as before: algorithmic latency = 10 (B+R) + 6 ms
  N, A, P, C  (20 ms tokens)    ContentVec computes the newest N tokens each step, and the S = B/2 tokens of age A a second and last time; P silent tokens follow;
                                it looks at C finished tokens through their cached keys and values
  D                             frames of cached past in the text encoder, which computes the newest 2A frames again
  Q                             silent frames after the lookahead in the flow
  hold                          after this many silent frames the engine stands still until sound returns: no work, and the caches keep speech, not silence
  F                             frames the pitch network sees
"""
import collections, pathlib, sys, time
import numpy as np
sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rvc")); sys.path.insert(0, str(pathlib.Path(__file__).parent))
import dsp, fcpe
from stream import MODELS, ROOT, TAIL, load48, run  # noqa: F401  (run and load48 are for callers)
SIZES = dict(B=8, R=6, N=8, A=24, P=6, C=80, D=180, Q=8, F=32)


class Fast:
    """parts: front(audio, acc, count), content(feats, old, mid), latent(phone, pitch, g, noise, cache, ctx, seen), decoder(z, source, g, ctx), fcpe or rmvpe(log mel); or voice(...) in place of content, latent and decoder"""
    def __init__(s, parts, g, ratio, tracker="fcpe", thr=0.05, floor=-24.0, norm=4.0, noise=0.5, gate=-60.0, hold=50, seed=0, f0=None):
        s.p, s.g, s.ratio, s.tracker, s.thr, s.floor, s.scale, s.given = parts, np.asarray(g, np.float32), ratio, tracker, thr, floor, np.float32(noise), f0
        for k, v in parts.size.items(): setattr(s, k, v)
        B, R, F = s.B, s.R, s.F; s.S = B // 2; assert B % 2 == 0 and 2 * s.N >= B + R and F >= B + R + 4 and s.C % s.S == 0 and (s.A - s.N) % s.S == 0 and s.A - s.N > s.S
        s.rng = np.random.default_rng(seed); s.dec = dsp.Decimator(); s.audio = np.zeros(160 * max(B + R + 1, F - 1) + 512 + TAIL, np.float32)
        s.feats, s.count, s.decay = parts.quiet_feats(64 + s.A), 3200.0, float(np.exp(-0.01 * B / norm)); s.acc = parts.prior * np.float32(s.count)
        s.old, s.mid, s.i, s.j = parts.quiet_kv(s.C), parts.quiet_kv(s.A - s.N - s.S), 0, 0; s.phone = parts.quiet_phone(s.A); s.lc, s.lx = parts.quiet_text(s.D); s.states = parts.states() if hasattr(parts, "voice") else None
        s.f0 = np.zeros(2 * s.A, np.float32); s.znoise = np.zeros((192, B + R), np.float32); s.wnoise = np.zeros((B + R) * 480, np.float32); s.level = 0.0
        s.phase = 0.0; s.ctx = np.zeros((1, parts.dec_ctx), np.float32); s.gate = dsp.Gate(gate); s.t = collections.defaultdict(list); s.f0_log = []; s.hold, s.still, s.thr_e, s.seen = hold, 0, 10 ** (gate / 10), 50; s.latency_ms = 10 * (B + R) + TAIL / 16 + 1; s.k = 0

    def pitch(s, a):
        """Hz of the newest F frames, the last one centred on the end of the frame grid"""
        y = a[len(a) - TAIL - 160 * (s.F - 1) - 512:]; y = np.concatenate([y, np.zeros(512 - TAIL, np.float32)])
        if s.tracker == "rmvpe": return dsp.decode_f0(s.p.rmvpe(dsp.log_mel(y)))
        s.level = max(float(np.sqrt(np.mean(y ** 2))), s.level * 0.97)  # loudness of recent speech: sets the noise floor that keeps FCPE steady
        return fcpe.decode(s.p.fcpe(fcpe.log_mel(y, s.level * 10 ** (s.floor / 20))), s.thr)

    def push(s, x48):
        """480 B samples in at 48 kHz, the same number out"""
        t = [time.perf_counter()]; tick = lambda: t.append(time.perf_counter()); B, R, S, A, N, P, g = s.B, s.R, s.S, s.A, s.N, s.P, s.g.reshape(1, 256, 1); s.audio = np.concatenate([s.audio[160 * B:], s.dec.push(x48)]); a = s.audio; end = len(a) - TAIL
        s.znoise = np.concatenate([s.znoise[:, B:], s.rng.standard_normal((192, B), np.float32)], 1); s.wnoise = np.concatenate([s.wnoise[480 * B:], s.rng.standard_normal(480 * B, np.float32)])  # noise belongs to absolute frames
        # nothing but silence: stand still
        e = (a[len(a) // 160 * -160:].reshape(-1, 160)[-B - 1:] ** 2).mean(1); s.still = 0 if e.max() > s.thr_e else s.still + B
        if s.hold and s.still >= s.hold: s.k += 1; s.f0_log.append(np.zeros(B, np.float32)); return np.zeros(480 * B, np.float32)
        # pitch: the three newest frames and the oldest are left out, their values are poor
        s.f0 = np.concatenate([s.f0[B:], np.zeros(B, np.float32)]); n = min(s.F - 4, 2 * A)
        if s.given is None: s.f0[-n:] = s.pitch(a)[-1 - n:-1]
        else: s.f0[-B:] = s.given[s.k * B:(s.k + 1) * B]
        s.k += 1; hz = s.f0 * np.float32(s.ratio); s.f0_log.append(s.f0[2 * A - B - R:2 * A - R].copy()); tick()
        # content
        new, s.acc = s.p.front(a[None, end - 160 * B:], s.acc * np.float32(s.decay), np.array(s.count * s.decay, np.float32)); s.count = s.count * s.decay + 32 * B
        s.feats = np.concatenate([s.feats[S:], new[0, :S]]); x = np.concatenate([s.feats, new[0, S:S + 1], np.repeat(new[0, S + 1:], P - 1, 0)])
        pitch = np.pad(dsp.coarse(hz), (0, 2 * P), constant_values=1)[None]; noise = np.pad(s.znoise * s.scale, ((0, 0), (0, s.Q)))[None]; src, q = dsp.excitation(hz[-(B + R):], 480, 48000, s.phase, s.wnoise); s.phase = q[B]; seen, s.seen = np.float32(s.seen), min(s.seen + B, s.D)
        if s.states is not None:  # one graph for the GPU: every state goes in and comes out
            tick(); tick(); y, *s.states = s.p.voice(x[None], pitch, g, noise, src[None, None], seen.reshape(1), *s.states)
        else:
            c, kv = s.p.content(x[None], s.old, s.mid); s.old[:, :, s.i:s.i + S] = kv[:, :, :S]; s.i = (s.i + S) % s.C; s.mid[:, :, s.j:s.j + S] = kv[:, :, S:]; s.j = (s.j + S) % (A - N - S)
            s.phone = np.concatenate([s.phone[S:], np.zeros((S, 768), np.float32)]); s.phone[:S] = c[0, :S]; s.phone[A - N:] = c[0, S:S + N]; tick()
            z, s.lc, s.lx = s.p.latent(np.repeat(np.concatenate([s.phone, c[0, S + N:]]), 2, 0)[None], pitch, g, noise, s.lc, s.lx, np.array(seen)); tick()
            y, s.ctx = s.p.decoder(z, src[None], g, s.ctx)
        e = a[end - 160 * (B + R + 1):end - 160 * (R - 1)].reshape(-1, 160); out = s.gate((e ** 2).mean(1), y[0]); tick()
        for k, d in zip(("pitch", "content", "latent", "decoder"), np.diff(t)): s.t[k].append(1e3 * d)
        s.t["total"].append(1e3 * (t[-1] - t[0])); return out


    def prime(s, x48):
        """let the engine hear the user's own earlier speech (the line recorded at first run), then fall silent. Its caches then hold this person's speech, and the first
        seconds after a start are better than those of the approved engine; without it they are worse. Not needed again while the engine lives."""
        n = 480 * s.B; x = np.concatenate([x48[:len(x48) // n * n], np.zeros(n * (56 // s.B), np.float32)])
        for i in range(0, len(x), n): s.push(x[i:i + n])
        s.t.clear(); s.f0_log.clear(); s.k = 0


class Quiet:
    """what every cache holds before the first sound: the state after endless silence (one row each, see `silence`)"""
    def quiet_feats(s, n): return np.repeat(s.q["feats"], n, 0)
    def quiet_phone(s, n): return np.repeat(s.q["phone"], n, 0)
    def quiet_kv(s, n): return np.repeat(s.q["kv"], n, 2)
    def quiet_text(s, n): return np.repeat(s.q["text"], n, 2), s.q["ctx"].copy()


def silence(cv, net, front, prior, dev="cpu", clips=12):
    """one row of every cache: two seconds of silence *that speech follows*, as the networks see it with the speech in view, averaged over VCTK clips.
    (Rows from endless silence made the first two seconds after a start clearly worse.)"""
    import torch, nets, rvcnet
    from offline import load16
    n = lambda *x: [v.cpu().numpy() for v in x]; O = lambda *q: torch.zeros(*q, device=dev); T = lambda a: torch.from_numpy(a).to(dev); rows = []; emb = rvcnet.synth(48)[1]
    fr = lambda a: front.run(None, dict(audio=a[None], acc=prior * np.float32(3200), count=np.array(3200, np.float32)))[0][0]; w = fr(np.zeros(1360, np.float32))[-1:]; rm = rvcnet.rmvpe().to(dev)
    cv_, l = nets.Content(cv, 100, 100, 200, 0).to(dev), nets.Latent(net, 200, 400, 0, 210, 0, 200).to(dev)
    with torch.no_grad():
        for i, p in enumerate(sorted((ROOT / "models/voices/vctk").glob("*.wav"))[::106 // clips][:clips]):
            x = load16(p); k = np.argmax((x[:len(x) // 160 * 160].reshape(-1, 160) ** 2).mean(1) > 1e-4) * 160; x = x[k:k + 32080] * 10 ** (-23 / 20) / x.std(); assert len(x) == 32080
            c, kv = n(*cv_(T(np.concatenate([np.repeat(w, 164, 0), fr(x)[:100]])[None]), O(12, 2, 0, 768), O(12, 2, 0, 768))); f = dsp.decode_f0(rm(T(dsp.pad32(dsp.log_mel(np.pad(x[:32000], 512)))))[0].cpu().numpy())[1:201]
            _, tk, tx = n(*l(T(np.repeat(c, 2, 1)), T(np.concatenate([np.ones(200, np.int64), dsp.coarse(f)])[None]), emb[1 + i * 8][None, :, None].to(dev), O(1, 192, 210), O(6, 2, 200, 192), O(1, l.CTX), O(())))
            rows.append((c[0, 50:51], kv[:, :, 50:51], tk[:, :, 100:101], tx))
    m = [np.mean(q, 0, dtype=np.float64).astype(np.float32) for q in zip(*rows)]; return dict(feats=w, phone=m[0], kv=m[1], text=m[2], ctx=m[3])


class Torch(Quiet):
    """the parts as PyTorch modules, for experiments: any sizes. kind = see decoder.py; "old" = the approved decoder is not offered here"""
    _c = {}
    def __init__(s, dev="mps", kind="conv", **size):
        import torch, rvcnet, nets, decoder, onnxruntime as ort
        c = Torch._c; s.size = {**SIZES, **size}; B, R, N, A, P, C, D, Q, F = s.size.values(); s.torch, s.dev = torch, dev
        if not c: c.update(cv=rvcnet.contentvec().to(dev), net=rvcnet.synth(48)[0].to(dev), rm=rvcnet.rmvpe().to(dev), fc=fcpe.Fcpe(fcpe.official().model).to(dev), front=ort.InferenceSession(str(MODELS / "front.onnx"), providers=["CPUExecutionProvider"]), prior=np.load(MODELS / "front_prior.npy")); c["q"] = silence(c["cv"], c["net"], c["front"], c["prior"], dev)
        s.prior, s.q, s.fr = c["prior"], c["q"], c["front"]; s.cv, s.lat, s.rm, s.fc = nets.Content(c["cv"], B // 2, N, A, P).to(dev), nets.Latent(c["net"], B, 2 * A, P, B + R, Q, D).to(dev), c["rm"], c["fc"]
        cpu = decoder.Decode(rvcnet.synth(48)[0].dec, c["net"].CFG[48][0], B, R, kind); s.dc, s.dec_ctx = cpu.to(dev), cpu.size

    def go(s, f, *a):
        with s.torch.no_grad(): r = f(*(s.torch.from_numpy(np.array(x)).to(s.dev) for x in a)); return [q.cpu().numpy() for q in r] if isinstance(r, tuple) else r.cpu().numpy()

    def front(s, a, acc, n): return s.fr.run(None, dict(audio=a, acc=acc, count=n))
    def content(s, *a): return s.go(s.cv, *a)
    def latent(s, *a): return s.go(s.lat, *a)
    def decoder(s, *a): return s.go(s.dc, *a)
    def rmvpe(s, m): return s.go(s.rm, m[None])[0]
    def fcpe(s, m): return s.go(s.fc, m[None])[0]
