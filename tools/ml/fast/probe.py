"""Quick look at what a cache or a window setting costs: error of the latent z at the moment it is played, in % of its variance, against a run over the
whole file. Six sources at once on the Mac GPU, pitch from the whole file, so only the content and text networks are judged.
python probe.py fast: "wider:N=16,A=40" approved:W=200 ..."""
import sys, time
from engine import *
import torch, nets, fastnet, rvcnet, onnxruntime as ort
from offline import load16
DEV = "mps"; SRC = ["Antoni", "Blake", "Darius", "english_with_german_accent", "Butter", "Erick"]; SEC = 7; vm = torch.func.vmap
cv, (net, emb) = rvcnet.contentvec().to(DEV), rvcnet.synth(48); net = net.to(DEV); fr = ort.InferenceSession(str(MODELS / "front.onnx"), providers=["CPUExecutionProvider"]); prior = np.load(MODELS / "front_prior.npy")
X = [load16(ROOT / f"testdata/sources/{s}.wav")[:16000 * SEC] for s in SRC]; G = emb[[3, 30, 60, 80, 45, 100]].to(DEV)[:, None, :, None]


def fronts(B, X=X):
    """what `front` gives at every step: [files, steps, B/2+2, 512]"""
    out = []
    for x in X:
        a = np.pad(x, (0, 80)); acc, n = prior * np.float32(3200), 3200.0; d = np.exp(-0.01 * B / 4); r = []
        for k in range(len(x) // (160 * B)): f, acc = fr.run(None, dict(audio=a[None, k * 160 * B:(k + 1) * 160 * B + 80], acc=acc * np.float32(d), count=np.array(n * d, np.float32))); n = n * d + 32 * B; r.append(f[0])
        out.append(np.stack(r))
    return torch.from_numpy(np.stack(out)).to(DEV)


rm = rvcnet.rmvpe().to(DEV)
with torch.no_grad(): F0 = np.stack([dsp.decode_f0(rm(torch.from_numpy(dsp.pad32(dsp.log_mel(np.pad(x, 512)))).to(DEV))[0].cpu().numpy())[1:SEC * 100 + 1] for x in X])
P1 = torch.from_numpy(np.stack([dsp.coarse(f * 1.3) for f in F0])).to(DEV); NZ = torch.from_numpy(np.random.default_rng(1).standard_normal((192, 1200)).astype(np.float32)).to(DEV) * 0.5
content, latent = fastnet.Content(cv), fastnet.Latent(net)


@torch.no_grad()
def whole(B=8):
    f = fronts(B); q = f[:, :, -1:][:, :1].reshape(len(X), 1, 512); x = torch.cat((q.repeat(1, 100, 1), f[:, :, :-2].reshape(len(X), -1, 512), f[:, -1, -2:-1], f[:, -1, -1:].repeat(1, 9, 1)), 1)
    T = f.shape[1] * B; ph = torch.cat([content(v[None]) for v in x]).repeat_interleave(2, 1); pi = torch.cat((torch.ones(len(X), 200, device=DEV, dtype=torch.long), P1[:, :T], torch.ones(len(X), 20, device=DEV, dtype=torch.long)), 1)
    nz = torch.cat((torch.zeros(192, 200, device=DEV), NZ[:, :T], torch.zeros(192, 20, device=DEV)), 1); return torch.cat([latent(a[None], b[None], g, nz[None], 0) for a, b, g in zip(ph, pi, G)])[:, 200 - 24:200 - 24 + T]


@torch.no_grad()
def cached(B=8, R=6, N=8, A=24, P=6, C=80, D=180, Q=8, V=0, own=0, gap=40, parts=[], **_):
    """the fast networks. own=1: the engine heard the same person for 4 s before, then `gap` silent frames. V: silent tokens that are not computed but
    taken from the quiet state, beside the P computed ones"""
    parts or parts.append(Torch(DEV)); quiet, X_, P_, NZ_, cut, K, h, M = parts[0], X, P1, NZ, 0, len(X), B // 2, 2 * A; t = lambda a: torch.from_numpy(a).to(DEV); each = lambda a: t(a)[None].repeat(K, *[1] * a.ndim); ones = lambda n: torch.ones(K, n, device=DEV, dtype=torch.long)
    if own:
        cut = 400 + gap; pre = [load16(ROOT / f"testdata/sources/{s}.wav")[96000:160000] for s in SRC]; X_ = [np.concatenate([a, np.zeros(160 * gap, np.float32), x]) for a, x in zip(pre, X)]
        f0 = [dsp.decode_f0(rm(t(dsp.pad32(dsp.log_mel(np.pad(a, 512)))))[0].cpu().numpy())[1:401] for a in pre]; P_ = torch.cat((t(np.stack([np.concatenate([dsp.coarse(a * 1.3), np.ones(gap, np.int64)]) for a in f0])), P1), 1); NZ_ = torch.cat((torch.randn(192, cut, device=DEV) * .5, NZ), 1)
    f = fronts(B, X_); content, latent = nets.Content(cv, h, N, A, P).to(DEV), nets.Latent(net, B, M, P + V, B + R, Q, D).to(DEV); go = vm(lambda a, b, c: content(a[None], b, c)); gl = vm(lambda a, b, g, n, c, x: latent(a, b[None], g, n[None], c, x, seen))
    old, mid, ring = each(quiet.quiet_kv(C)), each(quiet.quiet_kv(A - N - h)), each(quiet.quiet_phone(A)); cache, ctx = (each(a) for a in quiet.quiet_text(D)); fixed, rest = each(quiet.quiet_kv(V)), each(quiet.quiet_phone(V)); fe = f[:, 0, -1:].repeat(1, 64 + A, 1); pi = torch.cat((ones(M), P_), 1); out = []
    for k in range(f.shape[1]):
        seen = torch.tensor(float(min(D, 50 + k * B)), device=DEV); fe = torch.cat((fe[:, h:], f[:, k, :-2]), 1); x = torch.cat((fe, f[:, k, -2:-1], f[:, k, -1:].repeat(1, P - 1, 1)), 1)
        c, fresh = go(x, torch.cat((old, fixed), 3), mid); c = c[:, 0]; old = torch.cat((old[:, :, :, h:], fresh[:, :, :, :h]), 3); mid = torch.cat((mid[:, :, :, h:], fresh[:, :, :, h:]), 3)
        ring = torch.cat((c[:, :h], ring[:, 2 * h:A - N + h], c[:, h:h + N]), 1); e = (k + 1) * B; a = max(0, e - B - R); n = torch.zeros(192, B + R + Q, device=DEV); n[:, B + R - (e - a):B + R] = NZ_[:, a:e]
        z, cache, ctx = gl(torch.cat((ring, c[:, h + N:], rest), 1).repeat_interleave(2, 1)[:, None], torch.cat((pi[:, e:e + M], ones(2 * P + 2 * V)), 1), G, n[None].repeat(K, 1, 1), cache, ctx); out.append(z[:, 0, :B])
    return torch.cat(out, 1)[:, R + cut:]  # step k plays frames that end R frames ago


@torch.no_grad()
def approved(B=8, R=6, W=200, U=200, T=200, **_):
    f = fronts(B); K = len(X); fe = f[:, 0, -1:].repeat(1, W // 2, 1); out = []; pi = torch.cat((torch.ones(K, T, device=DEV, dtype=torch.long), P1), 1); phone = None; fc, fl = vm(lambda a: content(a[None])), vm(lambda a, b, g, n: latent(a[None], b[None], g, n[None], T - 24 - B - R))
    for k in range(f.shape[1]):
        fe = torch.cat((fe[:, B // 2:], f[:, k, :-2]), 1); c = fc(torch.cat((fe, f[:, k, -2:-1], f[:, k, -1:].repeat(1, 9, 1)), 1))[:, 0]
        if phone is None: phone = c[:, W // 4:W // 4 + 1].repeat(1, T // 2, 1)
        phone = torch.cat((phone[:, B // 2:T // 2 - (U - B) // 2], c[:, (W - U) // 2:W // 2]), 1); e = (k + 1) * B; H = 24 + B + R; n = torch.zeros(192, H + 20, device=DEV); a = max(0, e - H); n[:, H - (e - a):H] = NZ[:, a:e]
        z = fl(torch.cat((phone, c[:, W // 2:]), 1).repeat_interleave(2, 1), torch.cat((pi[:, e:e + T], torch.ones(K, 20, device=DEV, dtype=torch.long)), 1), G, n[None].repeat(K, 1, 1)); out.append(z[:, 0, :B])
    return torch.cat(out, 1)[:, R:]


if __name__ == "__main__":
    ref = whole(); loud = torch.from_numpy(np.stack([np.convolve((x[:SEC * 16000].reshape(-1, 160) ** 2).mean(1), np.ones(5) / 5, "same") for x in X]) > 1e-5).to(DEV)
    for spec in sys.argv[1:]:
        name, kv = spec.split(":"); kv = {k: int(v) for k, v in (q.split("=") for q in kv.split(",") if q)}; t = time.time(); z = (approved if "W" in kv else cached)(**kv); n = z.shape[1]; r = ref[:, :n]; m = loud[:, :n]; late = torch.arange(n, device=DEV)[None] >= 200
        err = lambda k: 100 * ((z - r) ** 2).mean(2)[k].mean().item() / r[loud[:, :n]].var().item(); print(f"{name:18} error of z: first 2 s {err(m & ~late):5.2f} %   later {err(m & late):5.2f} %   ({time.time() - t:.0f} s)", flush=True)
