"""Whole-file RVC conversion, the quality reference. As a script: python offline.py OUTDIR [--khz 48] [--uv zero|interp] [--noise 0.5]
Official RVC uses --uv interp --noise 0.66666; the defaults here scored a little better."""
import argparse, json, pathlib, sys
import numpy as np, scipy.signal, soundfile as sf, soxr, torch
sys.path.insert(0, str(pathlib.Path(__file__).parent))
import rvcnet, dsp
ROOT = rvcnet.ROOT
SOURCES, TARGETS = ("Butter", "Antoni", "Andrea", "Blake"), ("p227", "p311", "p276", "p300")
torch.set_num_threads(3)


def load16(p):
    x, sr = sf.read(p, dtype="float32", always_2d=True)
    return soxr.resample(x.mean(1), sr, 16000).astype(np.float32)


class Offline:
    def __init__(s, khz=48, device="mps"):
        s.khz, s.dev = khz, device
        s.cv, s.rm = rvcnet.contentvec().to(device), rvcnet.rmvpe().to(device)
        net, s.emb = rvcnet.synth(khz); s.net = net.to(device); s.hp = scipy.signal.butter(5, 48, "high", fs=16000)

    @torch.no_grad()
    def f0(s, x):  # Hz per 10 ms, 0 = unvoiced; frame k is centred on sample 160k
        mel = dsp.log_mel(np.pad(x, 512, mode="reflect"))
        return dsp.decode_f0(s.rm(torch.from_numpy(dsp.pad32(mel)).to(s.dev))[0, :mel.shape[1]].cpu().numpy())

    @torch.no_grad()
    def analyse(s, x):
        """-> phone [1,T,768], f0 [T], with one second of reflected padding on both sides"""
        x = np.pad(scipy.signal.filtfilt(*s.hp, x).astype(np.float32), 16000, mode="reflect")
        phone = s.cv(torch.from_numpy(x)[None].to(s.dev)).repeat_interleave(2, 1)
        T = min(len(x) // 160, phone.shape[1])
        return phone[:, :T], s.f0(x)[:T]

    @torch.no_grad()
    def render(s, phone, f0, g, ratio, n, uv="zero", noise=0.5, seed=0):
        """g [256] speaker vector, ratio multiplies the pitch, n = output samples"""
        f0, rng = f0 * ratio, np.random.default_rng(seed); T, upp = len(f0), s.khz * 10
        full = dsp.fill_unvoiced(f0); src, _ = dsp.excitation(f0 if uv == "zero" else full, upp, s.khz * 1000, 0.0, rng.standard_normal(T * upp))
        t = lambda a: torch.from_numpy(a).to(s.dev)
        y = s.net(phone, t(dsp.coarse(f0 if uv == "zero" else full))[None], g[None, :, None].to(s.dev),
                  t(rng.standard_normal((1, 192, T)).astype(np.float32)) * noise, t(src)[None, None], 0, 0)
        return y[0, 0].cpu().numpy()[s.khz * 1000:][:n]


def median_f0(f0): return float(np.exp(np.median(np.log(f0[f0 > 0]))))


def voice_f0(eng=None):
    """median F0 of every VCTK reference clip, cached"""
    c = ROOT / "models/onnx/rvc/vctk_f0.json"
    if not c.exists():
        eng = eng or Offline()
        c.write_text(json.dumps({p.stem[:-4]: round(median_f0(eng.f0(load16(p))), 2) for p in sorted((ROOT / "models/voices/vctk").glob("*.wav"))}, indent=0))
    return json.loads(c.read_text())


def speaker_ids():  # p-number -> row of the speaker table
    return {v["speaker"]: v["id"] for v in json.loads((ROOT / "models/onnx/rvc/speakers.json").read_text())["voices"]}


def main():
    a = argparse.ArgumentParser(); a.add_argument("out"); a.add_argument("--khz", type=int, default=48)
    a.add_argument("--uv", default="zero"); a.add_argument("--noise", type=float, default=0.5); a.add_argument("--device", default="mps"); a = a.parse_args()
    eng, vf, ids, out = Offline(a.khz, a.device), voice_f0(), speaker_ids(), pathlib.Path(a.out); out.mkdir(parents=True, exist_ok=True)
    for s in SOURCES:
        x = load16(ROOT / f"testdata/sources/{s}.wav"); phone, f0 = eng.analyse(x); m = median_f0(f0[100:-100])
        for t in TARGETS:
            sf.write(out / f"{s}__{t}.wav", eng.render(phone, f0, eng.emb[ids[t]], vf[t] / m, len(x) * a.khz // 16, a.uv, a.noise), a.khz * 1000)


if __name__ == "__main__": main()
