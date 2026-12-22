"""Score converted speech. Every engine is judged by this one script.

usage: python score.py <dir with SOURCE__TARGET.wav files> [--json out.json]
SOURCE is a name in testdata/sources, TARGET a VCTK id with a clip in models/voices/vctk.

mos    DistillMOS naturalness (1-5)          ovrl  DNSMOS overall (1-5)
tgt    speaker similarity to the target      src   similarity left to the original speaker (lower is better)
wer    words changed versus a transcript of the source, %      f0r  pitch-contour correlation with the source
"""
import argparse, json, os, pathlib, re, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
import numpy as np, onnxruntime as ort, soundfile as sf, soxr, torch
import torchaudio.compliance.kaldi as kaldi

ROOT = pathlib.Path(__file__).resolve().parents[2]
SRC, REF, EV = ROOT / "testdata/sources", ROOT / "models/voices/vctk", ROOT / "models/eval"


def load16(p):
    x, sr = sf.read(p, dtype="float32", always_2d=True)
    x = x.mean(1)
    x = soxr.resample(x, sr, 16000) if sr != 16000 else x
    return x * (10 ** (-23 / 20) / (np.sqrt(np.mean(x**2)) + 1e-9))  # level-match so loudness never sways a score


def session(p):
    o = ort.SessionOptions(); o.intra_op_num_threads = 1
    return ort.InferenceSession(str(p), o, providers=["CPUExecutionProvider"])


SPK, DNS = session(EV / "wespeaker_resnet34_LM.onnx"), session(EV / "dnsmos_sig_bak_ovr.onnx")


def embed(x):
    f = kaldi.fbank(torch.from_numpy(x * 32768)[None], num_mel_bins=80, sample_frequency=16000, window_type="hamming", dither=0.0)
    e = SPK.run(None, {SPK.get_inputs()[0].name: (f - f.mean(0)).numpy()[None]})[0].ravel()
    return e / np.linalg.norm(e)


def dnsmos(x):
    n = 144160
    while len(x) < n: x = np.concatenate([x, x])
    hops = range(0, len(x) - n + 1, 16000)
    o = np.mean([DNS.run(None, {DNS.get_inputs()[0].name: x[h:h + n][None]})[0][0][2] for h in hops])
    return float(-0.06766283 * o * o + 1.11546468 * o + 0.04602535)


def f0(x):
    import librosa
    return librosa.pyin(x, fmin=60, fmax=500, sr=16000, frame_length=1024, hop_length=320)[0]


def f0corr(a, b):
    n = min(len(a), len(b)); best = np.nan
    for s in range(-8, 9):  # allow up to 160 ms of misalignment
        u, v = a[max(0, s):n + min(0, s)], b[max(0, -s):n + min(0, -s)]
        k = ~np.isnan(u) & ~np.isnan(v)
        if k.sum() > 30: best = np.nanmax([best, np.corrcoef(np.log(u[k]), np.log(v[k]))[0, 1]])
    return float(best)


def transcribe(files):
    with tempfile.TemporaryDirectory() as d:
        names = []
        for i, f in enumerate(files):
            w = f"{d}/{i:04}.wav"; sf.write(w, load16(f), 16000, subtype="PCM_16"); names.append(w)
        parts = [names[i::2] for i in range(2)]
        def run(p):
            if p: subprocess.run(["whisper-cli", "-m", str(EV / "ggml-small.en-q5_1.bin"), "-t", "2", "-np", "-nt", "-otxt", "-l", "en",
                                  *sum((["-f", w] for w in p), [])], check=True, capture_output=True)
        with ThreadPoolExecutor(2) as ex: list(ex.map(run, parts))
        return [re.sub(r"[^a-z0-9' ]", " ", re.sub(r"\[.*?\]|\(.*?\)", " ", open(w + ".txt").read().lower())).split() for w in names]


def wer(r, h):
    d = np.arange(len(h) + 1)
    for i, a in enumerate(r, 1):
        p, d[0] = d[0], i
        for j, b in enumerate(h, 1): p, d[j] = d[j], min(d[j] + 1, d[j - 1] + 1, p + (a != b))
    return 100 * d[-1] / max(1, len(r))


def main():
    a = argparse.ArgumentParser(); a.add_argument("dir"); a.add_argument("--json"); a = a.parse_args()
    files = sorted(p for p in pathlib.Path(a.dir).glob("*__*.wav"))
    if not files: sys.exit("no SOURCE__TARGET.wav files found")
    torch.set_num_threads(4)
    import distillmos
    mos = distillmos.ConvTransformerSQAModel().eval()
    srcs = {f.stem.split("__")[0] for f in files}; tgts = {f.stem.split("__")[1] for f in files}
    missing = [s for s in srcs if not (SRC / f"{s}.wav").exists()] + [t for t in tgts if not (REF / f"{t}_023.wav").exists()]
    if missing: sys.exit(f"unknown source or target: {missing}")
    sx = {s: load16(SRC / f"{s}.wav") for s in srcs}
    with ThreadPoolExecutor(4) as ex:
        se = dict(zip(sx, ex.map(embed, sx.values()))); sf0 = dict(zip(sx, ex.map(f0, sx.values())))
        te = {t: embed(load16(REF / f"{t}_023.wav")) for t in tgts}
        def one(f):
            s, t = f.stem.split("__")[:2]; x = load16(f); e = embed(x)
            return dict(file=f.name, source=s, target=t, ovrl=dnsmos(x), tgt=float(e @ te[t]), src=float(e @ se[s]), f0r=f0corr(sf0[s], f0(x)))
        rows = list(ex.map(one, files))
    with torch.no_grad():
        for r, f in zip(rows, files): r["mos"] = float(mos(torch.from_numpy(load16(f))[None]))
    names = sorted(srcs); txt = transcribe([SRC / f"{s}.wav" for s in names] + files); ref = dict(zip(names, txt))
    for r, h in zip(rows, txt[len(names):]): r["wer"] = wer(ref[r["source"]], h)
    K = ["mos", "ovrl", "tgt", "src", "wer", "f0r"]
    print(f"{'file':44}" + "".join(f"{k:>7}" for k in K))
    for r in rows: print(f"{r['file'][:43]:44}" + "".join(f"{r[k]:7.2f}" for k in K))
    print(f"{'MEAN of ' + str(len(rows)):44}" + "".join(f"{np.nanmean([r[k] for r in rows]):7.2f}" for k in K))
    if a.json: json.dump(rows, open(a.json, "w"), indent=1)


main()
