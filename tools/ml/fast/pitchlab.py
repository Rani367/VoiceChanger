"""Pitch trackers as the live engine would use them (80 ms blocks, 60 ms of lookahead), against trusted frames, clean and in noise.

Trusted: RMVPE over the whole clean clip and pYIN agree within 50 cents (voiced), or both say unvoiced. Columns: `miss` voiced frames called
unvoiced, `false` unvoiced frames called voiced, `octave` errors of 0.8 octave or more and `gross` errors above one semitone (of frames voiced in
both), `cents` median error of the rest, `steps` jumps above 4 semitones between neighbouring voiced frames per 1000 that the truth does not have."""
import os, pathlib, pickle, subprocess, sys
import librosa, numpy as np, torch
sys.path.append(str(pathlib.Path(__file__).resolve().parents[1] / "rvc")); sys.path.insert(0, str(pathlib.Path(__file__).parent))
import dsp, fcpe, rvcnet
from offline import ROOT, load16
from onnxio import SCRATCH
B, R = 8, 6; DEV = "mps"


def windows(x, F):
    """the F-frame windows of every step: frame F-1 is centred on the newest grid point, zeros stand for the future -> [steps, 160(F-1)+1024]"""
    n = len(x) // (160 * B); p = np.pad(x, (160 * (F - 1) + 512, 512)); out = []
    for k in range(1, n + 1):
        end = 160 * B * k; w = p[end:end + 160 * (F - 1) + 1024].copy(); w[160 * (F - 1) + 512 + 80:] = 0; out.append(w)  # 80 samples (TAIL) beyond the grid exist
    return np.stack(out)


def live(f, F, edge=1):
    """per-step window results [steps, F] -> the value every frame has when it is played: age R..R+B-1 frames"""
    s = len(f); out = np.zeros(s * B + F, np.float32)
    for k in range(s): out[k * B:k * B + B] = f[k, F - B - R:F - R]
    return out[R:s * B]  # step k plays frames that ended R frames ago


RM = rvcnet.rmvpe().to(DEV); FC = fcpe.Fcpe(fcpe.official().model).to(DEV)
def rm(w, thr=.03):
    F = (w.shape[1] - 1024) // 160 + 1; m = np.stack([dsp.log_mel(x) for x in w]); y = [RM(torch.from_numpy(m[i:i + 16]).to(DEV)).cpu().numpy() for i in range(0, len(m), 16)]
    return dsp.decode_f0(np.concatenate(y).reshape(-1, 360), thr).reshape(-1, F)
def fc(w, thr=.05, floor=-24.0):
    lev, m = 0.0, []
    for x in w: lev = max(float(np.sqrt(np.mean(x ** 2))), lev * .97); m.append(fcpe.log_mel(x, lev * 10 ** (floor / 20)))  # as in engine.py
    return np.stack([fcpe.decode(FC(torch.from_numpy(q[None]).to(DEV))[0].cpu().numpy(), thr) for q in m])


