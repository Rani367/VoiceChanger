"""MeanVC 2 in plain PyTorch: Fast-U2++ content encoder, mean-flow DiT, Vocos.

Re-implemented from github.com/ASLP-lab/MeanVC2 (runtime/src) and from the TorchScript source text inside
fastu2pp_160ms.pt and vocos.pt. Written so that every module exports to ONNX with fixed or simple dynamic shapes.
"""
import json, math, pathlib
import numpy as np, torch, torch.nn as nn, torch.nn.functional as F
from safetensors.torch import load_file
from torchscript_weights import read, flatten

ROOT = pathlib.Path(__file__).resolve().parents[3]
SRC = ROOT / "models/src/meanvc2"


# ---------------------------------------------------------------- content encoder (WeNet conformer, first 6 blocks)
class ConvModule(nn.Module):
    def __init__(s, d=256, k=9):
        super().__init__()
        s.pointwise_conv1, s.depthwise_conv = nn.Conv1d(d, 2 * d, 1), nn.Conv1d(d, d, k, groups=d)
        s.norm, s.pointwise_conv2 = nn.LayerNorm(d), nn.Conv1d(d, d, 1)

    def forward(s, x, cache):  # cache [1,256,8]: the inputs of the last 8 frames, before pointwise_conv1
        x = torch.cat([cache, x.transpose(1, 2)], 2)
        y = s.depthwise_conv(F.glu(s.pointwise_conv1(x), 1)).transpose(1, 2)
        return s.pointwise_conv2(F.silu(s.norm(y)).transpose(1, 2)).transpose(1, 2), x[:, :, -8:]


class SelfAttention(nn.Module):
    def __init__(s, d=256, h=4):
        super().__init__()
        s.h, s.dk = h, d // h
        s.linear_q, s.linear_k, s.linear_v, s.linear_out = (nn.Linear(d, d) for _ in range(4))
        s.linear_pos = nn.Linear(d, d, bias=False)
        s.pos_bias_u, s.pos_bias_v = nn.Parameter(torch.zeros(h, s.dk)), nn.Parameter(torch.zeros(h, s.dk))

    def forward(s, x, cache, pos):  # cache [1,4,C,128] = keys then values; pos [1,C+T,256] absolute sinusoids
        split = lambda y: y.reshape(1, -1, s.h, s.dk).transpose(1, 2)
        q, k, v = split(s.linear_q(x)), split(s.linear_k(x)), split(s.linear_v(x))
        k, v = torch.cat([cache[..., :s.dk], k], 2), torch.cat([cache[..., s.dk:], v], 2)
        p = split(s.linear_pos(pos))
        score = (q + s.pos_bias_u[:, None]) @ k.transpose(-2, -1) + (q + s.pos_bias_v[:, None]) @ p.transpose(-2, -1)
        y = (score / math.sqrt(s.dk)).softmax(-1) @ v
        return s.linear_out(y.transpose(1, 2).reshape(1, -1, s.h * s.dk)), torch.cat([k, v], -1)


class FeedForwardSilu(nn.Module):
    def __init__(s, d=256, m=2048):
        super().__init__(); s.w_1, s.w_2 = nn.Linear(d, m), nn.Linear(m, d)

    def forward(s, x): return s.w_2(F.silu(s.w_1(x)))


class ConformerBlock(nn.Module):
    def __init__(s, d=256):
        super().__init__()
        s.self_attn, s.feed_forward, s.feed_forward_macaron, s.conv = SelfAttention(), FeedForwardSilu(), FeedForwardSilu(), ConvModule()
        s.norm_ff, s.norm_mha, s.norm_ff_macaron, s.norm_conv, s.norm_final = (nn.LayerNorm(d) for _ in range(5))

    def forward(s, x, att, cnn, pos):
        x = x + 0.5 * s.feed_forward_macaron(s.norm_ff_macaron(x))
        y, att = s.self_attn(s.norm_mha(x), att, pos); x = x + y
        y, cnn = s.conv(s.norm_conv(x), cnn); x = x + y
        return s.norm_final(x + 0.5 * s.feed_forward(s.norm_ff(x))), att, cnn


