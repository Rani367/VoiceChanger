"""Graphs that find the live engine's speaker vector for a clip:   fit.py WORKDIR   writes WORKDIR/{speech,ear2,fit}.onnx

speech  median pitch -> the RVC text encoder's view of some recorded speech, spoken at that pitch      (no gradient needed)
ear2    clip at 16 kHz, its timbre from speaker.onnx -> a second timbre (WeSpeaker), a first guess for the vector
fit     vector, noisy latent, excitation, both timbres -> how alike the converted speech is, and the slope with respect to the vector

The vector u is counted in standard deviations of the library's vectors: g = mean + u * deviation. The caller keeps its size at 1 or below, where the
library lives; larger vectors ruin the voice (mos below 3).
"""
import json, math, pathlib, sys, warnings; warnings.filterwarnings("ignore")
ML = pathlib.Path(__file__).resolve().parents[1]; ROOT = ML.parents[1]
sys.path[:0] = [str(ML / "rvc"), str(ML / "chatterbox"), str(ML / "files")]
import numpy as np, onnx, onnxruntime as ort, soundfile as sf, soxr, torch, torch.nn as nn, torch.nn.functional as F
from onnx import numpy_helper
import dsp, net as cnet, rvcnet, weights
from backward import export

FRAMES, WARM = 100, 24                     # 1 s of speech per step, after what the flow needs to warm up
TALKERS = ("p311", "p269"); SECONDS = 6    # a man and a woman of the library, read by the text encoder one after the other
T = lambda a: torch.from_numpy(np.asarray(a, np.float32))


def speak(net, latent, source, g):
    """latent [WARM + n, 192], excitation [480 n], vector [1, 256] -> sound at 48 kHz [480 n]"""
    z, g = latent.T[None], g.T[None]
    for i in (6, 4, 2, 0): z = net.flow.flows[i](z.flip(1), g)
    return net.dec(z[:, :, WARM:], source[None, None], g)[0, 0]


# ---------------------------------------------------------------- the two speaker encoders
class Norm(nn.Module):
    """batch norm with fixed statistics, as one scale and one offset"""
    def __init__(s, b): super().__init__(); w = b.weight if b.affine else torch.ones_like(b.running_var); s.k = (w / torch.sqrt(b.running_var + b.eps)).detach(); s.c = ((b.bias if b.affine else 0) - b.running_mean * s.k).detach()
    def forward(s, x): v = [1, -1] + [1] * (x.dim() - 2); return x * s.k.view(v) + s.c.view(v)


def simplify(m):
    for n, c in m.named_children():
        if isinstance(c, (nn.BatchNorm1d, nn.BatchNorm2d)): setattr(m, n, Norm(c))
        elif isinstance(c, nn.ReLU): setattr(m, n, nn.ReLU())
        else: simplify(c)
    return m


def pooling(x, dim=-1, keepdim=False, unbiased=True, eps=1e-2):
    """mean and deviation over time, without the special case for a deviation of 0 that torch's own has in its gradient"""
    m = x.mean(2); return torch.cat((m, torch.sqrt(((x - m[..., None]) ** 2).sum(2) / (x.shape[2] - 1) + 1e-9)), 1)


def fbank_rows(window):
    n = 400; dc, pre = np.eye(n) - 1 / n, np.eye(n) - 0.97 * np.eye(n, k=-1); pre[0, 0] = 0.03
    return T(cnet.dft_rows(512, np.ones(n)) @ np.diag(window) @ pre @ dc)[:, None]


