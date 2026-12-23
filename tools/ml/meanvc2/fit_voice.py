"""Make MeanVC 2 speaker embeddings without the official speaker encoder.

The official encoder (WavLM-Large + ECAPA, about 1.3 GB, Google Drive only) is not available to this project. The
converter itself is differentiable, so for each voice we search the 256-number embedding that makes the frozen model
reproduce the voice's own reference clip: the official training loss (r = t, guidance 2) with only the embedding free.

usage: python fit_voice.py OUT.npz [ID...] [--model 120ms|40ms] [--steps N] [--batch N] [--reg L] [--holdout]
"""
import argparse, os, time
import numpy as np, torch
from model import ROOT, load_dit, load_encoder
from dsp import fbank, load16, training_mel
from pipeline import content, upsample


def features(encoder, path, chunk=3, cache=32):
    x = load16(path); x = x * min(1.0, 0.99 / np.abs(x).max())
    bn = upsample(content(encoder, fbank(x), chunk, cache))[0]; mel = torch.from_numpy(training_mel(x)); n = min(len(bn), len(mel))
    return bn[:n], mel[:n]


def fit(dit, feats, steps=200, reg=0.0, batch=8, crop=192, lr=0.05, dev="mps", holdout=False, seed=0, log=None, init=None):
    """feats: list of (bn, mel), one per voice. All voices are optimised side by side. Returns [voices,256] and a loss trace."""
    g = torch.Generator().manual_seed(seed); V = len(feats); C = dit.chunk
    dit = dit.to(dev).requires_grad_(False)
    s = (torch.zeros(V, 256) if init is None else init.clone()).to(dev).requires_grad_(True)
    opt = torch.optim.Adam([s], lr=lr, betas=(0.9, 0.99)); sched = torch.optim.lr_scheduler.CosineAnnealingLR(opt, steps, lr * 0.05)

    def draw(split, count, gen):
        bn, mel, who = [], [], []
        for i, (b, m) in enumerate(feats):
            cut = int(len(b) * 0.75) // C * C
            lo, hi = (0, cut if holdout else len(b)) if split == "fit" else (cut, len(b))
            for _ in range(count):
                a = lo + int(torch.randint(0, max(1, hi - lo - crop), (1,), generator=gen)) // C * C
                bn.append(b[a:a + crop]); mel.append(m[a:a + crop]); who.append(i)
        n = min(len(b) for b in bn)
        bn, mel = torch.stack([b[:n] for b in bn]), torch.stack([m[:n] for m in mel])
        t = torch.sigmoid(torch.randn(len(bn), generator=gen) - 0.4); e = torch.randn(mel.shape, generator=gen)
        return bn.to(dev), mel.to(dev), torch.tensor(who, device=dev), t.to(dev), e.to(dev)

    def loss(b):
        bn, mel, who, t, e = b; z = (1 - t[:, None, None]) * mel + t[:, None, None] * e
        with torch.no_grad(): target = 2 * (e - mel) - dit.full(z, t, t, bn, s[who], uncond=True)
        err = ((dit.full(z, t, t, bn, s[who]) - target) ** 2).mean(-1)
        return (err / (err.detach() + 1e-3).sqrt()).mean(1), err.mean(1)

    test = draw("test", 16, torch.Generator().manual_seed(99)); trace = []
    for k in range(steps + 1):
        if k % max(1, steps // 10) == 0 or k == steps:
            with torch.no_grad(): v = loss(test)[1].reshape(V, -1).mean(1).cpu()
            trace.append((k, v.mean().item(), s.detach().norm(dim=1).mean().item()))
            if log: log(f"  step {k:4}  held-out mse {v.mean():.4f}  |s| {trace[-1][2]:.2f}")
        if k == steps: break
        l = loss(draw("fit", batch, g))[0].reshape(V, -1).mean(1).sum() + reg * (s ** 2).sum()
        opt.zero_grad(); l.backward(); opt.step(); sched.step()
    dit.to("cpu")
    return s.detach().cpu(), trace


if __name__ == "__main__":
    p = argparse.ArgumentParser(); p.add_argument("out"); p.add_argument("ids", nargs="*", help="default: every clip in models/voices/vctk"); p.add_argument("--steps", type=int, default=150)
    p.add_argument("--batch", type=int, default=6); p.add_argument("--reg", type=float, default=0.0); p.add_argument("--model", default="120ms"); p.add_argument("--holdout", action="store_true"); p.add_argument("--group", type=int, default=10); a = p.parse_args()
    torch.set_num_threads(2); enc, dit, t0 = load_encoder(), load_dit(a.model), time.time(); clips = ROOT / "models/voices/vctk"
    first = ["p227", "p311", "p276", "p300"]
    ids = a.ids or first + sorted(f.stem[:-4] for f in clips.glob("*_023.wav") if f.stem[:-4] not in first); done = []
    for i in range(0, len(ids), a.group):  # results are saved after every group
        f = [features(enc, clips / f"{v}_023.wav", 3 if a.model == "120ms" else 1) for v in ids[i:i + a.group]]
        s, trace = fit(dit, f, a.steps, a.reg, a.batch, holdout=a.holdout); done.append(s.numpy())
        np.savez(a.out + ".tmp.npz", ids=np.array(ids[:i + a.group]), spk=np.concatenate(done)); os.replace(a.out + ".tmp.npz", a.out)  # readers never see half a file
        print(f"{min(i + a.group, len(ids))}/{len(ids)} voices, {time.time() - t0:.0f} s, mse {trace[0][1]:.3f} -> {trace[-1][1]:.3f}, |s| {trace[-1][2]:.2f}", flush=True)
