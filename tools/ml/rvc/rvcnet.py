"""RVC v2 networks (ContentVec, RMVPE, synthesizer), rewritten small and export-friendly.

Every module keeps the parameter names of the official checkpoints, so the files load directly. Differences from the
official code, all checked by parity.py: weight norm is fused, all-ones masks are gone, relative attention uses one
pad + reshape, and every random number is an input.
"""
import math, pathlib
import torch, torch.nn as nn, torch.nn.functional as F

ROOT = pathlib.Path(__file__).resolve().parents[3]
SRC = ROOT / "models/src/rvc"


def fuse_weight_norm(sd):
    out = {}
    for k, v in sd.items():
        v = v.float()
        if k.endswith("weight_g") or k.endswith("original0"): continue
        if k.endswith("weight_v"): g, base = sd[k[:-1] + "g"].float(), k[:-2]
        elif k.endswith("original1"): g, base = sd[k[:-1] + "0"].float(), k.replace("parametrizations.weight.original1", "weight")
        else: out[k] = v; continue
        out[base] = torch._weight_norm(v, g, 2 if "pos_conv" in k else 0)
    return out


# ---------------------------------------------------------------- ContentVec (HuBERT base, 12 layers, post-norm)
class HubertLayer(nn.Module):
    def __init__(s, d=768, h=12, f=3072):
        super().__init__(); s.h = h
        s.attention = nn.ModuleDict({k: nn.Linear(d, d) for k in ("q_proj", "k_proj", "v_proj", "out_proj")})
        s.layer_norm, s.final_layer_norm = nn.LayerNorm(d), nn.LayerNorm(d)
        s.feed_forward = nn.ModuleDict(dict(intermediate_dense=nn.Linear(d, f), output_dense=nn.Linear(f, d)))

    def forward(s, x):
        a, f = s.attention, s.feed_forward
        q, k, v = (a[n](x).reshape(1, -1, s.h, 64).transpose(1, 2) for n in ("q_proj", "k_proj", "v_proj"))
        w = torch.softmax(q @ k.transpose(2, 3) * (64 ** -0.5), -1)
        x = s.layer_norm(x + a["out_proj"]((w @ v).transpose(1, 2).reshape(1, -1, 768)))
        return s.final_layer_norm(x + f["output_dense"](F.gelu(f["intermediate_dense"](x))))


class ContentVec(nn.Module):
    """audio16k [1, N] -> features [1, (N-400)//320+1, 768] (output of layer 12)."""
    def __init__(s):
        super().__init__()
        ks, st = (10, 3, 3, 3, 3, 2, 2), (5, 2, 2, 2, 2, 2, 2)
        layers = []
        for i, (k, t) in enumerate(zip(ks, st)):
            m = nn.ModuleDict(dict(conv=nn.Conv1d(1 if i == 0 else 512, 512, k, t, bias=False)))
            if i == 0: m["layer_norm"] = nn.GroupNorm(512, 512)
            layers.append(m)
        s.feature_extractor = nn.ModuleDict(dict(conv_layers=nn.ModuleList(layers)))
        s.feature_projection = nn.ModuleDict(dict(layer_norm=nn.LayerNorm(512), projection=nn.Linear(512, 768)))
        s.encoder = nn.ModuleDict(dict(pos_conv_embed=nn.ModuleDict(dict(conv=nn.Conv1d(768, 768, 128, padding=64, groups=16))),
                                       layer_norm=nn.LayerNorm(768), layers=nn.ModuleList(HubertLayer() for _ in range(12))))

    def forward(s, audio):
        x = audio[:, None]
        for i, m in enumerate(s.feature_extractor["conv_layers"]):
            x = m["conv"](x)
            if i == 0: x = m["layer_norm"](x)
            x = F.gelu(x)
        x = s.feature_projection["projection"](s.feature_projection["layer_norm"](x.transpose(1, 2)))
        p = F.gelu(s.encoder["pos_conv_embed"]["conv"](x.transpose(1, 2))[:, :, :-1]).transpose(1, 2)
        x = s.encoder["layer_norm"](x + p)
        for l in s.encoder["layers"]: x = l(x)
        return x


