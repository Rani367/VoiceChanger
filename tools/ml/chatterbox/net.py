"""Chatterbox S3Gen as small export-friendly modules (batch 1, no padding masks, no hidden randomness).

Written from the upstream sources (resemble-ai/chatterbox, MIT; CosyVoice parts Apache-2.0) with the
same parameter names, so the released weights load strictly. check.py compares each one with upstream.
All audio front ends are inside the graphs as convolutions, so a caller only needs a resampler.
"""
import math
import numpy as np, torch, torch.nn.functional as F
from torch import nn


def fold_weight_norm(sd):
    """weight = g * v / |v| (norm over every axis but 0), which is what weight_norm evaluates to."""
    out = {}
    for k, v in sd.items():
        if k.endswith("parametrizations.weight.original0"): continue
        if k.endswith("parametrizations.weight.original1"):
            g = sd[k[:-1] + "0"]
            n = v.flatten(1).norm(dim=1).view(-1, *[1] * (v.ndim - 1))
            out[k.replace("parametrizations.weight.original1", "weight")] = v * (g / n)
        else: out[k] = v
    return out


def load(mod, sd, prefix):
    mod.load_state_dict({k[len(prefix):]: v for k, v in sd.items() if k.startswith(prefix)}, strict=True)
    return mod.eval()


