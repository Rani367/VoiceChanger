"""Hand-written signal processing for MeanVC 2, in NumPy only: what the Rust caller has to reproduce."""
import numpy as np

SR, HOP, FRAME = 16000, 160, 400


def _povey(): return (0.5 - 0.5 * np.cos(2 * np.pi * np.arange(FRAME) / (FRAME - 1))) ** 0.85


def _kaldi_mel(bins=80, fft=512, lo=20.0, hi=8000.0):
    mel = lambda f: 1127.0 * np.log(1.0 + f / 700.0)
    edges = mel(lo) + np.arange(bins + 2) * (mel(hi) - mel(lo)) / (bins + 1)
    m = mel(np.arange(fft // 2) * SR / fft)[None]
    l, c, r = edges[:-2, None], edges[1:-1, None], edges[2:, None]
    return np.maximum(0, np.minimum((m - l) / (c - l), (r - m) / (r - c)))  # [80,256]; the Nyquist bin is unused


WINDOW, MEL = _povey(), _kaldi_mel()


def fbank(x):
    """x: float samples in -1..1. Frame k covers samples 160k .. 160k+400. Returns [frames, 80] natural-log mel power."""
    n = (len(x) - FRAME) // HOP + 1
    if n < 1: return np.zeros((0, 80), np.float32)
    f = np.lib.stride_tricks.sliding_window_view(x.astype(np.float64) * 32768.0, FRAME)[::HOP][:n]
    f = f - f.mean(1, keepdims=True)                                         # remove DC per frame
    f = np.concatenate([f[:, :1] * 0.03, f[:, 1:] - 0.97 * f[:, :-1]], 1)    # pre-emphasis; first sample uses itself
    p = np.abs(np.fft.rfft(f * WINDOW, 512)[:, :256]) ** 2
    return np.log(np.maximum(p @ MEL.T, np.finfo(np.float32).eps)).astype(np.float32)


def training_mel(x):
    """The mel the DiT was trained on (preprocess/extract_mel.py): only needed to fit a voice. [T,80] in -1..1."""
    import librosa
    x = x[:len(x) // HOP * HOP]
    s = np.abs(librosa.stft(y=x, n_fft=1024, hop_length=HOP, win_length=640))
    m = librosa.filters.mel(sr=SR, n_fft=1024, n_mels=80, fmin=0, fmax=8000) @ s
    db = 20 * np.log10(np.maximum(10 ** (-115 / 20), m)) - 20
    return np.clip(2 * (db + 115) / 115 - 1, -1, 1).T[:len(x) // HOP].astype(np.float32)


def load16(path):
    import soundfile as sf, soxr
    x, sr = sf.read(path, dtype="float32", always_2d=True); x = x.mean(1)
    return x if sr == SR else soxr.resample(x, sr, SR, quality="HQ").astype(np.float32)
