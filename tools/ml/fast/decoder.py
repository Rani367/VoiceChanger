"""The NSF-HiFiGAN decoder of RVC as a real stream: no output frame is computed twice after the first stage, and convolutions use fast algorithms.

Stage 1 (12 samples per frame) reaches 9 frames ahead, so it runs on the block and all of the lookahead, as before. Stages 2 to 4 reach less than one
frame ahead: they take stage-1 output that starts one frame later than the audio they return, and carry delay lines, so each step costs `step` frames
instead of step + 2. Where a block's stage-1 output meets the lookahead of the block before, the two are blended over one frame (12 samples).

kind = "taps"  one MatMul per filter tap (what the approved graph does)
       "rows"  one MatMul per filter, on gathered rows. For the matrix unit of Apple M4 and newer.
       "fast"  Winograd / short Fourier convolution: the same result with 2 to 3.5 times fewer multiplications. For every other CPU.
       "conv"  plain Conv with fixed shapes. For GPUs.
"""
import functools, math, pathlib, sys
import numpy as np, torch, torch.nn as nn, torch.nn.functional as F
sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rvc"))
from fastnet import padt, taps


# ---------------------------------------------------------------- fast filters: y = B ((A u) * (G h)), u = m+k-1 samples in, m out
@functools.lru_cache(None)
def winograd(m, k):
    """Toom-Cook at 0, +-1, +-2, +-1/2, infinity; valid correlation. returns A [P, n], G [P, k], B [m, P]"""
    n = m + k - 1; pts = [0, 1, -1, 2, -2, .5, -.5, 4, -4][:n - 1]
    V = lambda c: np.array([[p ** j for j in range(c)] for p in pts] + [[0.0] * (c - 1) + [1.0]])  # rows evaluate a polynomial of c coefficients
    return np.linalg.inv(V(n)).T, V(k), V(m).T  # transposed polynomial multiplication is correlation


