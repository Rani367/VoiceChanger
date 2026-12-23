"""FCPE (CNChTu/FCPE, MIT, weights inside the torchfcpe package) as a small stateless window network, with its log mel in plain numpy.

It is convolution only: 128 mel -> 512, six blocks with a 31-frame depthwise filter -> 360 pitch bins. It was trained on crops of 35 frames, so a
short window that ends at "now" is its normal case."""
import pathlib, sys, warnings
import librosa, numpy as np, torch, torch.nn as nn, torch.nn.functional as F
warnings.filterwarnings("ignore")

MEL = librosa.filters.mel(sr=16000, n_fft=1024, n_mels=128, fmin=0, fmax=8000).astype(np.float32)  # slaney scale, unit area
HANN = (0.5 - 0.5 * np.cos(2 * np.pi * np.arange(1024) / 1024)).astype(np.float32)
CENTS = np.linspace(1200 * np.log2(32.7 / 10), 1200 * np.log2(1975.5 / 10), 360)


PINK = np.fft.rfftfreq(1024, 1 / 16000); PINK = 1 / np.sqrt(np.maximum(PINK, 30)); PINK = (MEL @ (PINK * np.sqrt((HANN ** 2).sum() * 1024 / (2 * (PINK ** 2).sum())))).astype(np.float32)


def log_mel(x, floor=0.0):
    """frame k covers x[160k : 160k+1024] -> [T, 128]. The official code centres its frames 5 ms later; the network does not care.
    floor: rms of pink noise whose expected mel is added, so that clean silence looks like the noisy recordings the network was trained on"""
    fr = np.lib.stride_tricks.sliding_window_view(x, 1024)[::160]
    mag = np.sqrt(np.abs(np.fft.rfft(fr * HANN, axis=1)) ** 2 + 1e-9).astype(np.float32)
    return np.log(np.maximum(np.sqrt((mag @ MEL.T) ** 2 + (floor * PINK) ** 2) if floor else mag @ MEL.T, 1e-5))


def decode(sal, thr=0.006):
    """salience [T, 360] -> Hz [T], 0 = unvoiced: weighted mean of the 9 bins around the peak (edge bins repeat, as in the original)"""
    c = np.clip(sal.argmax(1)[:, None] + np.arange(-4, 5), 0, 359); w = np.take_along_axis(sal, c, 1).astype(np.float64)
    return np.where(sal.max(1) > thr, 10 * 2 ** ((w * CENTS[c]).sum(1) / np.maximum(w.sum(1), 1e-12) / 1200), 0.0).astype(np.float32)


def official():
    from torchfcpe import spawn_bundled_infer_model
    import contextlib, io
    with contextlib.redirect_stdout(io.StringIO()): return spawn_bundled_infer_model(device="cpu")


class Fcpe(nn.Module):
    """mel [1, T, 128] -> salience [1, T, 360]. Same maths as the official network, time first, everything heavy is a MatMul."""
    def __init__(s, m):
        super().__init__(); i = m.input_stack; g = lambda p: nn.Parameter(p.detach().clone(), False)
        s.c0, s.b0, s.gw, s.gb, s.c1, s.b1 = map(g, (i[0].weight, i[0].bias, i[1].weight, i[1].bias, i[3].weight, i[3].bias)); s.blocks = nn.ModuleList()
        for l in m.net.encoder_layers:
            n = l.conformer.net; b = nn.Module(); b.nw, b.nb, b.up, b.ub, b.dw, b.db, b.dn, b.nd = map(g, (n[0].weight, n[0].bias, n[2].weight[:, :, 0].T, n[2].bias, n[4].conv.weight, n[4].conv.bias, n[6].weight[:, :, 0].T, n[6].bias)); s.blocks.append(b)
        s.nw, s.nb, s.out, s.ob = map(g, (m.norm.weight, m.norm.bias, m.output_proj.weight.T, m.output_proj.bias)); s.harm = g(m.harmonic_emb.weight[0]) if m.harmonic_emb is not None else None

    @staticmethod
    def norm(x, w, b): y = x - x.mean(-1, keepdim=True); return y * torch.rsqrt((y * y).sum(-1, keepdim=True) * (1 / 512) + 1e-5) * w + b

    @staticmethod
    def conv3(x, w, b): y = F.pad(x, (0, 0, 1, 1)); return torch.matmul(torch.cat((y[:, :-2], y[:, 1:-1], y[:, 2:]), 2), w.permute(2, 1, 0).reshape(-1, 512)) + b

    def forward(s, mel):
        x = s.conv3(mel, s.c0, s.b0); y = x.reshape(1, -1, 4, 128)                                      # group norm: 4 groups, over all frames
        y = y - y.mean((1, 3), keepdim=True); x = (y * torch.rsqrt((y * y).mean((1, 3), keepdim=True) + 1e-5)).reshape(1, -1, 512) * s.gw + s.gb
        x = s.conv3(F.leaky_relu(x, 0.01), s.c1, s.b1); x = x if s.harm is None else x + s.harm
        for b in s.blocks:
            u, v = (torch.matmul(s.norm(x, b.nw, b.nb), b.up) + b.ub).chunk(2, 2); y = (u * torch.sigmoid(v)).transpose(1, 2)
            y = F.conv1d(y, b.dw, b.db, padding=15, groups=1024).transpose(1, 2); x = x + torch.matmul(y * torch.sigmoid(y), b.dn) + b.nd  # a transpose right before a MatMul would be fused into a slow one
        return torch.sigmoid(torch.matmul(s.norm(x, s.nw, s.nb), s.out) + s.ob)


if __name__ == "__main__":  # parity with the package
    sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rvc")); from offline import ROOT, load16
    x = load16(ROOT / "testdata/sources/Antoni.wav")[:16000 * 5]; o = official(); net = Fcpe(o.model); wav = torch.from_numpy(x)[None, :, None]
    with torch.no_grad(): m = o.wav2mel(wav, 16000)[0].numpy(); a = o.model(torch.from_numpy(m)[None])[0].numpy(); b = net(torch.from_numpy(m)[None])[0].numpy(); f = o(wav, 16000)[0, :, 0].numpy()
    mine = log_mel(np.pad(x, (432, 592))); n = min(len(mine), len(m)) - 4
    print("log mel", np.abs(mine[4:n] - m[4:n]).max(), " network", np.abs(a - b).max(), " Hz", np.nanmax(np.abs(np.nan_to_num(f, neginf=0, posinf=0) - decode(b))))
