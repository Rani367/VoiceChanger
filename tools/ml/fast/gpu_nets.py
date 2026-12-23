"""The whole voice step as one graph for GPUs. Same maths and sizes as nets.py and decoder.py; what differs is the form: channels first, Conv and
LayerNormalization as single operators, no index tricks, and every piece of state is its own input and output, so nothing is cut out of or packed into big tensors.

voice(feats [1, 64+A+P, 512], pitch [1, 2A+2P], g [1, 256, 1], noise [1, 192, B+R+Q], source [1, 1, 480 (B+R)], seen [1], states...) -> audio [1, 480 B], new states...
The caller hands every `sN_out` back as `sN`; it may stay on the GPU. `start(quiet)` gives the states of silence.
"""
import math, pathlib, sys
import numpy as np, torch, torch.nn as nn, torch.nn.functional as F
import decoder


class Voice(nn.Module):
    def __init__(s, cv, net, B, R, N, A, P, C, D, Q, F_=32):
        super().__init__(); s.cv, s.net, s.size = cv, net, (B, R, N, A, P, C, D, Q); s.rates = net.CFG[48][0]; T = 2 * A + 2 * P; S = B // 2
        d = torch.arange(D + T)[None] - D - torch.arange(T)[:, None]; near = (d.abs() <= 10).float()[..., None]; idx = d.clamp(-10, 10) + 10
        s.register_buffer("idx", idx); s.register_buffer("near", near)
        s.register_buffer("age", torch.arange(D + T) - D + 0.5); s.register_buffer("rev", torch.arange(191, -1, -1)); s.register_buffer("at", torch.cat((torch.arange(S), torch.arange(A - N, A + P)))); s.register_buffer("two", torch.arange(A + P).repeat_interleave(2))

    # one state in, one state out
    def take(s, like):
        """the next state; `like` makes zeros while the shapes are being found"""
        x = like() if s.st is None else s.st[len(s.new)]; return x

    def past(s, x, n, adv=None):
        """[1, C, T]: n samples of the past in front of x; the next step's past ends at sample adv of x"""
        p = s.take(lambda: x.new_zeros(1, x.shape[1], n)); y = torch.cat((p, x), 2); a = x.shape[2] if adv is None else adv; s.new.append(y[:, :, a:a + n]); return y

    def delay(s, x, n): return s.past(x, n)[:, :, :-n] if n else x

    def forward(s, feats, pitch, g, noise, source, seen, *states):
        B, R, N, A, P, C, D, Q = s.size; S = B // 2; s.st, s.new = (states or None), []
        # ---- content
        m = s.cv; ln = lambda x, l: F.layer_norm(x, l.normalized_shape, l.weight, l.bias, l.eps); h = lambda t: t.reshape(1, -1, 12, 64).transpose(1, 2)
        x = m.feature_projection["projection"](ln(feats, m.feature_projection["layer_norm"])); c = m.encoder["pos_conv_embed"]["conv"]
        y = F.conv1d(F.pad(x.transpose(1, 2), (0, 63)), c.weight, c.bias, groups=16).transpose(1, 2); x = ln((x[:, 64:] + F.gelu(y))[:, s.at], m.encoder["layer_norm"]); mid = A - N - S
        for l in m.encoder["layers"]:
            a, f = l.attention, l.feed_forward; q = a["q_proj"](x); kv = []
            for n in ("k_proj", "v_proj"):
                k = a[n](x); p = s.take(lambda: x.new_zeros(1, C + mid, 768)); s.new.append(torch.cat((p[:, S:C], k[:, :S], p[:, C + S:], k[:, S:2 * S]), 1)); kv.append(torch.cat((p, k), 1))
            w = torch.softmax(h(q) @ h(kv[0]).transpose(2, 3) * (64 ** -0.5), -1)
            x = ln(x + a["out_proj"]((w @ h(kv[1])).transpose(1, 2).reshape(1, -1, 768)), l.layer_norm); x = ln(x + f["output_dense"](F.gelu(f["intermediate_dense"](x))), l.final_layer_norm)
        p = s.take(lambda: x.new_zeros(1, A, 768)); p = torch.cat((x[:, :S], p[:, 2 * S:A - N + S], x[:, S:S + N]), 1); s.new.append(p); x = torch.cat((p, x[:, S + N:]), 1)[:, s.two]
        # ---- text encoder
        t, e = s.net.enc_p, s.net.enc_p.encoder; cn = lambda x, n: F.layer_norm(x, n.gamma.shape, n.gamma, n.beta, 1e-5); hide = torch.clamp((s.age + seen) * 1e4, -1e4, 0.0); h = lambda t: t.reshape(-1, 2, 96)
        x = F.leaky_relu((t.emb_phone(x) + t.emb_pitch(pitch)) * math.sqrt(192), 0.1); lin = lambda c, v: F.linear(v, c.weight[:, :, 0], c.bias)
        for i, (a, n1, f, n2) in enumerate(zip(e.attn_layers, e.norm_layers_1, e.ffn_layers, e.norm_layers_2)):
            kv = []
            for n in "kv": k = lin(getattr(a, f"conv_{n}"), x); k = torch.cat((s.take(lambda: x.new_zeros(1, D, 192)), k), 1); s.new.append(k[:, B:B + D]); kv.append(h(k).transpose(0, 1))
            # the learned tables of relative positions, one row per query and key, are constant
            q = h(lin(a.conv_q, x) * (1 / math.sqrt(96))); w = q.transpose(0, 1) @ kv[0].transpose(1, 2) + (q @ (a.emb_rel_k[0][s.idx] * s.near).transpose(1, 2)).transpose(0, 1) + hide; w = torch.softmax(w, -1)
            y = w @ kv[1] + (w.transpose(0, 1) @ (a.emb_rel_v[0][s.idx] * s.near)).transpose(0, 1); x = cn(x + lin(a.conv_o, y.transpose(0, 1).reshape(1, -1, 192)), n1)
            y = torch.relu(F.conv1d(F.pad(s.past(x.transpose(1, 2), 1, B), (0, 1)), f.conv_1.weight, f.conv_1.bias)); x = cn(x + F.conv1d(F.pad(s.past(y, 1, B), (0, 1)), f.conv_2.weight, f.conv_2.bias).transpose(1, 2), n2)
        # ---- flow
        L = B + R; z = t.proj(x.transpose(1, 2)[:, :, 2 * A - L:2 * A + Q]); m_, logs = z.chunk(2, 1); z = m_ + torch.exp(logs) * noise
        for i in (6, 4, 2, 0):
            c = s.net.flow.flows[i]; a, b = z[:, s.rev].chunk(2, 1); y = c.pre(a); out = 0
            for j, (cg, l, r) in enumerate(zip(c.enc.cond_layer(g).chunk(3, 1), c.enc.in_layers, c.enc.res_skip_layers)):
                u, v = (F.conv1d(F.pad(s.past(y, 2, B), (0, 2)), l.weight, l.bias) + cg).chunk(2, 1); o = r(torch.tanh(u) * torch.sigmoid(v))
                if j < 2: res, o = o.chunk(2, 1); y = y + res
                out = out + o
            z = torch.cat((a, b - c.post(out)), 1)
        # ---- decoder, see decoder.py for the plan of the delays
        d = s.net.dec; act = lambda x: F.leaky_relu(x, 0.1); z = z[:, :, :L]; l = d.m_source["l_linear"]; src = torch.tanh(source * l.weight[0, 0] + l.bias[0]); con = lambda c, x, dl=1: F.conv1d(x, c.weight, c.bias, dilation=dl); u = s.rates[0]
        x = con(d.conv_pre, F.pad(s.past(z, 3, B), (0, 3))) + d.cond(g); up = lambda i, x, u: F.conv_transpose1d(x, d.ups[i].weight, d.ups[i].bias, u)
        def excite(i, first, T):  # T samples of stage i from sample `first`
            t = math.prod(s.rates[i + 1:]); k = d.noise_convs[i]; return F.conv1d(sp[:, :, 20 + first:20 + first + T], k.weight, k.bias) if t == 1 else F.conv1d(sp[:, :, 20 + first * t - t // 2:20 + first * t - t // 2 + (T + 1) * t], k.weight, k.bias, t)
        sp = F.pad(s.past(src, 20, 480 * B), (0, 20)); T = L * u
        x = up(0, s.past(act(x), 1, B), u)[:, :, u + u // 2:u + u // 2 + T] + excite(0, 0, T); total = 0
        for b in d.resblocks[:3]:
            y = x; w = (b.convs1[0].weight.shape[2] - 1) // 2
            for c1, c2, dl in zip(b.convs1, b.convs2, (1, 3, 5)): y = y + con(c2, F.pad(s.past(act(con(c1, F.pad(s.past(act(y), w * dl, B * u), (0, w * dl)), dl)), w, B * u), (0, w)))
            total = total + y
        x = total[:, :, u:(B + 1) * u] * (1 / 3); lead = u; T = B * u
        for i in (1, 2, 3):
            u = s.rates[i]; lead = lead * u - u // 2; T *= u; x = up(i, s.past(act(x), 1), u)[:, :, u:u + T] + excite(i, lead, T); total = 0
            for b in d.resblocks[3 * i:3 * i + 3]:
                w = (b.convs1[0].weight.shape[2] - 1) // 2; y = s.delay(x, (5 - w) * 12)
                for c1, c2, dl in zip(b.convs1, b.convs2, (1, 3, 5)): y = s.delay(y, w * (dl + 1)) + con(c2, s.past(act(con(c1, s.past(act(y), 2 * w * dl), dl)), 2 * w))
                total = total + y
            x = total * (1 / 3); lead -= 60
        x = s.delay(torch.tanh(con(d.conv_post, s.past(F.leaky_relu(x), 6))), lead - 3)
        return (x[:, 0], *s.new)

    def start(s, q):
        """states after silence, in order. q = quiet.npz"""
        B, R, N, A, P, C, D, Q = s.size; mid = A - N - B // 2; o = []
        for l in range(12): o += [np.repeat(q["kv"][l, i:i + 1], C + mid, 1) for i in (0, 1)]
        o.append(np.repeat(q["phone"], A, 0)[None]); x, at = q["ctx"], 0
        for l in range(6):
            o += [np.repeat(q["text"][l, i:i + 1], D, 1) for i in (0, 1)]
            for w in (192, 768): o.append(x[:, at:at + w].reshape(1, w, 1)); at += w
        for _ in range(12): o.append(x[:, at:at + 384].reshape(1, 2, 192).transpose(0, 2, 1)); at += 384
        with torch.no_grad(): zeros = s.forward(torch.zeros(1, 64 + A + P, 512), torch.ones(1, 2 * A + 2 * P, dtype=torch.long), torch.zeros(1, 256, 1), torch.zeros(1, 192, B + R + Q), torch.zeros(1, 1, 480 * (B + R)), torch.zeros(1))[1:]
        assert all(a.shape == tuple(b.shape) for a, b in zip(o, zeros)), [(a.shape, tuple(b.shape)) for a, b in zip(o, zeros) if a.shape != tuple(b.shape)]
        return [np.ascontiguousarray(a) for a in o] + [np.zeros(tuple(z.shape), np.float32) for z in zeros[len(o):]]