def dft_rows(n_fft, win):
    """[2*(n_fft//2+1), len(win)]: cos rows then -sin rows, times the window."""
    k, n = np.arange(n_fft // 2 + 1)[:, None], np.arange(len(win))[None]
    a = 2 * np.pi * k * n / n_fft
    return np.concatenate([np.cos(a), -np.sin(a)]) * win


def hann(n): return 0.5 - 0.5 * np.cos(2 * np.pi * np.arange(n) / n)


def conv(x, c, pad=None):
    """nn.Conv1d `c` on channels-last x [1,T,C], written as one matrix product over shifted copies.
    Same result to about 5e-7; ONNX Runtime's CPU MatMul is 2 to 9 times faster than its Conv at these sizes."""
    k, d = c.kernel_size[0], c.dilation[0]; T = (k - 1) * d
    x = F.pad(x, (0, 0, *(pad or (T // 2, T // 2))))
    w = c.weight.permute(2, 1, 0).reshape(k * c.in_channels, c.out_channels)
    return torch.cat([x[:, i * d:i * d - T] for i in range(k - 1)] + [x[:, T:]], 2) @ w + c.bias


def buf(a): return torch.from_numpy(np.asarray(a, np.float32).copy())


# ---------------------------------------------------------------- S3 tokenizer v2, 25 Hz

class TokBlock(nn.Module):
    def __init__(s, d=1280, h=20):
        super().__init__()
        s.h = h
        s.attn = nn.Module()
        s.attn.query, s.attn.key, s.attn.value, s.attn.out = nn.Linear(d, d), nn.Linear(d, d, bias=False), nn.Linear(d, d), nn.Linear(d, d)
        s.attn.fsmn_block = nn.Conv1d(d, d, 31, padding=15, groups=d, bias=False)
        s.attn_ln, s.mlp_ln = nn.LayerNorm(d), nn.LayerNorm(d)
        s.mlp = nn.Sequential(nn.Linear(d, 4 * d), nn.GELU(), nn.Linear(4 * d, d))

    def forward(s, x, cos, sin):
        n = s.attn_ln(x)
        sh = lambda y: y.reshape(1, -1, s.h, 64).transpose(1, 2)
        rot = lambda y: y * cos + torch.cat((-y[..., 32:], y[..., :32]), -1) * sin
        q, k, v = rot(sh(s.attn.query(n))), rot(sh(s.attn.key(n))), s.attn.value(n)
        w = torch.softmax(q @ k.transpose(2, 3) * 0.125, -1) @ sh(v)
        mem = s.attn.fsmn_block(v.transpose(1, 2)).transpose(1, 2) + v
        x = x + s.attn.out(w.transpose(1, 2).reshape(1, -1, 1280)) + mem
        return x + s.mlp(s.mlp_ln(x))


class Tokenizer(nn.Module):
    """wav16 [1,N], N a multiple of 640; peak [1] -> tokens int64 [1,N/640], top [1].
    The log-mel floor is 8 below the loudest bin (log10 power).  Upstream takes that maximum over the whole input; a caller
    working in windows passes the maximum seen so far as `peak`, or -10 for upstream behaviour, and gets the window's own as `top`."""
    def __init__(s, sd):
        super().__init__()
        s.encoder, s.quantizer = nn.Module(), nn.Module()
        s.encoder.conv1, s.encoder.conv2 = nn.Conv1d(128, 1280, 3, 2, 1), nn.Conv1d(1280, 1280, 3, 2, 1)
        s.encoder.blocks = nn.ModuleList(TokBlock() for _ in range(6))
        s.quantizer._codebook = nn.Module(); s.quantizer._codebook.project_down = nn.Linear(1280, 8)
        load(s, {k: v for k, v in sd.items() if k not in ("tokenizer._mel_filters", "tokenizer.window")}, "tokenizer.")
        s.register_buffer("mel", sd["tokenizer._mel_filters"].clone(), persistent=False)
        s.register_buffer("dft", buf(dft_rows(400, hann(400)))[:, None], persistent=False)
        s.register_buffer("freq", buf(1.0 / 10000.0 ** (np.arange(0, 64, 2) / 64)), persistent=False)
        s.register_buffer("pow3", 3.0 ** torch.arange(8), persistent=False)

    def logmel(s, wav, peak):
        x = F.pad(wav[:, None], (200, 200), mode="reflect")
        c = F.conv1d(x, s.dft, stride=160)[:, :, :-1]
        m = torch.log10(torch.clamp(s.mel @ (c[:, :201] ** 2 + c[:, 201:] ** 2), min=1e-10))
        top = m.amax((1, 2))
        return (torch.maximum(m, torch.maximum(top, peak)[:, None, None] - 8.0) + 4.0) / 4.0, top

    def forward(s, wav, peak):
        m, top = s.logmel(wav, peak)
        x = F.gelu(s.encoder.conv1(m))
        x = F.gelu(s.encoder.conv2(x)).transpose(1, 2)
        a = torch.arange(x.shape[1], device=x.device).to(x.dtype)[:, None] * s.freq
        a = torch.cat((a, a), -1); cos, sin = a.cos(), a.sin()
        for b in s.encoder.blocks: x = b(x, cos, sin)
        h = torch.round(torch.tanh(s.quantizer._codebook.project_down(x)) * 0.9990000128746033) + 1.0
        return (h * s.pow3).sum(-1).to(torch.int64), top


# ---------------------------------------------------------------- reference features

class PromptMel(nn.Module):
    """wav24 [1,N], N a multiple of 480 -> log-mel [1,80,N/480]"""
    def __init__(s):
        super().__init__()
        import librosa
        s.register_buffer("mel", buf(librosa.filters.mel(sr=24000, n_fft=1920, n_mels=80, fmin=0, fmax=8000)))
        s.register_buffer("dft", buf(dft_rows(1920, hann(1920)))[:, None])

    def forward(s, wav):
        c = F.conv1d(F.pad(wav[:, None], (720, 720), mode="reflect"), s.dft, stride=480)
        return torch.log(torch.clamp(s.mel @ torch.sqrt(c[:, :961] ** 2 + c[:, 961:] ** 2 + 1e-9), min=1e-5))


class Speaker(nn.Module):
    """wav16 [1,N] (any length from about 0.5 s) -> CAMPPlus x-vector [1,192]"""
    def __init__(s, sd, net):
        super().__init__()
        import torchaudio.compliance.kaldi as K
        s.net = net  # upstream CAMPPlus module; only its segment pooling is replaced, see forward
        n = 400
        dc = np.eye(n) - 1.0 / n
        pre = np.eye(n) - 0.97 * np.eye(n, k=-1); pre[0, 0] = 0.03
        povey = (0.5 - 0.5 * np.cos(2 * np.pi * np.arange(n) / (n - 1))) ** 0.85
        s.register_buffer("dft", buf(dft_rows(512, np.ones(n)) @ np.diag(povey) @ pre @ dc)[:, None])
        bank = K.get_mel_banks(80, 512, 16000.0, 20.0, 0.0, 100.0, -500.0, 1.0)[0]
        s.register_buffer("bank", F.pad(bank, (0, 1)).float())
        for m in net.modules():
            if type(m).__name__ == "CAMLayer": m.seg_pooling = seg_pooling

    def fbank(s, wav):
        c = F.conv1d(wav[:, None], s.dft, stride=160)
        m = torch.log(torch.clamp(s.bank @ (c[:, :257] ** 2 + c[:, 257:] ** 2), min=1.1920928955078125e-07))
        return (m - m.mean(-1, keepdim=True)).transpose(1, 2)

    def forward(s, wav): return s.net(s.fbank(wav))


def seg_pooling(x, n=100):
    """Mean over blocks of n frames, repeated back; the last block averages only the frames it has."""
    t = x.shape[-1]
    pad = (n - t % n) % n
    y = F.pad(x, (0, pad)).reshape(1, x.shape[1], -1, n).sum(-1, keepdim=True)
    c = F.pad(torch.ones_like(x[:, :1]), (0, pad)).reshape(1, 1, -1, n).sum(-1, keepdim=True)
    return (y / c).expand(-1, -1, -1, n).reshape(1, x.shape[1], -1)[..., :t]


# ---------------------------------------------------------------- flow: token encoder

class RelLayer(nn.Module):
    def __init__(s, d=512, h=8):
        super().__init__()
        s.self_attn = nn.Module()
        for n in ("linear_q", "linear_k", "linear_v", "linear_out"): setattr(s.self_attn, n, nn.Linear(d, d))
        s.self_attn.linear_pos = nn.Linear(d, d, bias=False)
        s.self_attn.pos_bias_u, s.self_attn.pos_bias_v = nn.Parameter(torch.zeros(h, d // h)), nn.Parameter(torch.zeros(h, d // h))
        s.feed_forward = nn.Module(); s.feed_forward.w_1, s.feed_forward.w_2 = nn.Linear(d, 2048), nn.Linear(2048, d)
        s.norm_ff, s.norm_mha = nn.LayerNorm(d, eps=1e-12), nn.LayerNorm(d, eps=1e-12)

    def forward(s, x, pos):
        a, n, t = s.self_attn, s.norm_mha(x), x.shape[1]
        sh = lambda y: y.reshape(1, -1, 8, 64).transpose(1, 2)
        q, k, v, p = sh(a.linear_q(n)), sh(a.linear_k(n)), sh(a.linear_v(n)), sh(a.linear_pos(pos))
        ac = (q + a.pos_bias_u[None, :, None]) @ k.transpose(2, 3)
        bd = (q + a.pos_bias_v[None, :, None]) @ p.transpose(2, 3)      # [1,8,t,2t-1], column c is offset i-j = t-1-c
        bd = F.pad(bd, (1, 0)).reshape(1, 8, -1, t)[:, :, 1:].reshape(1, 8, t, -1)[..., :t]
        w = torch.softmax((ac + bd) * 0.125, -1) @ v
        x = x + a.linear_out(w.transpose(1, 2).reshape(1, -1, 512))
        return x + s.feed_forward.w_2(F.silu(s.feed_forward.w_1(s.norm_ff(x))))


class FlowEncoder(nn.Module):
    """token int64 [1,T], xvector [1,192] -> mu [1,80,2T], spk [1,80].  The last 6 frames of mu lack their 3-token lookahead."""
    def __init__(s, sd):
        super().__init__()
        e = s.encoder = nn.Module()
        lin = lambda: nn.Sequential(nn.Linear(512, 512), nn.LayerNorm(512))
        e.embed, e.up_embed = nn.Module(), nn.Module(); e.embed.out, e.up_embed.out = lin(), lin()
        e.pre_lookahead_layer = nn.Module(); e.pre_lookahead_layer.conv1, e.pre_lookahead_layer.conv2 = nn.Conv1d(512, 512, 4), nn.Conv1d(512, 512, 3)
        e.encoders, e.up_encoders = nn.ModuleList(RelLayer() for _ in range(6)), nn.ModuleList(RelLayer() for _ in range(4))
        e.up_layer = nn.Module(); e.up_layer.conv = nn.Conv1d(512, 512, 5)
        e.after_norm = nn.LayerNorm(512)
        s.input_embedding, s.spk_embed_affine_layer, s.encoder_proj = nn.Embedding(6561, 512), nn.Linear(192, 80), nn.Linear(512, 80)
        load(s, {k: v for k, v in sd.items() if not k.startswith("flow.decoder.")}, "flow.")
        s.register_buffer("div", torch.exp(torch.arange(0, 512, 2).float() * -(math.log(10000.0) / 512)), persistent=False)

    def pos(s, t):
        a = (t - 1 - torch.arange(2 * t - 1, device=s.div.device)).to(s.div.dtype)[:, None] * s.div
        return torch.stack((a.sin(), a.cos()), -1).reshape(1, -1, 512)

    def forward(s, token, xvector):
        e, sc = s.encoder, 512 ** 0.5
        x = e.embed.out(s.input_embedding(token)) * sc
        p = s.pos(x.shape[1])
        y = F.leaky_relu(e.pre_lookahead_layer.conv1(F.pad(x.transpose(1, 2), (0, 3))))
        x = x + e.pre_lookahead_layer.conv2(F.pad(y, (2, 0))).transpose(1, 2)
        for l in e.encoders: x = l(x, p)
        y = x.transpose(1, 2)[..., None].expand(-1, -1, -1, 2).reshape(1, 512, -1)
        x = e.up_embed.out(e.up_layer.conv(F.pad(y, (4, 0))).transpose(1, 2)) * sc
        p = s.pos(x.shape[1])
        for l in e.up_encoders: x = l(x, p)
        spk = s.spk_embed_affine_layer(xvector / torch.clamp(xvector.norm(dim=1, keepdim=True), min=1e-12))
        return s.encoder_proj(e.after_norm(x)).transpose(1, 2), spk


# ---------------------------------------------------------------- flow: estimator

class Attn(nn.Module):
    def __init__(s):
        super().__init__()
        s.to_q, s.to_k, s.to_v = (nn.Linear(256, 512, bias=False) for _ in range(3))
        s.to_out = nn.ModuleList([nn.Linear(512, 256)])

    def forward(s, x, c=None):
        b = x.shape[0]
        sh = lambda y: y.reshape(b, -1, 8, 64).transpose(1, 2)
        q, k, v = sh(s.to_q(x)), sh(s.to_k(x)), sh(s.to_v(x))
        w = torch.softmax(q @ k.transpose(2, 3) * 0.125, -1) @ v if c is None else c.attend(q, k, v)
        return s.to_out[0](w.transpose(1, 2).reshape(b, -1, 512))


class DitBlock(nn.Module):
    def __init__(s):
        super().__init__()
        s.norm1, s.norm3, s.attn1 = nn.LayerNorm(256), nn.LayerNorm(256), Attn()
        s.ff = nn.Module(); g = nn.Module(); g.proj = nn.Linear(256, 1024)
        s.ff.net = nn.ModuleList([g, nn.Identity(), nn.Linear(1024, 256)])

    def forward(s, x, c=None):
        x = x + s.attn1(s.norm1(x), c)
        return x + s.ff.net[2](F.gelu(s.ff.net[0].proj(s.norm3(x))))


class CausalConv(nn.Conv1d):
    def forward(s, x, c=None):
        x = (F.pad(x, (2, 0)) if c is None else c.conv(x)).transpose(1, 2)
        return conv(x, s, (0, 0)).transpose(1, 2)


class CausalBlock(nn.Module):
    def __init__(s, i, o):
        super().__init__()
        s.block = nn.ModuleList([CausalConv(i, o, 3), nn.Identity(), nn.LayerNorm(o)])

    def forward(s, x, c=None): return F.mish(s.block[2](s.block[0](x, c).transpose(1, 2)).transpose(1, 2))


class Res(nn.Module):
    def __init__(s, i, o=256):
        super().__init__()
        s.mlp = nn.Sequential(nn.Mish(), nn.Linear(1024, o))
        s.block1, s.block2, s.res_conv = CausalBlock(i, o), CausalBlock(o, o), nn.Conv1d(i, o, 1)

    def forward(s, x, t, c=None): return s.block2(s.block1(x, c) + s.mlp(t)[..., None], c) + s.res_conv(x)


class Prefix:
    """The part of the estimator's state that later frames need: keys and values of 56 attention layers and the last two
    input frames of 31 causal convolutions.  `Prefix()` records them, `Prefix(k, v, conv)` replays them in the same order."""
    CONV = [320, 256, 256] + [256, 256] * 12 + [512, 256, 256, 256]

    def __init__(s, k=None, v=None, conv=None):
        s.save, s.k, s.v, s.c = k is None, [], [], []
        if k is not None: s.k, s.v, s.c = list(torch.split(k, 1)), list(torch.split(v, 1)), list(torch.split(conv, s.CONV, 1))

    def attend(s, q, k, v):
        """softmax(q K' / 8) V over stored and current frames. The stored part is long and changes every layer, so it is always
        the left factor: ONNX Runtime repacks the right factor on each call, and this way that is the short one."""
        if s.save:
            s.k.append(k); s.v.append(v.transpose(2, 3)); return torch.softmax(q @ k.transpose(2, 3) * 0.125, -1) @ v
        K, V = s.k.pop(0), s.v.pop(0); P = K.shape[2]                              # [1,8,P,64], [1,8,64,P]
        w = torch.softmax(torch.cat((K @ q.transpose(2, 3), k @ q.transpose(2, 3)), 2).transpose(2, 3) * 0.125, -1)
        return (V @ w[..., :P].transpose(2, 3)).transpose(2, 3) + w[..., P:] @ v

    def conv(s, x):
        if s.save: s.c.append(x[..., -2:]); return F.pad(x, (2, 0))
        return torch.cat((s.c.pop(0), x), 2)

    def tensors(s): return torch.cat(s.k), torch.cat(s.v), torch.cat(s.c, 1)


class Estimator(nn.Module):
    """One network evaluation.  x, mu, cond [B,80,T]; spk [B,80]; t (and r for mean-flow) [B] -> v [B,80,T].
    std: call with B=2, row 1 = zeros for mu/spk/cond, and mix v = 1.7*v0 - 0.7*v1.  mf: B=1."""
    def __init__(s, sd, meanflow):
        super().__init__()
        tf = lambda: nn.ModuleList(DitBlock() for _ in range(4))
        s.time_mlp = nn.Module(); s.time_mlp.linear_1, s.time_mlp.linear_2 = nn.Linear(320, 1024), nn.Linear(1024, 1024)
        s.down_blocks = nn.ModuleList([nn.ModuleList([Res(320), tf(), CausalConv(256, 256, 3)])])
        s.mid_blocks = nn.ModuleList(nn.ModuleList([Res(256), tf()]) for _ in range(12))
        s.up_blocks = nn.ModuleList([nn.ModuleList([Res(512), tf(), CausalConv(256, 256, 3)])])
        s.final_block, s.final_proj = CausalBlock(256, 256), nn.Conv1d(256, 80, 1)
        s.time_embed_mixer = nn.Linear(2048, 1024, bias=False) if meanflow else None
        load(s, sd, "flow.decoder.estimator.")
        s.register_buffer("freq", 1000.0 * torch.exp(torch.arange(160).float() * -(math.log(10000) / 159)), persistent=False)

    def embed(s, t):
        a = t[:, None] * s.freq
        return s.time_mlp.linear_2(F.silu(s.time_mlp.linear_1(torch.cat((a.sin(), a.cos()), -1))))

    def run(s, res, blocks, x, t, c):
        x = res(x, t, c).transpose(1, 2)
        for b in blocks: x = b(x, c)
        return x.transpose(1, 2)

    def forward(s, x, mu, spk, cond, t, r=None, c=None):
        t = s.embed(t)
        if s.time_embed_mixer is not None: t = s.time_embed_mixer(torch.cat((t, s.embed(r)), 1))
        x = torch.cat((x, mu, spk[..., None].expand(-1, -1, x.shape[-1]), cond), 1)
        res, blocks, down = s.down_blocks[0]
        skip = s.run(res, blocks, x, t, c); x = down(skip, c)
        for res, blocks in s.mid_blocks: x = s.run(res, blocks, x, t, c)
        res, blocks, up = s.up_blocks[0]
        x = up(s.run(res, blocks, torch.cat((x, skip), 1), t, c), c)
        return s.final_proj(s.final_block(x, c))


class Prompt(nn.Module):
    """Estimator over the voice prompt alone: ..., -> v [1,80,P], keys [56,8,P,64], values [56,8,64,P], conv [1,8256,2]"""
    def __init__(s, est): super().__init__(); s.est = est
    def forward(s, x, mu, spk, cond, t, r):
        c = Prefix(); v = s.est(x, mu, spk, cond, t, r, c); return v, *c.tensors()


class Cached(nn.Module):
    """Estimator over the frames after the prompt, which attend to the prompt's stored keys and values."""
    def __init__(s, est): super().__init__(); s.est = est
    def forward(s, x, mu, spk, cond, t, r, keys, values, conv): return s.est(x, mu, spk, cond, t, r, Prefix(keys, values, conv))


# ---------------------------------------------------------------- HiFT vocoder
# Upstream drives the vocoder with an F0 predictor, a harmonic oscillator and noise. In the released weights the predictor
# has collapsed: it never returns more than 1 Hz (check.py measures it) and the oscillator only runs above 10 Hz, so the
# source is always tanh(bias + noise * 0.0001), a constant with faint noise. That noise changes the output by about -40 dB
# and no score by more than 0.01, so it is left out; what the source branch then adds is one constant vector per stage.

class SnakeRes(nn.Module):
    def __init__(s, ch, k):
        super().__init__()
        s.convs1 = nn.ModuleList(nn.Conv1d(ch, ch, k, dilation=d, padding=(k - 1) * d // 2) for d in (1, 3, 5))
        s.convs2 = nn.ModuleList(nn.Conv1d(ch, ch, k, padding=(k - 1) // 2) for _ in range(3))
        def act():
            m = nn.Module(); m.alpha = nn.Parameter(torch.ones(ch)); return m
        s.activations1, s.activations2 = nn.ModuleList(act() for _ in range(3)), nn.ModuleList(act() for _ in range(3))

    def forward(s, x):                                              # [1,T,ch]
        def snake(x, m):
            y = torch.sin(x * m.alpha)
            return x + y * y * (1.0 / (m.alpha + 1e-9))
        for c1, c2, a1, a2 in zip(s.convs1, s.convs2, s.activations1, s.activations2):
            x = x + conv(snake(conv(snake(x, a1), c1), a2), c2)
        return x


class Hift(nn.Module):
    """mel [1,80,T] -> wav [1,480T] at 24 kHz. Each output frame depends on the 12 mel frames either side."""
    def __init__(s, sd):
        super().__init__()
        s.conv_pre, s.conv_post = nn.Conv1d(80, 512, 7, padding=3), nn.Conv1d(64, 18, 7, padding=3)
        s.ups = nn.ModuleList(nn.ConvTranspose1d(512 >> i, 256 >> i, k, u, padding=(k - u) // 2) for i, (u, k) in enumerate(((8, 16), (5, 11), (3, 7))))
        s.resblocks = nn.ModuleList(SnakeRes(256 >> i, k) for i in range(3) for k in (3, 7, 11))
        s.source_downs = nn.ModuleList([nn.Conv1d(18, 256, 30, 15, padding=7), nn.Conv1d(18, 128, 6, 3, padding=1), nn.Conv1d(18, 64, 1)])
        s.source_resblocks = nn.ModuleList(SnakeRes(256 >> i, k) for i, k in enumerate((7, 7, 11)))
        load(s, {k: v for k, v in fold_weight_norm(sd).items() if not k.startswith(("mel2wav.f0_predictor.", "mel2wav.m_source."))}, "mel2wav.")
        w = hann(16)
        k, n = np.arange(9)[:, None], np.arange(16)[None]
        a, g = 2 * np.pi * k * n / 16, np.where((k == 0) | (k == 8), 1, 2) / 16
        s.register_buffer("idft", buf(np.concatenate([g * np.cos(a), -g * np.sin(a)]) * w)[:, None], persistent=False)
        s.register_buffer("env", buf(w ** 2)[None, None], persistent=False)
        with torch.no_grad():                                          # steady state of the source branch, taken far from the edges
            stft = buf(dft_rows(16, w).sum(1))[None, :, None] * torch.tanh(sd["mel2wav.m_source.l_linear.bias"])
            for i in range(3):
                y = s.source_resblocks[i](s.source_downs[i](stft.expand(1, 18, 6000)).transpose(1, 2))
                s.register_buffer(f"src{i}", y[:, y.shape[1] // 2:y.shape[1] // 2 + 1].clone(), persistent=False)
        del s.source_downs, s.source_resblocks

    def forward(s, mel):
        x = conv(mel.transpose(1, 2), s.conv_pre)
        for i, src in enumerate((s.src0, s.src1, s.src2)):
            x = s.ups[i](F.leaky_relu(x, 0.1).transpose(1, 2))
            if i == 2: x = F.pad(x, (1, 0), mode="reflect")
            x = x.transpose(1, 2) + src
            x = (s.resblocks[3 * i](x) + s.resblocks[3 * i + 1](x) + s.resblocks[3 * i + 2](x)) / 3
        x = conv(F.leaky_relu(x), s.conv_post).transpose(1, 2)
        mag, ph = torch.clamp(torch.exp(x[:, :9]), max=100.0), torch.sin(x[:, 9:])
        spec = torch.cat((mag * torch.cos(ph), mag * torch.sin(ph)), 1)
        y = F.conv_transpose1d(spec, s.idft, stride=4) / F.conv_transpose1d(torch.ones_like(spec[:, :1]), s.env, stride=4).clamp(min=1e-3)
        return torch.clamp(y[:, 0, 8:-8], -0.99, 0.99)


def build(sd, kind):
    return dict(encoder=FlowEncoder(sd), estimator=Estimator(sd, kind == "mf"))
