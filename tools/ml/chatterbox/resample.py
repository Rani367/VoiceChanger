"""The one resampler the graphs need: a windowed-sinc polyphase FIR, defined by a formula so that Rust can match it exactly.

ratio up/down (reduced).  H = 24 zero crossings each side, cut-off c = 0.94 * min(1, up/down) of the input Nyquist,
Hann window over +-H zero crossings.  Output sample m sits at input time m*down/up:
    y[m] = sum_k x[k] * c * sinc(c*(k - m*down/up)) * hann((k - m*down/up) * c / H),   |k - m*down/up| < H/c
Rows are scaled to unit DC gain.  Lookahead: ceil(H/c) input samples (48 -> 16 kHz: 77 samples = 1.6 ms).
"""
import math
import numpy as np


def bank(src, dst, H=24, roll=0.94):
    g = math.gcd(src, dst); up, down = dst // g, src // g
    c = roll * min(1.0, up / down); half = math.ceil(H / c)
    k = np.arange(-half, half + 1)[None]                       # offset from floor(m*down/up)
    d = k - (np.arange(up) * down % up)[:, None] / up
    w = np.where(np.abs(d * c / H) < 1, np.cos(np.pi * d * c / H / 2) ** 2, 0.0)
    h = np.sinc(c * d) * w
    return (h / h.sum(1, keepdims=True)).astype(np.float32), up, down, half


def resample(x, src, dst):
    """Whole signal, zero-padded outside; len(out) = ceil(len(x)*dst/src)"""
    if src == dst: return x.astype(np.float32)
    h, up, down, half = bank(src, dst); n = -(-len(x) * up // down)
    m = np.arange(n); base = m * down // up; p = np.pad(x, (half, half + down)).astype(np.float32)
    out = np.empty(n, np.float32)
    for r in range(up):                                        # one filter row per phase
        i = np.arange(r, n, up)
        w = np.lib.stride_tricks.sliding_window_view(p, 2 * half + 1)[base[i]]
        out[i] = (w * h[r]).sum(1)
    return out