class WeSpeaker(nn.Module):
    """models/eval/wespeaker_resnet34_LM.onnx (CC BY 4.0) with its kaldi features: wav16 [1, N] -> [1, 256], unit length"""
    def __init__(s, path):
        super().__init__(); s.g = onnx.load(str(path)).graph; s.k = {t.name: torch.from_numpy(numpy_helper.to_array(t).copy()) for t in s.g.initializer}
        s.dft = fbank_rows(0.54 - 0.46 * np.cos(2 * np.pi * np.arange(400) / 399)); import torchaudio.compliance.kaldi as K
        s.bank = F.pad(K.get_mel_banks(80, 512, 16000.0, 20.0, 0.0, 100.0, -500.0, 1.0)[0], (0, 1)).float()

    def forward(s, wav):
        c = F.conv1d(wav[:, None], s.dft * 32768 * 0.0708, stride=160)                     # -23 dBFS if the input has an RMS of 1
        m = torch.log(torch.clamp(s.bank @ (c[:, :257] ** 2 + c[:, 257:] ** 2), min=1.1920928955078125e-07)); v = {**s.k, s.g.input[0].name: (m - m.mean(2, keepdim=True)).transpose(1, 2)}
        for n in s.g.node:
            a, i = {q.name: onnx.helper.get_attribute_value(q) for q in n.attribute}, [v.get(q) for q in n.input]
            if n.op_type == "Conv": r = F.conv2d(i[0], i[1], i[2], a["strides"], a["pads"][:2])
            elif n.op_type == "Relu": r = torch.relu(i[0])
            elif n.op_type == "Add": r = i[0] + i[1]
            elif n.op_type == "Transpose": r = i[0].permute(*a["perm"])
            elif n.op_type == "Unsqueeze": r = i[0].unsqueeze(1)
            elif n.op_type == "Constant": continue
            else: break                                                    # the pooling starts here: mean and deviation over time
            v[n.output[0]] = r
        mean = r.mean(3); var = ((r - mean[..., None]) ** 2).sum(3) / (r.shape[3] - 1); e = torch.cat((mean.flatten(1), torch.sqrt(var + 1e-8).flatten(1)), 1)
        return unit(e @ s.k["model.seg_1.weight"].T.contiguous() + s.k["model.seg_1.bias"] - s.k["mean_vec"])


def unit(e): return e / torch.sqrt((e * e).sum(1, keepdim=True))


def down3():
    """48 to 16 kHz, a windowed sinc"""
    n = np.arange(-48, 49); h = np.sinc(n * 0.92 / 3) * np.cos(np.pi * n / 98) ** 2; return T(h / h.sum())[None, None]