@functools.lru_cache(None)
def fourier(m, k):
    """real DFT of length n = m+k-1; each complex product costs three real ones"""
    n = m + k - 1; t = np.arange(n); A, G, B = [], [], []; o = np.arange(m)
    for f in range(n // 2 + 1):
        c, s = np.cos(2 * np.pi * f * t / n), -np.sin(2 * np.pi * f * t / n); C, S = np.cos(2 * np.pi * f * o / n), np.sin(2 * np.pi * f * o / n)
        if f == 0 or 2 * f == n: A.append(c); G.append(c[:k]); B.append(C / n); continue
        hc, hs = c[:k], -s[:k]  # spectrum of the filter, conjugated because this is a correlation
        A += [c + s, c, s]; G += [hc, hs - hc, hc + hs]; B += [2 / n * (C - S), -2 / n * S, -2 / n * C]  # re = p1 - p3, im = p1 + p2
    return np.array(A), np.array(G), np.array(B).T


WEIGHT = 8  # what loading one weight from memory costs, in products


def plan(T, k, d, C):
    """cheapest exact split of T samples per call: (cost per sample and channel, m, algorithm). The weights of the whole decoder do not fit into any cache, so every one that is used costs WEIGHT products."""
    best = (k * C + WEIGHT * k * C / T, 0, None)
    for m in range(max(2, k - 1), 49):
        waste = -(-T // (m * d)) * m * d / T  # a few samples too many when T is not a multiple
        algs = [(m + k - 1, winograd)] if m + k - 1 <= 8 else []; n = m + k - 1; algs.append((2 + 3 * (n // 2 - 1) if n % 2 == 0 else 1 + 3 * (n // 2), fourier))
        for P, a in algs: best = min(best, ((P / m * C + P * n / m + P + 12) * waste + WEIGHT * P * C / T, m, a), key=lambda q: q[0])  # 12: copies
    return best


class Fast(nn.Module):
    """valid convolution of [1, T+(k-1)d, C] -> [1, T, C] for one fixed T"""
    def __init__(s, conv, d, T):
        super().__init__(); s.C, _, s.k = conv.weight.shape; s.d, s.T = d, T; _, s.m, alg = plan(T, s.k, d, s.C); s.w, s.bias = conv.weight, conv.bias; s.macs = s.k * s.C
        if s.m:
            A, G, B = alg(s.m, s.k); s.P = len(A); f = lambda a: nn.Parameter(torch.from_numpy(np.ascontiguousarray(a)).float(), False)
            s.A, s.B, s.G = f(A), f(B), f(G); s.b = b = -(-T // (s.m * d)); s.pad = b * s.m * d - T; at = lambda n: ((torch.arange(b)[:, None] * s.m * d + torch.arange(d)[None]).reshape(-1)[None] + torch.arange(n)[:, None] * d)
            s.register_buffer("i", at(s.m + s.k - 1)); s.register_buffer("o", torch.argsort(at(s.m).reshape(-1))[:T])  # samples of every block; back to time order
            s.macs = (s.P / s.m * s.C + s.P * (s.m + s.k - 1) / s.m + s.P) * s.b * s.m * d / T

    def forward(s, y):
        if not s.m: return taps(y, s.w, s.bias, s.d)
        P, C, k = s.P, s.C, s.k; u = F.pad(y, (0, 0, 0, s.pad))[0][s.i].reshape(-1, s.i.shape[1] * C)                         # [n, rows * C]
        v = torch.matmul(torch.matmul(s.A, u).reshape(P, -1, C), torch.matmul(s.G, s.w.permute(2, 1, 0).reshape(k, C * C)).reshape(P, C, C))  # the filter's side is constant
        return (torch.matmul(s.B, v.reshape(P, -1)).reshape(-1, C)[s.o] + s.bias)[None]


class Rows(nn.Module):
    """valid convolution as one MatMul: g neighbouring outputs from one row of k-1+g inputs. Best for a matrix unit, which likes big matrices and few steps"""
    BEST = {(256, 3): 1, (256, 7): 1, (256, 11): 1, (128, 3): 1, (64, 3): 2, (32, 3): 2, (64, 7): 4, (64, 11): 4, (32, 7): 4, (32, 11): 8}  # else 2; measured on an M5

    def __init__(s, conv, d, T, g=None):
        super().__init__(); C, I, k = conv.weight.shape; g = g or (s.BEST.get((C, k), 2) if C == I else 1); s.C, s.g, s.k, s.w, s.bias = C, g, k, conv.weight, conv.bias; r = -(-T // (g * d)); n = k - 1 + g
        base = (torch.arange(r)[:, None] * g * d + torch.arange(d)[None]).reshape(-1); s.pad = r * g * d - T  # first input of every row
        s.register_buffer("i", base[:, None] + torch.arange(n) * d); s.register_buffer("o", torch.argsort((base[:, None] + torch.arange(g) * d).reshape(-1))[:T]); s.plain = d == 1 or g == 1

    def forward(s, y):
        g, k, C, I = s.g, s.k, s.C, y.shape[2]; w = s.w.permute(2, 1, 0); T = s.o.shape[0]
        W = torch.stack([F.pad(w, (0, 0, 0, 0, q, g - 1 - q)) for q in range(g)], 2).reshape((k - 1 + g) * I, g * C) if g > 1 else w.reshape(k * I, C)  # constant
        x = torch.matmul((F.pad(y, (0, 0, 0, s.pad)) if s.pad else y)[0][s.i].reshape(s.i.shape[0], -1), W).reshape(-1, C)
        return ((x[:T] if s.plain else x[s.o]) + (0 if s.bias is None else s.bias))[None]


# ---------------------------------------------------------------- the stream
class Decode(nn.Module):
    """z [1, step+look, 192], source [1, 480 (step+look)], g [1, 256, 1], ctx [1, S] -> audio [1, 480 step], ctx. A zero ctx is silence before the start."""
    def __init__(s, dec, rates, step, look, kind="fast", blend=False):
        super().__init__(); s.d, s.rates, s.step, s.look, s.kind, s.blend, s.size = dec, rates, step, look, kind, blend, 0; s.f = nn.ModuleDict()
        up = torch.sin(0.5 * math.pi * (torch.arange(12) + 0.5) / 12) ** 2; s.register_buffer("up", up[None, :, None])
        with torch.no_grad(): s.forward(torch.zeros(1, step + look, 192), torch.zeros(1, 480 * (step + look)), torch.zeros(1, 256, 1), None)

    # state: every call to `past` takes its slice of ctx and leaves the slice for the next step
    def past(s, x, n, adv=None):
        """n samples of the past in front of x; keep the n that precede sample `adv` (default: the end)"""
        c = int(x.shape[2]); T = int(x.shape[1]); p = x.new_zeros(1, n, c) if s.ctx is None else s.ctx[:, s.at:s.at + n * c].reshape(1, n, c); s.at += n * c
        y = torch.cat((p, x), 1); adv = T if adv is None else adv; s.new.append(y[:, adv:adv + n].reshape(1, -1)); return y

    def delay(s, x, n): return s.past(x, n)[:, :-n] if n else x

    def conv(s, name, c, d, y):
        """valid convolution"""
        if s.kind == "conv": return F.conv1d(y.transpose(1, 2), c.weight, c.bias, dilation=d).transpose(1, 2)
        if s.kind == "taps" or s.kind == "fast" and name in ("pre", "post"): return taps(y, c.weight, c.bias, d)
        if name not in s.f: s.f[name] = (Fast if s.kind == "fast" else Rows)(c, d, int(y.shape[1]) - (c.weight.shape[2] - 1) * d)
        return s.f[name](y)

    def upsample(s, x, i, u):
        """x starts with one sample of the past -> u samples per input, the first u//2 of the call belong to the sample before"""
        c = s.d.ups[i]; w = c.weight; k = w.shape[2]; w = F.pad(w, (0, 2 * u - k)).permute(0, 2, 1); C = w.shape[2]
        y = torch.matmul(torch.cat((x[:, 1:], x[:, :-1]), 2), torch.cat((w[:, :u].reshape(-1, u * C), w[:, u:].reshape(-1, u * C)), 0))
        return y.reshape(1, -1, C) + c.bias

    def excite(s, src, i, first, T):
        """the excitation convolved to stage i: T samples from sample `first` (at the rate of the stage), src starts 20 samples early"""
        t = math.prod(s.rates[i + 1:]); c = s.d.noise_convs[i]
        if t == 1: e = src[:, 20 + first:20 + first + T]
        else: a = 20 + first * t - t // 2; e = src[:, a:a + (T + 1) * t].reshape(1, T + 1, t); e = torch.cat((e[:, :-1], e[:, 1:]), 2)
        return torch.matmul(e, c.weight[:, 0].T) + c.bias

    def forward(s, z, source, g, ctx):
        d, B, L = s.d, s.step, s.step + s.look; s.ctx, s.at, s.new = ctx, 0, []; lin = d.m_source["l_linear"]; act = lambda x: F.leaky_relu(x, 0.1)
        src = padt(s.past(torch.tanh(source[..., None] * lin.weight[0, 0] + lin.bias[0]), 20, 480 * B), 0, 20)
        # stage 1, with lookahead; the unknown future is zero, as at the end of a file
        x = s.conv("pre", d.conv_pre, 1, padt(s.past(z, 3, B), 0, 3)) + (torch.matmul(g.transpose(1, 2), d.cond.weight[:, :, 0].T) + d.cond.bias); u = s.rates[0]
        x = s.upsample(padt(s.past(act(x), 1, B), 0, 1), 0, u)[:, u // 2:-(u - u // 2)] + s.excite(src, 0, 0, L * u); total = 0
        for j, b in enumerate(d.resblocks[:3]):
            y = x; h = (b.convs1[0].weight.shape[2] - 1) // 2
            for n, (c1, c2, dl) in enumerate(zip(b.convs1, b.convs2, (1, 3, 5))):
                q = s.conv(f"0{j}{n}a", c1, dl, padt(s.past(act(y), h * dl, B * u), 0, h * dl)); y = y + s.conv(f"0{j}{n}b", c2, 1, padt(s.past(act(q), h, B * u), 0, h))
            total = total + y
        x = total * (1 / 3)
        if s.blend:  # frame 1 of this call was also frame step+1 of the call before
            o = s.past(x[:, (B + 1) * u:(B + 2) * u], 0) if ctx is None else ctx[:, s.at:s.at + u * 256].reshape(1, u, 256); s.at += u * 256; s.new.append(x[:, (B + 1) * u:(B + 2) * u].reshape(1, -1))
            x = torch.cat(((x[:, u:2 * u] * s.up + o * (1 - s.up)) if ctx is not None else x[:, u:2 * u] * s.up, x[:, 2 * u:(B + 1) * u]), 1)
        else: x = x[:, u:(B + 1) * u]
        # stages 2 to 4: `lead` = how far the newest sample is ahead of the block's end
        lead = u; T = B * u
        for i in (1, 2, 3):
            u = s.rates[i]; lead = lead * u - u // 2; T *= u; x = s.upsample(s.past(act(x), 1), i, u) + s.excite(src, i, lead, T); total = 0  # sample 0 of the call is `lead` samples into the block
            for j, b in enumerate(d.resblocks[3 * i:3 * i + 3]):
                h = (b.convs1[0].weight.shape[2] - 1) // 2; y = s.delay(x, (5 - h) * 12)  # the branches reach 12, 36, 60 samples ahead: align with the longest
                for n, (c1, c2, dl) in enumerate(zip(b.convs1, b.convs2, (1, 3, 5))):
                    q = s.conv(f"{i}{j}{n}a", c1, dl, s.past(act(y), 2 * h * dl)); y = s.delay(y, h * (dl + 1)) + s.conv(f"{i}{j}{n}b", c2, 1, s.past(act(q), 2 * h))
                total = total + y
            x = total * (1 / 3); lead -= 60
        x = torch.tanh(s.conv("post", d.conv_post, 1, s.past(F.leaky_relu(x), 6))); x = s.delay(x, lead - 3)[..., 0]; s.size = s.at
        return x, torch.cat(s.new, 1)


if __name__ == "__main__":  # against the offline decoder, and the count of multiplications
    import rvcnet, dsp, time
    net, emb = rvcnet.synth(48); rates = net.CFG[48][0]; B, R = 8, 10; rng = np.random.default_rng(0); T = 80; z = torch.from_numpy(rng.standard_normal((1, T + R, 192)).astype(np.float32)); g = emb[30][None, :, None]
    src = torch.from_numpy(dsp.excitation(np.where(np.arange(T + R) % 9 < 6, 180.0 + np.arange(T + R), 0).astype(np.float32), 480, 48000, 0.25, rng.standard_normal((T + R) * 480))[0])[None]
    with torch.no_grad():
        full = net.dec(z.transpose(1, 2), src[:, None], g)[0, 0]
        for kind in ("taps", "conv", "rows", "fast"):
            m = Decode(net.dec, rates, B, R, kind, blend=False); c = torch.zeros(1, m.size); out = []; t = time.time()
            for k in range(0, T, B): y, c = m(z[:, k:k + B + R], src[:, 480 * k:480 * (k + B + R)], g, c); out.append(y[0])
            y = torch.cat(out); print(f"{kind:5} state {m.size}   max error against the whole file (after 4 frames) {np.abs((y - full[:T * 480]).numpy())[4 * 480:].max():.1e} (peak {full.abs().max():.2f})   {time.time() - t:.1f} s")
        old = new = 0
        for n, f in m.f.items(): old += f.k * f.C * f.C * f.T; new += f.macs * f.C * f.T; print(n, f.C, f.k, f.d, f.T, "m", f.m, "P", getattr(f, "P", None), f"{f.k * f.C / f.macs:.2f}x")
        print(f"multiplications per step, {B}+{R}: {old * 2e-9:.2f} -> {new * 2e-9:.2f} GFLOP")