# ---------------------------------------------------------------- RMVPE
class ConvBlockRes(nn.Module):
    def __init__(s, i, o):
        super().__init__()
        c = lambda a: [nn.Conv2d(a, o, 3, padding=1, bias=False), nn.BatchNorm2d(o), nn.ReLU()]
        s.conv = nn.Sequential(*c(i), *c(o))
        s.shortcut = nn.Conv2d(i, o, 1) if i != o else nn.Identity()

    def forward(s, x): return s.conv(x) + s.shortcut(x)


class Block(nn.Module):
    def __init__(s, i, o, n, attr):
        super().__init__(); s.a = attr
        setattr(s, attr, nn.ModuleList(ConvBlockRes(i if k == 0 else o, o) for k in range(n)))

    def forward(s, x):
        for m in getattr(s, s.a): x = m(x)
        return x


class DecBlock(nn.Module):
    def __init__(s, i, o, n):
        super().__init__()
        s.conv1 = nn.Sequential(nn.ConvTranspose2d(i, o, 3, 2, 1, 1, bias=False), nn.BatchNorm2d(o), nn.ReLU())
        s.conv2 = nn.ModuleList(ConvBlockRes(2 * o if k == 0 else o, o) for k in range(n))

    def forward(s, x, skip):
        x = torch.cat((s.conv1(x), skip), 1)
        for m in s.conv2: x = m(x)
        return x


class RMVPE(nn.Module):
    """log-mel [1, 128, T], T a multiple of 32 -> salience [1, T, 360]."""
    def __init__(s):
        super().__init__()
        ch = [1, 16, 32, 64, 128, 256]
        enc = nn.Module(); enc.bn = nn.BatchNorm2d(1); enc.layers = nn.ModuleList(Block(ch[i], ch[i + 1], 4, "conv") for i in range(5))
        mid = nn.Module(); mid.layers = nn.ModuleList(Block(256 if i == 0 else 512, 512, 4, "conv") for i in range(4))
        dec = nn.Module(); dec.layers = nn.ModuleList(DecBlock(512 >> i, 256 >> i, 4) for i in range(5))
        s.unet = nn.Module(); s.unet.encoder, s.unet.intermediate, s.unet.decoder = enc, mid, dec
        s.cnn = nn.Conv2d(16, 3, 3, padding=1)
        gru = nn.Module(); gru.gru = nn.GRU(384, 256, batch_first=True, bidirectional=True)
        s.fc = nn.ModuleList([gru, nn.Linear(512, 360)])

    def forward(s, mel):
        x = s.unet.encoder.bn(mel.transpose(1, 2)[:, None]); skips = []
        for l in s.unet.encoder.layers: x = l(x); skips.append(x); x = F.avg_pool2d(x, 2)
        for l in s.unet.intermediate.layers: x = l(x)
        for l in s.unet.decoder.layers: x = l(x, skips.pop())
        x = s.cnn(x).transpose(1, 2).flatten(2)
        return torch.sigmoid(s.fc[1](s.fc[0].gru(x)[0]))


# ---------------------------------------------------------------- synthesizer
class ChannelNorm(nn.Module):
    def __init__(s, c): super().__init__(); s.gamma, s.beta = nn.Parameter(torch.ones(c)), nn.Parameter(torch.zeros(c))
    def forward(s, x): return F.layer_norm(x.transpose(1, 2), s.gamma.shape, s.gamma, s.beta, 1e-5).transpose(1, 2)