# ---------------------------------------------------------------- the three graphs
def main(out):
    torch.manual_seed(0); rvc, table = rvcnet.synth(48); table = table[1:]; mu, sg = table.mean(0)[None], table.std(0)[None]
    std = weights.state("std"); camp = cnet.Speaker(std, weights.official("std").speaker_encoder).eval(); simplify(camp); sys.modules[type(camp.net).__module__].statistics_pooling = pooling; we = WeSpeaker(ROOT / "models/eval/wespeaker_resnet34_LM.onnx"); [p.requires_grad_(False) for p in camp.parameters()]
    x = torch.randn(1, 160000) * 0.05; x = x / x.pow(2).mean().sqrt(); s = ort.InferenceSession(str(ROOT / "models/eval/wespeaker_resnet34_LM.onnx"), providers=["CPUExecutionProvider"])
    import torchaudio.compliance.kaldi as K; f = K.fbank(x * 0.0708 * 32768, num_mel_bins=80, sample_frequency=16000, window_type="hamming", dither=0.0); e = s.run(None, {s.get_inputs()[0].name: (f - f.mean(0)).numpy()[None]})[0][0]
    print("WeSpeaker against its own graph:", float(we(x)[0] @ T(e / np.linalg.norm(e))))

    # speech
    rows = {v["speaker"]: v["id"] for v in json.loads((ROOT / "models/onnx/rvc/speakers.json").read_text())["voices"]}; cv, rm = rvcnet.contentvec(), rvcnet.rmvpe(); phones, f0s = [], []
    for t in TALKERS:
        y, r = sf.read(ROOT / f"models/voices/vctk/{t}_023.wav", dtype="float32"); y = soxr.resample(y[r:r + r * SECONDS], r, 16000).astype(np.float32); n = SECONDS * 100
        with torch.no_grad(): p = cv(F.pad(T(y)[None], (8000, 8000), mode="reflect")).repeat_interleave(2, 1)[0, 50:50 + n]; hz = dsp.decode_f0(rm(torch.from_numpy(dsp.pad32(dsp.log_mel(np.pad(y, 512)))))[0, :n].numpy())
        phones.append(p.half().float()); f0s.append(hz / np.exp(np.median(np.log(hz[hz > 0]))))
    phone, tune = torch.cat(phones), T(np.concatenate(f0s))
    enc = rvc.enc_p; m0, m1 = 1127 * math.log(1 + 50 / 700), 1127 * math.log(1 + 1100 / 700)
    class Speech(nn.Module):
        def __init__(s): super().__init__(); s.enc = enc; s.register_buffer("phone", phone[None]); s.register_buffer("tune", tune[None])
        def forward(s, pitch):
            hz = s.tune * pitch; c = torch.round(torch.clamp((1127 * torch.log(1 + hz / 700) - m0) * (254 / (m1 - m0)) + 1, 1, 255)).long(); m, logs = s.enc(s.phone, c, 0)
            return m[0].T, torch.exp(logs[0].T) * 0.5, hz[0]
    torch.onnx.export(Speech().eval(), (torch.tensor([150.0]),), str(out / "speech.onnx"), input_names=["pitch"], output_names=["mean", "spread", "hz"], opset_version=17, dynamo=False, do_constant_folding=False)
    mean, spread, hz = Speech()(torch.tensor([150.0]))

    # ear2: the guess is a ridge regression from the timbres of the library's clips to their vectors
    vf = json.loads((ROOT / "models/onnx/rvc/vctk_f0.json").read_text()); E, G = [], []
    for v in (v for v in rows if v in vf):
        y, r = sf.read(ROOT / f"models/voices/vctk/{v}_023.wav", dtype="float32"); y = T(soxr.resample(y[:10 * r], r, 16000))[None]; y = y / y.pow(2).mean().sqrt()
        with torch.no_grad(): E.append(torch.cat((unit(camp(y * 0.0708)), we(y)), 1)[0].numpy())
        G.append(((table[rows[v] - 1] - mu[0]) / sg[0]).numpy())
    E, G = np.stack(E), np.stack(G); c = E.mean(0); M = np.linalg.solve((E - c).T @ (E - c) + np.eye(E.shape[1]), (E - c).T @ G); M *= 1 / np.sqrt((((E - c) @ M) ** 2).mean()); M, c = T(M), T(c)[None]
    class Ear2(nn.Module):
        def __init__(s): super().__init__(); s.we = we; s.M, s.c = M, c
        def forward(s, wav16, xvector):
            e = s.we(wav16 / torch.sqrt((wav16 ** 2).mean(1, keepdim=True) + 1e-9)); u = (torch.cat((unit(xvector), e), 1) - s.c) @ s.M; return e, u / torch.clamp(torch.sqrt((u * u).mean(1, keepdim=True)), min=1.0)
    torch.onnx.export(Ear2(), (x * 0.05, torch.randn(1, 192)), str(out / "ear2.onnx"), input_names=["wav16", "xvector"], output_names=["voice", "guess"], opset_version=17, dynamo=False)

    # fit
    fir = down3(); net = rvc
    def alike(u, latent, source, xvector, voice):
        g = mu + u * sg; y = speak(net, latent, source, g); y = F.conv1d(y[None, None], fir, stride=3, padding=48)[0]; y = y / torch.sqrt((y ** 2).mean() + 1e-9)
        return (unit(camp(y * 0.0708)) * unit(xvector)).sum(), (we(y) * unit(voice)).sum()
    def fit(u, latent, source, xvector, voice):
        with torch.enable_grad(): u = u.detach().requires_grad_(True); a, b = alike(u, latent, source, xvector, voice); slope, = torch.autograd.grad(a + b, u)
        return torch.cat((a.detach().reshape(1), b.detach().reshape(1))), slope, mu + u.detach() * sg
    a0 = 100; latent = (mean + spread * torch.randn_like(mean))[a0:a0 + WARM + FRAMES].detach(); src, _ = dsp.excitation(hz.numpy()[a0 + WARM:a0 + WARM + FRAMES], 480, 48000, 0.0, np.random.default_rng(0).standard_normal(FRAMES * 480))
    i = rows["p237"] - 1; args = (((table[i:i + 1] - mu) / sg * 0.5), latent, T(src), T(E[5:6, :192]), T(E[5:6, 192:]))
    r = export(fit, args, ["u", "latent", "source", "xvector", "voice"], ["alike", "slope", "g"], out / "fit.onnx")
    s = ort.InferenceSession(str(out / "fit.onnx"), providers=["CPUExecutionProvider"]); q = s.run(None, dict(zip(("u", "latent", "source", "xvector", "voice"), (np.asarray(v) for v in args))))
    print("alike", r[0].numpy(), q[0], "slope error", float(np.abs(q[1] - r[1].numpy()).max()), "of", float(r[1].abs().max()))
    h = 1e-2 * r[1] / r[1].norm() * math.sqrt(256) * 0.1
    with torch.no_grad(): p, n = (sum(alike(args[0] + k * h, *args[1:])) for k in (1, -1)); print("slope by differences", float((p - n) / 2), "from the graph", float((h * r[1]).sum()))


if __name__ == "__main__": torch.set_num_threads(2); p = pathlib.Path(sys.argv[1]); p.mkdir(parents=True, exist_ok=True); main(p)
