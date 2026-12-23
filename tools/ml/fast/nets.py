"""ContentVec's transformer and the RVC text encoder + flow, rebuilt so that a step computes only what is new. The weights are untouched.

What makes this possible: a frame hardly changes once it has seen a little of its future. So each layer keeps the keys and values of finished frames,
and new frames look at them instead of computing them again. All sizes are fixed when a graph is made.
"""
import math, pathlib, sys
import torch, torch.nn as nn, torch.nn.functional as F
sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rvc"))
from fastnet import ln, norm, padt


class Content(nn.Module):
    """Every token (20 ms) is computed while it is new, at each step until it is N old, and once more at age A, when it has seen its future.

    feats [1, 64+A+P, 512]: 64 rows of history for the position filter, the newest A, and P rows of silence. The network takes the end of its
    input for the end of the utterance, so the silence keeps that end away from the newest tokens.
    old [12, 2, C, 768]     keys and values of finished tokens, in any order: attention does not know the order of its keys, so this is a plain ring
    mid [12, 2, A-N-S, 768] the same for tokens between their two visits
    -> phone [1, S+N+P, 768]: the S second visits, the newest N, the silence;  fresh [12, 2, 2S, 768]: S to write into `old`, then S for `mid`
    """
    def __init__(s, m, S, N, A, P): super().__init__(); s.m, s.S = m, S; s.register_buffer("at", torch.cat((torch.arange(S), torch.arange(A - N, A + P))))

    def forward(s, x, old, mid):
        m, S, n = s.m, s.S, s.at.shape[0]; f, c, h = m.feature_projection, m.encoder["pos_conv_embed"]["conv"], lambda t: t.reshape(1, -1, 12, 64).transpose(1, 2)
        x = torch.matmul(ln(x, f["layer_norm"]), f["projection"].weight.T) + f["projection"].bias
        i = s.at[:, None] + torch.arange(128, device=x.device); y = padt(x, 0, 63).reshape(-1, 16, 48).transpose(0, 1)[:, i].reshape(16, n, 128 * 48)  # 128 taps, 16 groups
        y = torch.cat([torch.matmul(y[g], c.weight[48 * g:48 * g + 48].permute(2, 1, 0).reshape(-1, 48)) for g in range(16)], 1)
        x = ln(x[:, 64 + s.at] + F.gelu(y + c.bias), m.encoder["layer_norm"]); fresh = []
        for i, l in enumerate(m.encoder["layers"]):
            a, f = l.attention, l.feed_forward; q, k, v = (a[n](x) for n in ("q_proj", "k_proj", "v_proj")); fresh.append(torch.cat((k[:, :2 * S], v[:, :2 * S])))
            k, v = torch.cat((old[i, :1], mid[i, :1], k), 1), torch.cat((old[i, 1:], mid[i, 1:], v), 1); w = torch.softmax(h(q) @ h(k).transpose(2, 3) * (64 ** -0.5), -1)
            x = ln(x + a["out_proj"]((w @ h(v)).transpose(1, 2).reshape(1, -1, 768)), l.layer_norm); x = ln(x + f["output_dense"](F.gelu(f["intermediate_dense"](x))), l.final_layer_norm)
        return x, torch.stack(fresh)


