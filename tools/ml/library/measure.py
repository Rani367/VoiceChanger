"""Voice measurements of speech files: python measure.py OUT.json FILE_OR_DIR...

One row per file. Praat does the voice science, RMVPE (the engine's own tracker) the pitch.
cpps     smoothed cepstral peak prominence, dB: low = breathy          hnr     harmonics-to-noise ratio, dB: low = breathy or rough
jitter   cycle-to-cycle change of pitch, %                             shimmer the same for loudness, %
creak    share of voiced frames more than 5 semitones below the median, or with periods that jump
tilt     slope of the voiced spectrum 0.5-8 kHz, dB per octave          centre  its centre of gravity, Hz
effort   energy 1-4 kHz against 0.05-1 kHz in voiced frames, dB         air     energy 5-12 kHz against 1-4 kHz in voiced frames, dB
spread   standard deviation of pitch, semitones    rate  syllable-like loudness peaks per second    punch  standard deviation of speech level, dB
bands    level of the voiced spectrum in third octaves from 100 Hz, dB
"""
import json, os, pathlib, sys
os.environ.setdefault("VECLIB_MAXIMUM_THREADS", "1"); os.environ.setdefault("OMP_NUM_THREADS", "1")
from concurrent.futures import ProcessPoolExecutor
import numpy as np, onnxruntime as ort, parselmouth, scipy.signal, soundfile as sf, soxr
from parselmouth.praat import call
ROOT = pathlib.Path(__file__).resolve().parents[3]; sys.path.insert(0, str(ROOT / "tools/ml/rvc"))
import dsp
_rmvpe = None


def pitch_track(x, sr):
    """Hz per 10 ms, 0 = unvoiced"""
    global _rmvpe
    if _rmvpe is None:
        o = ort.SessionOptions(); o.intra_op_num_threads = 1
        _rmvpe = ort.InferenceSession(str(ROOT / "models/onnx/rvc/rmvpe.onnx"), o, providers=["CPUExecutionProvider"])
    x16 = scipy.signal.filtfilt(*scipy.signal.butter(5, 48, "high", fs=16000), soxr.resample(x, sr, 16000)).astype(np.float32)
    mel = dsp.log_mel(np.pad(x16, 512, mode="reflect"))
    return dsp.decode_f0(_rmvpe.run(None, {"mel": dsp.pad32(mel)})[0][0, :mel.shape[1]])


def measure(path):
    x, sr = sf.read(path, dtype="float32", always_2d=True); x = x.mean(1); x = x / (np.sqrt(np.mean(x ** 2)) + 1e-9) * 0.07
    f0 = pitch_track(x, sr); n = len(f0); hop = sr // 100
    level = 10 * np.log10(np.array([np.mean(x[max(0, k * hop - hop):k * hop + hop] ** 2) for k in range(n)]) + 1e-12)
    speech = level > np.percentile(level, 95) - 30; v = (f0 > 0) & speech; hz = f0[v]; med = float(np.exp(np.median(np.log(hz)))); st = 12 * np.log2(hz / med)
    lo, hi = max(40, med * 0.45), min(700, med * 2.4)
    snd = parselmouth.Sound(x.astype(np.float64), sr); pp = call(snd, "To PointProcess (periodic, cc)", lo, hi)
    perturb = lambda k: 100 * call(pp, f"Get jitter ({k})", 0, 0, 0.0001, 0.03, 1.3)
    shim = 100 * call([snd, pp], "Get shimmer (local)", 0, 0, 0.0001, 0.03, 1.3, 1.6)
    h = call(snd, "To Harmonicity (cc)", 0.01, lo, 0.1, 1.0).values[0]; hnr = float(np.mean(h[h > 0]))
    # cepstral peak over voiced parts only, so pauses and the share of consonants do not matter
    mask = np.repeat(v, hop)[:len(x)]; mask = np.pad(mask, (0, len(x) - len(mask))); vx = x[mask]
    pc = call(parselmouth.Sound(vx.astype(np.float64), sr), "To PowerCepstrogram", 60, 0.004, 5000, 50)
    cpps = call(pc, "Get CPPS", False, 0.02, 0.0005, 60, 500, 0.05, "Parabolic", 0.001, 0.05, "Exponential decay", "Robust")
    t = np.array([call(pp, "Get time from index", i + 1) for i in range(call(pp, "Get number of points"))]); d = np.diff(t); ok = (d > 1 / hi) & (d < 1 / lo)
    jump = ok[1:] & ok[:-1] & (np.abs(np.log(d[1:] / d[:-1])) > np.log(1.25)); pairs = max(1, int((ok[1:] & ok[:-1]).sum()))
    fr, p = scipy.signal.welch(vx, sr, nperseg=2048 * sr // 48000, noverlap=0); band = lambda a, b: 10 * np.log10(p[(fr >= a) & (fr < b)].sum() + 1e-15)
    edges = 100 * 2 ** (np.arange(0, 6.34, 1 / 3)); third = np.array([band(a, b) for a, b in zip(edges[:-1], edges[1:])]); octave = np.arange(len(third)) / 3
    e = scipy.signal.sosfiltfilt(scipy.signal.butter(2, 8, fs=100, output="sos"), level); peaks, _ = scipy.signal.find_peaks(e, height=np.percentile(level, 95) - 22, prominence=2.5)
    q = lambda a: float(np.percentile(hz, a))
    return dict(file=pathlib.Path(path).stem, seconds=round(float(speech.sum() / 100), 2), f0_low=q(5), f0_median=med, f0_high=q(95), spread=float(st[np.abs(st) < 12].std()),
                cpps=cpps, hnr=hnr, jitter=perturb("local"), jitter_ppq5=perturb("ppq5"), shimmer=shim, creak=100 * float(np.mean(st < -5)), jump=100 * float(jump.sum() / pairs),
                tilt=float(np.polyfit(octave[7:], third[7:], 1)[0]), centre=float((fr * p).sum() / p.sum()), effort=band(1000, 4000) - band(50, 1000), air=band(5000, 12000) - band(1000, 4000),
                rate=float(len(peaks) / (speech.sum() / 100)), punch=float(level[speech].std()), bands=[round(float(b), 2) for b in third])


if __name__ == "__main__":
    out, files = pathlib.Path(sys.argv[1]), []
    for a in map(pathlib.Path, sys.argv[2:]): files += sorted(a.glob("*.wav")) if a.is_dir() else [a]
    with ProcessPoolExecutor(2) as ex: rows = list(ex.map(measure, map(str, files), chunksize=4))
    out.write_text(json.dumps(rows, indent=0, default=float)); print(len(rows), "files ->", out)