class ContentEncoder(nn.Module):
    """fbank [1,4T+3,80] -> bn [1,T,256]. The attention cache keeps the length C it was given."""
    def __init__(s, layers=6, d=256):
        super().__init__()
        s.conv1, s.conv2, s.out = nn.Conv2d(1, d, 3, 2), nn.Conv2d(d, d, 3, 2), nn.Linear(d * 19, d)
        s.encoders, s.after_norm = nn.ModuleList(ConformerBlock() for _ in range(layers)), nn.LayerNorm(d)
        s.register_buffer("pe", torch.zeros(5000, d))

    def forward(s, fbank, offset, att_cache, cnn_cache):
        x = F.relu(s.conv2(F.relu(s.conv1(fbank[:, None]))))
        x = s.out(x.transpose(1, 2).flatten(2)) * 16.0
        C = att_cache.shape[2]; n = C + x.shape[1]
        pos = s.pe[(offset - C) + torch.arange(n)][None]
        att, cnn = [], []
        for i, layer in enumerate(s.encoders):
            x, a, c = layer(x, att_cache[i:i + 1], cnn_cache[i], pos)
            att.append(a[:, :, -C:]); cnn.append(c[None])
        return s.after_norm(x), torch.cat(att), torch.cat(cnn)


def load_encoder():
    w = {}
    for k, v in flatten(read(SRC / "fastu2pp_160ms.pt").m.encoder).items():
        k = k.replace("embed.conv.0.", "conv1.").replace("embed.conv.2.", "conv2.").replace("embed.out.0.", "out.").replace("conv_module.streaming_conv.", "conv.")
        if k == "embed.pos_enc.pe": k, v = "pe", v[0]
        if "non_streaming" in k or (k.startswith("encoders.") and int(k.split(".")[1]) > 5): continue
        w[k] = v
    m = ContentEncoder(); m.load_state_dict(w, strict=True)
    return m.eval()


# ---------------------------------------------------------------- mean-flow DiT
class Mlp2(nn.Sequential):
    def __init__(s, a, b, c): super().__init__(nn.Linear(a, b), nn.SiLU(), nn.Linear(b, c))


class VoiceMemory(nn.Module):
    """Speaker embedding [B,256] -> 32 timbre tokens (keys, values), already projected and split into 4 heads."""
    def __init__(s, d=256, slots=32):
        super().__init__()
        s.slots, s.mlp_k, s.mlp_v = slots, Mlp2(d, d, slots * d), Mlp2(d, d, slots * d)
        s.k_prior, s.v_prior = nn.Parameter(torch.zeros(slots, d)), nn.Parameter(torch.zeros(slots, d))
        s.norm_k, s.norm_v = nn.LayerNorm(d), nn.LayerNorm(d)
        s.k_proj, s.v_proj = nn.Linear(d, 128), nn.Linear(d, 128)

    def forward(s, spk):
        def side(mlp, prior, norm, proj):
            m = norm(mlp(spk).reshape(-1, s.slots, 256) + torch.tanh(prior)[None])
            return proj(m).reshape(-1, s.slots, 4, 32).transpose(1, 2)
        return side(s.mlp_k, s.k_prior, s.norm_k, s.k_proj), side(s.mlp_v, s.v_prior, s.norm_v, s.v_proj)


def time_features(t):  # [B] -> [B,256]
    f = torch.exp(torch.arange(128, dtype=torch.float32, device=t.device) * -(math.log(10000) / 127))
    a = 1000 * t[:, None] * f[None]
    return torch.cat([a.sin(), a.cos()], -1)


def rope(n, dim=64):
    a = torch.arange(n, dtype=torch.float32)[:, None] / (10000 ** (torch.arange(0, dim, 2, dtype=torch.float32) / dim))[None]
    a = a.repeat_interleave(2, 1)
    return a.cos(), a.sin()


def rotate(x, cos, sin):  # x [B,H,T,64], interleaved pairs
    y = torch.stack([-x[..., 1::2], x[..., 0::2]], -1).flatten(-2)
    return x * cos + y * sin


class Block(nn.Module):
    def __init__(s, d=512, h=2, dh=64):
        super().__init__()
        s.h, s.dh = h, dh
        s.mod = nn.Linear(d, 6 * d)
        s.to_q, s.to_k, s.to_v, s.to_out = nn.Linear(d, h * dh), nn.Linear(d, h * dh), nn.Linear(d, h * dh), nn.Linear(h * dh, d)
        s.q_scale, s.k_scale = nn.Parameter(torch.ones(dh)), nn.Parameter(torch.ones(dh))
        s.ff1, s.ff2 = nn.Linear(d, 2 * d), nn.Linear(2 * d, d)

    def forward(s, x, emb, bias, cos, sin, past=None):
        """bias [Q,K] is added to the attention scores. past = (k, v), un-rotated. Returns the un-rotated k, v of x."""
        B, T, _ = x.shape
        shift1, scale1, gate1, shift2, scale2, gate2 = s.mod(F.silu(emb))[:, None].chunk(6, -1)
        y = F.layer_norm(x, (512,), eps=1e-6) * (1 + scale1) + shift1
        split = lambda z: z.reshape(B, T, s.h, s.dh).transpose(1, 2)
        rms = lambda z, w: z * torch.rsqrt((z * z).mean(-1, keepdim=True) + 1e-6) * w
        q, k, v = rms(split(s.to_q(y)), s.q_scale), rms(split(s.to_k(y)), s.k_scale), split(s.to_v(y))
        ka, va = (k, v) if past is None else (torch.cat([past[0], k], 2), torch.cat([past[1], v], 2))
        K = ka.shape[2]
        score = rotate(q, cos[K - T:K], sin[K - T:K]) @ rotate(ka, cos[:K], sin[:K]).transpose(-2, -1) / math.sqrt(s.dh) + bias
        x = x + gate1 * s.to_out((score.softmax(-1) @ va).transpose(1, 2).reshape(B, T, s.h * s.dh))
        y = F.layer_norm(x, (512,), eps=1e-6) * (1 + scale2) + shift2
        return x + gate2 * s.ff2(F.gelu(s.ff1(y), approximate="tanh")), k, v