class RelAttention(nn.Module):
    """2 heads of 96, learned relative positions within +-10 frames, attention over the whole window."""
    def __init__(s):
        super().__init__()
        for n in "qkvo": setattr(s, f"conv_{n}", nn.Conv1d(192, 192, 1))
        s.emb_rel_k, s.emb_rel_v = nn.Parameter(torch.zeros(1, 21, 96)), nn.Parameter(torch.zeros(1, 21, 96))

    def forward(s, x):
        T = x.shape[2]
        q, k, v = (getattr(s, f"conv_{n}")(x).reshape(1, 2, 96, -1).transpose(2, 3) for n in "qkv")
        q = q / math.sqrt(96)
        rel = q @ s.emb_rel_k[None].transpose(2, 3)                                    # [1,2,T,21]
        rel = F.pad(rel, (0, T)).reshape(1, 2, -1)[:, :, :T * (T + 20)].reshape(1, 2, T, T + 20)[..., 10:10 + T]  # skew to [T,T]
        w = torch.softmax(q @ k.transpose(2, 3) + rel, -1)
        back = F.pad(F.pad(w, (10, 10)).reshape(1, 2, -1), (0, T)).reshape(1, 2, T, T + 21)[..., :21]              # and back
        y = w @ v + back @ s.emb_rel_v[None]
        return s.conv_o(y.transpose(2, 3).reshape(1, 192, -1))


class FFN(nn.Module):
    def __init__(s): super().__init__(); s.conv_1, s.conv_2 = nn.Conv1d(192, 768, 3, padding=1), nn.Conv1d(768, 192, 3, padding=1)
    def forward(s, x): return s.conv_2(torch.relu(s.conv_1(x)))


class TextEncoder(nn.Module):
    def __init__(s):
        super().__init__()
        s.emb_phone, s.emb_pitch = nn.Linear(768, 192), nn.Embedding(256, 192)
        e = s.encoder = nn.Module()
        e.attn_layers = nn.ModuleList(RelAttention() for _ in range(6)); e.ffn_layers = nn.ModuleList(FFN() for _ in range(6))
        e.norm_layers_1 = nn.ModuleList(ChannelNorm(192) for _ in range(6)); e.norm_layers_2 = nn.ModuleList(ChannelNorm(192) for _ in range(6))
        s.proj = nn.Conv1d(192, 384, 1)

    def forward(s, phone, pitch, head):
        x = F.leaky_relu((s.emb_phone(phone) + s.emb_pitch(pitch)) * math.sqrt(192), 0.1).transpose(1, 2)
        e = s.encoder
        for a, n1, f, n2 in zip(e.attn_layers, e.norm_layers_1, e.ffn_layers, e.norm_layers_2):
            x = n1(x + a(x)); x = n2(x + f(x))
        return s.proj(x[:, :, head:]).chunk(2, 1)


class WN(nn.Module):
    def __init__(s):
        super().__init__()
        s.cond_layer = nn.Conv1d(256, 2 * 192 * 3, 1)
        s.in_layers = nn.ModuleList(nn.Conv1d(192, 384, 5, padding=2) for _ in range(3))
        s.res_skip_layers = nn.ModuleList(nn.Conv1d(192, 384 if i < 2 else 192, 1) for i in range(3))

    def forward(s, x, g):
        out = 0
        for i, (c, l, r) in enumerate(zip(s.cond_layer(g).chunk(3, 1), s.in_layers, s.res_skip_layers)):
            a, b = (l(x) + c).chunk(2, 1)
            y = r(torch.tanh(a) * torch.sigmoid(b))
            if i < 2: res, y = y.chunk(2, 1); x = x + res
            out = out + y
        return out


class Coupling(nn.Module):
    def __init__(s): super().__init__(); s.pre, s.enc, s.post = nn.Conv1d(96, 192, 1), WN(), nn.Conv1d(192, 96, 1)
    def forward(s, x, g):  # reverse direction only
        a, b = x.chunk(2, 1)
        return torch.cat((a, b - s.post(s.enc(s.pre(a), g))), 1)


