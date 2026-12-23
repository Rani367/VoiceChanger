"""Reference pipeline pieces in PyTorch, following the official src/infer/infer_e2e.py."""
import numpy as np, torch, torch.nn.functional as F
from dsp import fbank


@torch.no_grad()
def content(encoder, feats, chunk=4, cache=8, start=None):
    """Streaming content encoder over a whole file. chunk: 40 ms frames per call (4 = the official 160 ms, 2 = 80 ms)."""
    w, hop = 4 * chunk + 3, 4 * chunk
    att, cnn, off, out = torch.zeros(6, 4, cache, 128), torch.zeros(6, 1, 256, 8), cache if start is None else start, []
    f = torch.from_numpy(feats)[None]
    for i in range(0, f.shape[1] - w + 1, hop):
        y, att, cnn = encoder(f[:, i:i + w], torch.tensor(off), att, cnn)
        out.append(y); off += chunk
        if off >= 4000: off -= 3000
    return torch.cat(out, 1)


def upsample(bn):  # official offline alignment: 4x linear with align_corners over the whole file
    return F.interpolate(bn.transpose(1, 2), size=bn.shape[1] * 4, mode="linear", align_corners=True).transpose(1, 2)


@torch.no_grad()
def convert(step, bn, spk, noise, steps=3):
    """bn [1,T,256], noise [1,T,80] -> mel [1,T,80], chunk by chunk with past cache and 40 ms of future."""
    d = step.d; C, T = d.chunk, bn.shape[1]; n = -(-T // C)
    pad = n * C + d.block - T
    bn = torch.cat([bn, bn[:, -1:].expand(-1, pad, -1)], 1); noise = torch.cat([noise, noise[:, :pad]], 1)
    tk, tv = d.voice(spk); cache, bias, out = torch.zeros(4, 2, 2, 2 * C, 64), torch.full((2 * C,), -1e9), []
    ts = torch.linspace(1, 0, steps + 1)
    for k in range(n):
        x, c = noise[:, k * C:(k + 1) * C + d.block], bn[:, k * C:(k + 1) * C + d.block]
        for a, b in zip(ts[:-1], ts[1:]):
            u, new = step(x, a[None], b[None], c, spk, tk, tv, cache, bias); x = x - (a - b) * u
        cache = new; bias = torch.cat([bias[C:], torch.zeros(C)]); out.append(x[:, :C])
    return torch.cat(out, 1)[:, :T]