PAST, FUTURE = (2, 2, 1, 1), (1, 0, 0, 0)  # chunks each layer looks back; future blocks each layer looks ahead


class DiT(nn.Module):
    def __init__(s, chunk, block=4, d=512):
        super().__init__()
        s.chunk, s.block = chunk, block
        s.time_t, s.time_r = Mlp2(256, d, d), Mlp2(256, d, d)
        s.voice = VoiceMemory()
        s.q_proj, s.o_proj, s.o_norm = nn.Linear(256, 128), nn.Linear(128, 256), nn.LayerNorm(256)
        s.embed = nn.Linear(80 + 256 * 2, d)
        s.blocks = nn.ModuleList(Block() for _ in range(4))
        s.mod_out, s.proj_out = nn.Linear(d, 2 * d), nn.Linear(d, 80)

    def condition(s, bn, tk, tv):  # content frames query the 32 timbre tokens
        B, T, _ = bn.shape
        a = s.q_proj(bn).reshape(B, T, 4, 32).transpose(1, 2) @ tk.transpose(-2, -1) * 32 ** -0.5
        return s.o_norm(s.o_proj((a.softmax(-1) @ tv).transpose(1, 2).reshape(B, T, 128)))

    def head(s, x, emb):
        scale, shift = s.mod_out(F.silu(emb))[:, None].chunk(2, -1)
        return s.proj_out(F.layer_norm(x, (512,), eps=1e-6) * (1 + scale) + shift)

    def mask(s, n, layer):
        i = torch.arange(n); c = i // s.chunk; q, k = c[:, None], c[None]
        ok = ((k <= q) & (k >= q - PAST[layer])) | ((k == q + 1) & ((i % s.chunk)[None] < s.block * FUTURE[layer]))
        return torch.zeros(n, n).masked_fill(~ok, float("-inf"))

    def full(s, x, t, r, bn, spk, uncond=False):
        """Whole utterance at one time step, as in training. x [B,T,80], bn [B,T,256], spk [B,256]."""
        T = x.shape[1]; emb = s.time_t(time_features(t)) + s.time_r(time_features(r))
        c = s.condition(bn, *s.voice(spk)); p = spk[:, None].expand(-1, T, -1)
        if uncond: c, p = torch.zeros_like(c), torch.zeros_like(p)
        x = s.embed(torch.cat([x, c, p], -1)); cos, sin = (a.to(x.device) for a in rope(T))
        for i, b in enumerate(s.blocks): x = b(x, emb, s.mask(T, i).to(x.device), cos, sin)[0]
        return s.head(x, emb)


class DiTStep(nn.Module):
    """One streaming evaluation. cache [4,2,2,2*chunk,64] = layer, key/value, head, past frame; cache_bias [2*chunk]
    is 0 where the past frame exists and -1e9 where it does not (start of stream)."""
    def __init__(s, dit): super().__init__(); s.d = dit

    def forward(s, x, t, r, bn, spk, timbre_k, timbre_v, cache, cache_bias):
        d = s.d; C, B = d.chunk, d.block; T = C + B; H = 2 * C
        emb = d.time_t(time_features(t)) + d.time_r(time_features(r))
        h = d.embed(torch.cat([x, d.condition(bn, timbre_k, timbre_v), spk[:, None].expand(-1, T, -1)], -1))
        cos, sin = rope(H + T); new = []
        for i, b in enumerate(d.blocks):
            P = PAST[i] * C
            # Rows are the T query frames, columns the P past frames then the T new frames. The future block only
            # influences the current chunk through layer 0, so its own rows never matter beyond that.
            m = torch.zeros(T, P + T)
            if not FUTURE[i]: m[:C, P + C:] = -1e9
            m[C:, :C] = -1e9  # the future block belongs to the next chunk: one chunk less history
            bias = m + torch.cat([cache_bias[H - P:], torch.zeros(T)])[None]
            h, k, v = b(h, emb, bias, cos, sin, (cache[i:i + 1, 0, :, H - P:], cache[i:i + 1, 1, :, H - P:]))
            kv = torch.cat([k[:, :, :C], v[:, :, :C]])
            new.append(torch.cat([cache[i, :, :, C:], kv], 2)[None])
        return d.head(h, emb), torch.cat(new)