class Latent(nn.Module):
    """Text encoder on the newest M frames plus 2P silent ones, looking at D cached frames (oldest first); then the flow for the L frames that the decoder
    wants plus Q silent ones.

    phone [1, M+2P, 768], pitch [1, M+2P] int64, g [1, 256, 1], noise [1, 192, L+Q], cache [6, 2, D, 192], ctx [1, 10368], seen scalar f32
    -> z [1, L, 192], cache, ctx.   ctx = left context of the filters: one frame for each of the 12 in the text encoder, two for each of the 12 in the
    flow. seen = how many of the newest cached frames may be looked at (50 after a start, then D; long silence in the cache does harm).
    B = frames per step.  conv=True writes the filters as Conv for GPUs instead of MatMuls.
    """
    CTX = 6 * (192 + 768) + 12 * 2 * 192

    def __init__(s, net, B, M, P, L, Q, D, conv=False):
        super().__init__(); s.net, s.B, s.M, s.L, s.Q, s.D, s.gpu = net, B, M, L, Q, D, conv; T = M + 2 * P
        d = torch.arange(D + T)[None] - D - torch.arange(T)[:, None]; at = torch.arange(T)[:, None] + D + torch.arange(-10, 11)[None]  # key minus query; the 21 near keys
        for n, v in dict(idx=(d.clamp(-10, 10) + 10).expand(1, 2, -1, -1), near=(d.abs() <= 10).float(), at=at.clamp(0, D + T - 1).expand(1, 2, -1, -1), real=((at >= 0) & (at < D + T)).float(), age=torch.arange(D + T) - D + 0.5, rev=torch.arange(191, -1, -1)).items(): s.register_buffer(n, v.contiguous())

    def filt(s, x, n, c):
        """filter c with n frames of the past on the left (kept for the next step) and silence on the right"""
        w = x.shape[2]; y = torch.cat((s.ctx[:, s.pos:s.pos + n * w].reshape(1, n, w), x), 1); s.pos += n * w; s.new.append(y[:, s.B:s.B + n].reshape(1, -1)); y = padt(y, 0, n)
        if s.gpu: return F.conv1d(y.transpose(1, 2), c.weight, c.bias).transpose(1, 2)
        k = 2 * n + 1; T = x.shape[1]; i = torch.arange(T)[:, None] + torch.arange(k)[None]  # all taps side by side, one MatMul
        return torch.matmul(y[0][i].reshape(1, T, k * w), c.weight.permute(2, 1, 0).reshape(k * w, -1)) + c.bias

    def forward(s, phone, pitch, g, noise, cache, ctx, seen):
        p, e, B, D = s.net.enc_p, s.net.enc_p.encoder, s.B, s.D; cn = lambda x, n: norm(x, n.gamma, n.beta); lin = lambda c, v: torch.matmul(v, c.weight[:, :, 0].T) + c.bias
        s.ctx, s.pos, s.new = ctx, 0, []; kv = []; h = lambda t: t.reshape(1, -1, 2, 96).transpose(1, 2); hide = torch.clamp((s.age + seen) * 1e4, -1e4, 0.0)
        x = F.leaky_relu((p.emb_phone(phone) + p.emb_pitch(pitch)) * math.sqrt(192), 0.1)
        for i, (a, n1, f, n2) in enumerate(zip(e.attn_layers, e.norm_layers_1, e.ffn_layers, e.norm_layers_2)):
            q, k, v = (lin(getattr(a, f"conv_{n}"), x) for n in "qkv"); k, v = torch.cat((cache[i, :1], k), 1), torch.cat((cache[i, 1:], v), 1); kv.append(torch.cat((k[:, B:B + D], v[:, B:B + D])))
            q = h(q) * (1 / math.sqrt(96)); near = torch.gather(torch.matmul(q, a.emb_rel_k[0].T), 3, s.idx) * s.near  # learned bias for keys within 10 frames
            w = torch.softmax(q @ h(k).transpose(2, 3) + near + hide, -1); b = torch.matmul(torch.gather(w, 3, s.at) * s.real, a.emb_rel_v[0])
            x = cn(x + lin(a.conv_o, (w @ h(v) + b).transpose(1, 2).reshape(1, -1, 192)), n1); x = cn(x + s.filt(torch.relu(s.filt(x, 1, f.conv_1)), 1, f.conv_2), n2)
        m, logs = lin(p.proj, x[:, s.M - s.L:s.M + s.Q]).chunk(2, 2); z = m + torch.exp(logs) * noise.transpose(1, 2); gt = g.transpose(1, 2)
        for i in (6, 4, 2, 0):
            c = s.net.flow.flows[i]; a, b = z[:, :, s.rev].chunk(2, 2); t = lin(c.pre, a); out = 0
            for j, (cg, l, r) in enumerate(zip(lin(c.enc.cond_layer, gt).chunk(3, 2), c.enc.in_layers, c.enc.res_skip_layers)):
                u, v = (s.filt(t, 2, l) + cg).chunk(2, 2); y = lin(r, torch.tanh(u) * torch.sigmoid(v))
                if j < 2: res, y = y.chunk(2, 2); t = t + res
                out = out + y
            z = torch.cat((a, b - lin(c.post, out)), 2)
        return z[:, :s.L], torch.stack(kv), torch.cat(s.new, 1)



class Whole(nn.Module):
    """Content, latent and decoder in one graph, for GPUs: one call per step, and every state is an output that is fed back as it is, so it can stay on the GPU.

    feats [1, 64+A+P, 512], pitch [1, 2A+2P] int64, g [1, 256, 1], noise [1, 192, B+R+Q], source [1, 480 (B+R)], seen scalar,
    states old [12, 2, C, 768], mid [12, 2, A-N-S, 768], phone [1, A, 768], cache [6, 2, D, 192], lctx [1, 10368], dctx [1, *] -> audio [1, 480 B], the six states.
    `old` and `mid` are in time order here, oldest first.
    """
    def __init__(s, content, latent, decoder, A, N): super().__init__(); s.c, s.l, s.d, s.A, s.N = content, latent, decoder, A, N

    def forward(s, feats, pitch, g, noise, source, seen, old, mid, phone, cache, lctx, dctx):
        S = s.c.S; c, fresh = s.c(feats, old, mid); old = torch.cat((old[:, :, S:], fresh[:, :, :S]), 2); mid = torch.cat((mid[:, :, S:], fresh[:, :, S:]), 2)
        phone = torch.cat((c[:, :S], phone[:, 2 * S:s.A - s.N + S], c[:, S:S + s.N]), 1); q = torch.cat((phone, c[:, S + s.N:]), 1)
        q = q[:, :, None].expand(-1, -1, 2, -1).reshape(1, -1, 768); z, cache, lctx = s.l(q, pitch, g, noise, cache, lctx, seen); audio, dctx = s.d(z, source, g, dctx)
        return audio, old, mid, phone, cache, lctx, dctx