class ResBlock(nn.Module):
    def __init__(s, c, k):
        super().__init__()
        s.convs1 = nn.ModuleList(nn.Conv1d(c, c, k, dilation=d, padding=(k - 1) * d // 2) for d in (1, 3, 5))
        s.convs2 = nn.ModuleList(nn.Conv1d(c, c, k, padding=(k - 1) // 2) for _ in range(3))

    def forward(s, x):
        for a, b in zip(s.convs1, s.convs2): x = x + b(F.leaky_relu(a(F.leaky_relu(x, 0.1)), 0.1))
        return x


class Decoder(nn.Module):
    """NSF-HiFiGAN: latent [1,192,F] + excitation [1,1,F*upp] -> audio [1,1,F*upp]."""
    def __init__(s, rates, kernels):
        super().__init__(); s.upp = math.prod(rates)
        s.m_source = nn.ModuleDict(dict(l_linear=nn.Linear(1, 1)))
        s.conv_pre, s.cond, s.conv_post = nn.Conv1d(192, 512, 7, padding=3), nn.Conv1d(256, 512, 1), nn.Conv1d(32, 1, 7, padding=3, bias=False)
        s.ups = nn.ModuleList(nn.ConvTranspose1d(512 >> i, 256 >> i, k, u, (k - u) // 2) for i, (u, k) in enumerate(zip(rates, kernels)))
        st = [math.prod(rates[i + 1:]) for i in range(4)]
        s.noise_convs = nn.ModuleList(nn.Conv1d(1, 256 >> i, 2 * t if t > 1 else 1, t, t // 2 if t > 1 else 0) for i, t in enumerate(st))
        s.resblocks = nn.ModuleList(ResBlock(256 >> i, k) for i in range(4) for k in (3, 7, 11))

    def forward(s, z, src, g):
        src = torch.tanh(s.m_source["l_linear"](src.transpose(1, 2))).transpose(1, 2)
        x = s.conv_pre(z) + s.cond(g)
        for i in range(4):
            x = s.ups[i](F.leaky_relu(x, 0.1)) + s.noise_convs[i](src)
            x = sum(s.resblocks[3 * i + j](x) for j in range(3)) / 3
        return torch.tanh(s.conv_post(F.leaky_relu(x)))  # this last slope is 0.01, not 0.1


class Synth(nn.Module):
    """Text encoder on the whole window, flow from frame flow_head, decoder on dec_len frames that start dec_skip frames later.

    phone [1,T,768]  pitch [1,T] int64  g [1,256,1]  noise [1,192,T-flow_head] (already scaled)
    source [1,1,dec_len*upp]: the excitation from dsp.excitation(), whose length sets dec_len.
    """
    CFG = {48: ((12, 10, 2, 2), (24, 20, 4, 4)), 40: ((10, 10, 2, 2), (16, 16, 4, 4))}

    def __init__(s, khz):
        super().__init__()
        s.enc_p, s.dec = TextEncoder(), Decoder(*s.CFG[khz])
        s.flow = nn.Module(); s.flow.flows = nn.ModuleList(Coupling() if i % 2 == 0 else nn.Identity() for i in range(8))

    def latent(s, phone, pitch, g, noise, flow_head):
        m, logs = s.enc_p(phone, pitch, flow_head)
        z = m + torch.exp(logs) * noise
        for i in (6, 4, 2, 0): z = s.flow.flows[i](z.flip(1), g)
        return z

    def forward(s, phone, pitch, g, noise, source, flow_head, dec_skip):
        z = s.latent(phone, pitch, g, noise, flow_head)
        return s.dec(z[:, :, dec_skip:dec_skip + source.shape[2] // s.dec.upp], source, g)


def _load(m, sd):
    miss, extra = m.load_state_dict(sd, strict=False)
    assert not [k for k in miss if "num_batches" not in k], miss
    return m.eval().requires_grad_(False), extra


def contentvec():
    m, extra = _load(ContentVec(), fuse_weight_norm(torch.load(SRC / "hubert_base/pytorch_model.bin", weights_only=True)))
    assert set(extra) <= {"masked_spec_embed", "final_proj.weight", "final_proj.bias"}, extra
    return m


def rmvpe():
    m, extra = _load(RMVPE(), {k: v.float() for k, v in torch.load(SRC / "rmvpe.pt", weights_only=True, map_location="cpu").items()})
    assert not extra, extra
    return m


def synth(khz=48):
    """returns the network and the speaker table [109, 256]"""
    sd = fuse_weight_norm(torch.load(SRC / f"f0G{khz}k.pth", weights_only=True, map_location="cpu")["model"])
    m, extra = _load(Synth(khz), {k: v for k, v in sd.items() if not k.startswith("enc_q") and k != "emb_g.weight"})
    assert not extra, extra
    return m, sd["emb_g.weight"]