def load_dit(name="120ms"):
    w = load_file(SRC / f"meanvc2_{name}_40ms.safetensors")
    cfg = json.load(open(SRC / f"config_{name}_40ms.json"))["model"]
    m = DiT(cfg["chunk_size"], cfg["block_size"]); out = {}
    names = {"t_time_embed.time_mlp.": "time_t.", "r_time_embed.time_mlp.": "time_r.", "gtm.": "voice.", "temporal_timbre.k_proj.": "voice.k_proj.",
             "temporal_timbre.v_proj.": "voice.v_proj.", "temporal_timbre.q_proj.": "q_proj.", "temporal_timbre.out_proj.": "o_proj.",
             "temporal_timbre.attn_norm.": "o_norm.", "input_embed.proj.": "embed.", "norm_out.linear.": "mod_out.", "transformer_blocks.": "blocks."}
    unused = []
    for k, v in w.items():
        if k.startswith(("cache_embed.", "rotary_embed.")): unused.append(k); continue
        for a, b in names.items():
            if k.startswith(a): k = b + k[len(a):]; break
        for a, b in ((".attn_norm.linear.", ".mod."), (".attn.to_out.0.", ".to_out."), (".attn.q_norm.weight", ".q_scale"), (".attn.k_norm.weight", ".k_scale"),
                     (".attn.", "."), (".ff.ff.0.0.", ".ff1."), (".ff.ff.2.", ".ff2.")): k = k.replace(a, b)
        out[k] = v.float()
    m.load_state_dict(out, strict=True); m.unused = unused
    return m.eval()


# ---------------------------------------------------------------- Vocos
class ConvNeXt(nn.Module):
    def __init__(s, d=320, m=1536):
        super().__init__()
        s.dwconv, s.norm = nn.Conv1d(d, d, 7, padding=3, groups=d), nn.LayerNorm(d, eps=1e-6)
        s.pwconv1, s.pwconv2, s.gamma = nn.Linear(d, m), nn.Linear(m, d), nn.Parameter(torch.ones(d))

    def forward(s, x): return x + (s.gamma * s.pwconv2(F.gelu(s.pwconv1(s.norm(s.dwconv(x).transpose(1, 2)))))).transpose(1, 2)


class Vocos(nn.Module):
    """mel [1,80,T] in the DiT's -1..1 range -> windowed 640-sample frames [1,T,640]. The caller overlap-adds at hop 160."""
    def __init__(s, d=320):
        super().__init__()
        s.embed, s.norm = nn.Conv1d(80, d, 7, padding=3), nn.LayerNorm(d, eps=1e-6)
        s.convnext, s.final_layer_norm = nn.ModuleList(ConvNeXt() for _ in range(8)), nn.LayerNorm(d, eps=1e-6)
        s.out = nn.Linear(d, 642)
        s.register_buffer("window", torch.zeros(640))
        k, n = torch.arange(321, dtype=torch.float64), torch.arange(640, dtype=torch.float64)
        w = torch.full((321,), 2.0, dtype=torch.float64); w[0] = w[320] = 1  # inverse real DFT as two matrices
        a = 2 * math.pi * k[:, None] * n[None] / 640
        s.register_buffer("icos", (w[:, None] * a.cos() / 640).float(), persistent=False)
        s.register_buffer("isin", (w[:, None] * a.sin() / 640).float(), persistent=False)

    def spectrum(s, mel):
        x = s.norm(s.embed((mel + 1) / 2).transpose(1, 2)).transpose(1, 2)
        for b in s.convnext: x = b(x)
        mag, phase = s.out(s.final_layer_norm(x.transpose(1, 2))).chunk(2, -1)
        mag = mag.exp().clamp(max=100.0)
        return mag * phase.cos(), mag * phase.sin()

    def forward(s, mel):
        re, im = s.spectrum(mel)
        return (re @ s.icos - im @ s.isin) * s.window

    def decode(s, mel):  # whole file, identical to the official torch.istft(center=True)
        re, im = s.spectrum(mel)
        return torch.istft(torch.complex(re, im).transpose(1, 2), 640, 160, 640, s.window)[0]


def load_vocos():
    w = {k.replace("backbone.", "").replace("head.out.", "out.").replace("head.istft.", ""): v for k, v in flatten(read(SRC / "vocos.pt")).items()}
    m = Vocos(); m.load_state_dict(w, strict=True)
    return m.eval()
