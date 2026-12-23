"""The same networks as rvcnet.py, rearranged for ONNX Runtime on Apple CPUs. The maths is unchanged; parity is checked in export.py.

Why: ONNX Runtime 1.32 runs MatMul with a constant right side on the SME matrix unit, but most Conv shapes fall back to NEON
(5-8 times slower here). So data is kept time-first [1, T, C] and every convolution becomes a sum of MatMuls, one per filter tap.
The decoder also carries its left context in an explicit state, so it only runs on new frames and needs no crossfade.
"""
import math
import torch, torch.nn as nn, torch.nn.functional as F


def taps(y, w, b=None, d=1, stride=1):
    """valid 1-D convolution. y [1, T+(k-1)d, Cin], w [Cout, Cin, k]"""
    k = w.shape[2]; o = None
    for j in range(k):
        e = -(k - 1 - j) * d
        t = torch.matmul(y[:, j * d:e:stride] if e else y[:, j * d::stride], w[:, :, j].T); o = t if o is None else o + t
    return o if b is None else o + b


def padt(x, l, r): return F.pad(x, (0, 0, l, r))


def norm(x, w, b, eps=1e-5):
    """layer norm over the last axis. ONNX Runtime's own LayerNormalization is scalar code, and it would fuse the textbook form back"""
    y = x - x.mean(-1, keepdim=True); return y * torch.rsqrt((y * y).sum(-1, keepdim=True) * (1 / int(w.shape[0])) + eps) * w + b


def ln(x, m): return norm(x, m.weight, m.bias, m.eps)