def yin(clips):
    """plain YIN on 64 ms windows, voiced where the cumulative difference dips below 0.15"""
    out = []
    for x in clips:
        f = librosa.yin(x, fmin=55, fmax=600, sr=16000, frame_length=1024, hop_length=160, trough_threshold=0.15)[:len(x) // 160]; fr = np.lib.stride_tricks.sliding_window_view(np.pad(x, 512), 1024)[::160][:len(f)]
        lag = np.round(16000 / f).astype(int); ok = np.array([np.corrcoef(a[:-l], a[l:])[0, 1] > .7 if a.std() > 1e-4 else False for a, l in zip(fr, lag)]); out.append(np.where(ok, f, 0))
    return out


def tap(clips, floor=60, delay=0.0):
    """the detector of crates/vc-dsp, one value per 2.67 ms; `delay` frames later = more certain"""
    names = []
    for i, x in enumerate(clips): p = f"{SCRATCH}/tap{i}.f32"; librosa.resample(x, orig_sr=16000, target_sr=48000).astype("<f4").tofile(p); names.append(p)
    subprocess.run(["cargo", "run", "-q", "--release", "-j2", "--manifest-path", str(pathlib.Path(__file__).parent / "pitchtap/Cargo.toml"), "--", str(floor)], input="\n".join(names), text=True, check=True, env={**os.environ, "CARGO_TARGET_DIR": str(SCRATCH / "target")}); out = []
    for p, x in zip(names, clips):
        h = np.fromfile(p + ".hz", "<f4"); t = np.clip(np.round((np.arange(len(x) // 160) * 480 + delay * 480) / 128).astype(int), 0, len(h) - 1); out.append(h[t])
    return out


def score(name, est, truth, uv):
    miss = fals = voi = unv = both = octv = gro = nb = st = 0; fine = []
    for e, t, u in zip(est, truth, uv):
        n = min(len(e), len(t)); e, t, u = e[10:n], t[10:n], u[10:n]; v = t > 0; b = v & (e > 0); c = 1200 * np.log2(e[b] / t[b])
        voi += v.sum(); miss += (v & (e == 0)).sum(); unv += u.sum(); fals += (u & (e > 0)).sum(); both += b.sum(); octv += (abs(c) > 960).sum(); gro += (abs(c) > 100).sum(); fine.append(abs(c)[abs(c) < 100])
        k = b[1:] & b[:-1]; j = lambda q: abs(12 * np.log2(np.maximum(q[1:], 1) / np.maximum(q[:-1], 1))) > 4; st += (k & j(e) & ~j(t)).sum(); nb += k.sum()
    r = dict(miss=100 * miss / voi, false=100 * fals / max(unv, 1), octave=100 * octv / both, gross=100 * gro / both, cents=np.median(np.concatenate(fine)), steps=1000 * st / nb)
    print(f"{name:28}" + "".join(f"  {k} {v:5.2f}" for k, v in r.items()), flush=True); return r


def noises(clips, rng):
    """name -> noisy clips: pink room noise, five other talkers, a hum with harmonics"""
    n = max(map(len, clips)); f = np.fft.rfftfreq(n, 1 / 16000); pink = lambda: np.fft.irfft(np.fft.rfft(rng.standard_normal(n)) / np.sqrt(np.maximum(f, 30)), n)
    def babble(i): return sum(np.resize(clips[(i + j) % len(clips)] / clips[(i + j) % len(clips)].std(), n) for j in (3, 7, 11, 17, 23))
    hum = lambda: sum(np.sin(2 * np.pi * 50 * h * np.arange(n) / 16000 + rng.uniform(0, 6)) / h for h in range(1, 12)) + 0.3 * pink() / pink().std()
    mix = lambda x, z, snr: (x + z[:len(x)] / z[:len(x)].std() * np.sqrt(np.mean(x ** 2)) * 10 ** (-snr / 20)).astype(np.float32)
    return {"clean": clips, "pink 20 dB": [mix(x, pink(), 20) for x in clips], "pink 10 dB": [mix(x, pink(), 10) for x in clips], "babble 15 dB": [mix(x, babble(i), 15) for i, x in enumerate(clips)], "hum 10 dB": [mix(x, hum(), 10) for x in clips]}


def material(n_vctk=20):
    files = sorted((ROOT / "testdata/sources").glob("*.wav")) + sorted((ROOT / "models/voices/vctk").glob("*.wav"))[::max(1, 106 // n_vctk)][:n_vctk]
    clips = [load16(p)[:16000 * 6] for p in files]; clips = [x[:len(x) // 1280 * 1280] * 0.07 / (x.std() + 1e-9) for x in clips]; T, U = [], []
    for x in clips:
        with torch.no_grad(): m = dsp.log_mel(np.pad(x, 512)); a = dsp.decode_f0(RM(torch.from_numpy(dsp.pad32(m)).to(DEV))[0].cpu().numpy())[:len(x) // 160]
        p = librosa.pyin(x, fmin=55, fmax=600, sr=16000, frame_length=1024, hop_length=160)[0][:len(a)]; q = np.nan_to_num(p); ok = (a > 0) & (q > 0) & (abs(np.log2(np.maximum(a, 1) / np.maximum(q, 1))) < 50 / 1200)
        T.append(np.where(ok, a, 0)); U.append((a == 0) & (q == 0))
    return [str(p.stem) for p in files], clips, T, U


if __name__ == "__main__":
    cache = SCRATCH / "material.pkl"
    if not os.path.exists(cache): pickle.dump(material(), open(cache, "wb"))
    names, clips, T, U = pickle.load(open(cache, "rb")); rng = np.random.default_rng(0); print(len(clips), "clips,", int(sum((t > 0).sum() for t in T)), "trusted voiced frames")
    with torch.no_grad():
        for cond, X in noises(clips, rng).items():
            print(cond); score("rmvpe (approved)", [live(rm(windows(x, 32)), 32) for x in X], T, U); score("fcpe, floor, 0.05", [live(fc(windows(x, 32)), 32) for x in X], T, U)
            score("fcpe as published, 0.006", [live(fc(windows(x, 32), .006, -200.0), 32) for x in X], T, U); score("vc-dsp, read 15 ms later", tap(X, delay=1.5), T, U); score("yin, 64 ms", yin(X), T, U)