class Grouped(nn.Module):
    """1-D convolution (dilation 1, odd k) that handles g neighbouring samples as one row: fewer, wider MatMuls, same result.
    y [1, p+T, C] has p = (k-1)/2 samples of left context; the right side is zero-padded here. T must be a multiple of g."""
    def __init__(s, c, g):
        super().__init__(); w = c.weight.detach(); C, _, k = w.shape; s.g, s.C, s.p, s.n = g, C, (k - 1) // 2, -(-(k - 1 + g) // g)
        W = torch.zeros(s.n, g * C, g * C)
        for o in range(g):
            for j in range(k): q = o + j; W[q // g, q % g * C:(q % g + 1) * C, o * C:(o + 1) * C] = w[:, :, j].T
        s.w = nn.ParameterList(nn.Parameter(a.clone(), False) for a in W); s.b = c.bias

    def forward(s, y):
        y = padt(y, 0, (s.n - 1) * s.g - s.p).reshape(1, -1, s.g * s.C); o = None
        for j, w in enumerate(s.w): e = -(s.n - 1 - j); t = torch.matmul(y[:, j:e] if e else y[:, j:], w); o = t if o is None else o + t
        return o.reshape(1, -1, s.C) + s.b


class Front(nn.Module):
    """ContentVec's convolutions on the newest audio only. audio [1, 160B+80] -> feats [1, B/2+2, 512], one per 20 ms, then two for
    padding: the frame that runs from the last audio into silence, and pure silence. Content needs them, see there.

    The first layer is normalised per channel over all the audio the model can see. Here that is an accumulator the caller carries:
    acc [1, 2, 512] = sum and sum of squares over `count` first-layer frames (32 per 10 ms). The new frames are added before use.
    """
    def __init__(s, m): super().__init__(); s.l = m.feature_extractor["conv_layers"]

    def forward(s, audio, acc, count):
        x = s.l[0]["conv"](F.pad(audio, (0, 640))[:, None]).transpose(1, 2); y = x[:, :-143]  # 15 come again in the next call, 128 are silence
        acc = acc + torch.stack((y.sum(1), (y * y).sum(1)), 1); m = acc / (count + y.shape[1]); n = s.l[0]["layer_norm"]
        x = F.gelu((x - m[:, :1]) / torch.sqrt(torch.relu(m[:, 1:] - m[:, :1] ** 2) + n.eps) * n.weight + n.bias)
        for l in s.l[1:]: x = F.gelu(taps(x, l["conv"].weight, stride=2))
        return x, acc


class Content(nn.Module):
    """ContentVec's transformer: feats [1, T, 512] -> phone [1, T, 768], T frames of 20 ms.

    The network treats the end of its input as the end of the utterance and writes junk into the last two frames (edges.py), so the
    caller appends 10 silent frames (Front's first padding frame, then the second one 9 times) and drops their output.
    """
    def __init__(s, m): super().__init__(); s.m = m

    def forward(s, x):
        m = s.m; x = m.feature_projection["projection"](ln(x, m.feature_projection["layer_norm"])); T = x.shape[1]
        # position convolution, 128 taps in 16 groups of 48 channels: unfold once, then one MatMul per group
        c = m.encoder["pos_conv_embed"]["conv"]; i = torch.arange(T)[:, None] + torch.arange(128)
        y = padt(x, 64, 63).reshape(-1, 16, 48).transpose(0, 1)[:, i].reshape(16, -1, 128 * 48)
        y = torch.cat([torch.matmul(y[g], c.weight[48 * g:48 * g + 48].permute(2, 1, 0).reshape(-1, 48)) for g in range(16)], 1)
        x = ln(x + F.gelu(y + c.bias), m.encoder["layer_norm"])
        for l in m.encoder["layers"]:
            a, f = l.attention, l.feed_forward; q, k, v = (a[n](x).reshape(1, -1, 12, 64).transpose(1, 2) for n in ("q_proj", "k_proj", "v_proj"))
            w = torch.softmax(q @ k.transpose(2, 3) * (64 ** -0.5), -1); x = ln(x + a["out_proj"]((w @ v).transpose(1, 2).reshape(1, -1, 768)), l.layer_norm)
            x = ln(x + f["output_dense"](F.gelu(f["intermediate_dense"](x))), l.final_layer_norm)
        return x


class FastRMVPE(nn.Module):
    """channels last, batch norm folded into the weights, 3x3 convolutions as three MatMuls"""
    def __init__(s, m):
        super().__init__(); s.m = m
        for q in m.modules():
            if isinstance(q, nn.Sequential): s.fold(q)

    @staticmethod
    def fold(q):
        for c, b in zip(q, list(q)[1:]):
            if not isinstance(b, nn.BatchNorm2d): continue
            g = b.weight / torch.sqrt(b.running_var + b.eps); t = isinstance(c, nn.ConvTranspose2d)
            c.weight = nn.Parameter(c.weight * (g[None, :, None, None] if t else g[:, None, None, None]), False)
            c.bias = nn.Parameter(b.bias - b.running_mean * g, False)

    @staticmethod
    def conv3(x, c):
        end = lambda i: -(2 - i) if i < 2 else None; o = c.bias; y = F.pad(x, (0, 0, 1, 1, 1, 1))
        y = torch.cat([y[:, :, j:end(j)] for j in range(3)], 3)  # three neighbours in frequency side by side, then three rows in time
        for i in range(3): o = o + torch.matmul(y[:, i:end(i)], c.weight[:, :, i].permute(2, 1, 0).reshape(-1, c.weight.shape[0]))
        return o

    def res(s, x, b):
        y = torch.relu(s.conv3(torch.relu(s.conv3(x, b.conv[0])), b.conv[3]))
        if not isinstance(b.shortcut, nn.Identity): x = torch.matmul(x, b.shortcut.weight[:, :, 0, 0].T) + b.shortcut.bias
        return x + y

    def forward(s, mel):
        u, bn = s.m.unet, s.m.unet.encoder.bn; x = mel.transpose(1, 2)[..., None]; skips = []
        x = x * (bn.weight / torch.sqrt(bn.running_var + bn.eps)) + (bn.bias - bn.running_mean * bn.weight / torch.sqrt(bn.running_var + bn.eps))
        for l in u.encoder.layers:
            for b in l.conv: x = s.res(x, b)
            skips.append(x); x = F.avg_pool2d(x.permute(0, 3, 1, 2), 2).permute(0, 2, 3, 1)
        for l in u.intermediate.layers:
            for b in l.conv: x = s.res(x, b)
        for l in u.decoder.layers:
            c = l.conv1[0]; x = torch.relu(F.conv_transpose2d(x.permute(0, 3, 1, 2), c.weight, c.bias, 2, 1, 1)).permute(0, 2, 3, 1)
            x = torch.cat((x, skips.pop()), 3)
            for b in l.conv2: x = s.res(x, b)
        x = s.conv3(x, s.m.cnn).permute(0, 1, 3, 2).flatten(2)
        return torch.sigmoid(s.m.fc[1](s.m.fc[0].gru(x)[0]))


class Latent(nn.Module):
    """phone [1,T,768], pitch [1,T] int64, g [1,256,1], noise [1,192,T-flow_head] -> z [1, T-flow_head-24, 192], the newest frames

    The text encoder sees all T frames. The flow runs from flow_head on; its first 24 frames only warm it up and are cut.
    """
    def __init__(s, net): super().__init__(); s.net = net

    def forward(s, phone, pitch, g, noise, flow_head):
        p, e = s.net.enc_p, s.net.enc_p.encoder; cn = lambda x, n: norm(x, n.gamma, n.beta)
        x = F.leaky_relu((p.emb_phone(phone) + p.emb_pitch(pitch)) * math.sqrt(192), 0.1)
        for a, n1, f, n2 in zip(e.attn_layers, e.norm_layers_1, e.ffn_layers, e.norm_layers_2):
            x = cn(x + s.att(a, x), n1)
            y = torch.relu(taps(padt(x, 1, 1), f.conv_1.weight, f.conv_1.bias)); x = cn(x + taps(padt(y, 1, 1), f.conv_2.weight, f.conv_2.bias), n2)
        lin = lambda c, v: torch.matmul(v, c.weight[:, :, 0].T) + c.bias
        m, logs = lin(p.proj, x[:, flow_head:]).chunk(2, 2)
        z = m + torch.exp(logs) * noise.transpose(1, 2); gt = g.transpose(1, 2)
        for i in (6, 4, 2, 0):
            c = s.net.flow.flows[i]; a, b = z.flip(2).chunk(2, 2); h = lin(c.pre, a); out = 0
            for j, (cg, l, r) in enumerate(zip(lin(c.enc.cond_layer, gt).chunk(3, 2), c.enc.in_layers, c.enc.res_skip_layers)):
                u, v = (taps(padt(h, 2, 2), l.weight, l.bias) + cg).chunk(2, 2); y = lin(r, torch.tanh(u) * torch.sigmoid(v))
                if j < 2: res, y = y.chunk(2, 2); h = h + res
                out = out + y
            z = torch.cat((a, b - lin(c.post, out)), 2)
        return z[:, 24:]

    @staticmethod
    def att(a, x):
        T = x.shape[1]; lin = lambda c, v: torch.matmul(v, c.weight[:, :, 0].T) + c.bias
        q, k, v = (lin(getattr(a, f"conv_{n}"), x).reshape(1, -1, 2, 96).transpose(1, 2) for n in "qkv"); q = q / math.sqrt(96)
        rel = F.pad(q @ a.emb_rel_k[0].T, (0, T)).reshape(1, 2, -1)[:, :, :T * (T + 20)].reshape(1, 2, T, T + 20)[..., 10:10 + T]
        w = torch.softmax(q @ k.transpose(2, 3) + rel, -1)
        back = F.pad(F.pad(w, (10, 10)).reshape(1, 2, -1), (0, T)).reshape(1, 2, T, T + 21)[..., :21]
        return lin(a.conv_o, (w @ v + back @ a.emb_rel_v[0]).transpose(1, 2).reshape(1, -1, 192))


class StreamDecoder(nn.Module):
    """z [1,L,192], source [1,L*upp], g [1,256,1], state [1,S], advance -> audio [1,min(L,advance+2)*upp], new state

    The state holds the left context of every convolution at the first frame of this call; the returned one is taken `advance` frames
    later, where the next call must start. The other L-advance frames are lookahead. Only the first stage (12 samples per frame) needs all
    of it; the later stages reach less than one frame ahead, so they run on advance+2 frames: `advance` to play, one to blend, one of context.
    A state of zeros equals zero padding, so one call with a zero state is exactly the offline decoder.
    """
    def __init__(s, dec, rates):
        super().__init__(); s.d, s.rates = dec, rates; s.size = 0
        group = {(64, 7): 4, (64, 11): 4, (32, 7): 8}  # best measured; 2 elsewhere
        for i, b in enumerate(dec.resblocks):
            C, k = b.convs1[0].weight.shape[1:]; g = group.get((C, k), 2)
            b.fast = nn.ModuleList([Grouped(b.convs1[0], g), *(Grouped(c, g) for c in b.convs2)])
        s.forward(torch.zeros(1, 4, 192), torch.zeros(1, 4 * dec.upp), torch.zeros(1, 256, 1), None, 1)

    def ctx(s, x, n, adv):
        """prepend n frames of cached left context to x [1,T,C], and cache the ones the next call needs"""
        C = x.shape[2]
        c = x.new_zeros(1, n, int(C)) if s.st is None else s.st[:, s.at:s.at + n * int(C)].reshape(1, n, int(C))
        s.at += n * int(C); y = torch.cat((c, x), 1); s.new.append(y[:, adv:adv + n].reshape(1, -1)); return y

    def conv(s, x, c, d, adv):
        p = (c.weight.shape[2] - 1) * d // 2
        return taps(padt(s.ctx(x, p, adv), 0, p), c.weight, c.bias, d)

    def forward(s, z, source, g, state, advance):
        d = s.d; s.st, s.at, s.new = state, 0, []; lin = d.m_source["l_linear"]
        src = torch.tanh(lin(source[..., None])); st0 = [math.prod(s.rates[i + 1:]) for i in range(4)]
        x = s.conv(z, d.conv_pre, 1, advance) + (torch.matmul(g.transpose(1, 2), d.cond.weight[:, :, 0].T) + d.cond.bias); r = 1
        hist = s.ctx(src, st0[0] // 2, advance * d.upp)
        for i, u in enumerate(s.rates):
            # upsampling: every input frame spreads over two output blocks of u samples
            w = d.ups[i].weight; k = w.shape[2]; q = (k - u) // 2; w = F.pad(w, (0, 2 * u - k)).permute(0, 2, 1); C = w.shape[2]
            y = padt(s.ctx(F.leaky_relu(x, 0.1), 1, advance * r), 0, 1)
            y = torch.matmul(y[:, 1:], w[:, :u].reshape(-1, u * C)) + torch.matmul(y[:, :-1], w[:, u:].reshape(-1, u * C))
            x = y.reshape(1, -1, C)[:, q:q - u] + d.ups[i].bias; r *= u; adv = advance * r
            # excitation at this rate
            n, c = st0[i], d.noise_convs[i]
            if n > 1:
                e = padt(hist[:, st0[0] // 2 - n // 2:], 0, n // 2).reshape(1, -1, n); e = torch.cat((e[:, :-1], e[:, 1:]), 2)
            else: e = src
            x = x + torch.matmul(e, c.weight[:, 0].T) + c.bias
            total = 0
            for b in d.resblocks[3 * i:3 * i + 3]:
                y = x
                for c1, f2, dl in zip(b.convs1, b.fast[1:], (1, 3, 5)):
                    h = F.leaky_relu(y, 0.1); h = b.fast[0](s.ctx(h, f2.p, adv)) if dl == 1 else s.conv(h, c1, dl, adv)
                    y = y + f2(s.ctx(F.leaky_relu(h, 0.1), f2.p, adv))
                total = total + y
            x = total / 3
            if i == 0: x = x[:, :(advance + 2) * r]; src = src[:, :(advance + 2) * d.upp]; hist = hist[:, :(advance + 2) * d.upp + st0[0] // 2]
        a = torch.tanh(s.conv(F.leaky_relu(x), d.conv_post, 1, adv))[..., 0]
        s.size = s.at; return a, torch.cat(s.new, 1)
