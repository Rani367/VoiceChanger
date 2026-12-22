"""Every DSP step around the RVC networks, in plain numpy. The Rust engine mirrors this file line by line."""
import numpy as np

# ---------------------------------------------------------------- RMVPE front end and pitch decode
_hz2mel = lambda f: 2595 * np.log10(1 + f / 700)
_mel2hz = lambda m: 700 * (10 ** (m / 2595) - 1)


def mel_filters(sr=16000, n_fft=1024, n=128, lo=30.0, hi=8000.0):
    """HTK mel scale, triangles scaled to unit area (librosa: htk=True, norm='slaney') -> [128, 513] f32"""
    e = _mel2hz(np.linspace(_hz2mel(lo), _hz2mel(hi), n + 2)); f = np.fft.rfftfreq(n_fft, 1 / sr)
    up, down = (f - e[:-2, None]) / (e[1:-1] - e[:-2])[:, None], (e[2:, None] - f) / (e[2:] - e[1:-1])[:, None]
    return (np.maximum(0, np.minimum(up, down)) * (2 / (e[2:] - e[:-2]))[:, None]).astype(np.float32)


MEL = mel_filters()
HANN = (0.5 - 0.5 * np.cos(2 * np.pi * np.arange(1024) / 1024)).astype(np.float32)


def log_mel(x):
    """x holds 512 samples of context on both sides of the frame centres: frame k covers x[160k : 160k+1024] -> [128, T]"""
    fr = np.lib.stride_tricks.sliding_window_view(x, 1024)[::160]
    return np.log(np.maximum(MEL @ np.abs(np.fft.rfft(fr * HANN, axis=1)).astype(np.float32).T, 1e-5))


def pad32(mel):
    """zero-pad frames on the right to a multiple of 32, as the network needs"""
    return np.pad(mel, ((0, 0), (0, -mel.shape[1] % 32)))[None]


CENTS = np.pad(20 * np.arange(360) + 1997.3794084376191, 4)  # the padding is zero, so edge bins pull nothing


def decode_f0(sal, thr=0.03):
    """salience [T, 360] -> Hz [T], 0 where unvoiced: mean of the 9 bins around the peak, weighted by salience"""
    c = sal.argmax(1)[:, None] + np.arange(9); s = np.pad(sal, ((0, 0), (4, 4)))
    w = np.take_along_axis(s, c, 1).astype(np.float64)
    f = 10 * 2 ** ((w * CENTS[c]).sum(1) / np.maximum(w.sum(1), 1e-12) / 1200)
    return np.where(sal.max(1) > thr, f, 0.0).astype(np.float32)


def fill_unvoiced(f0):
    """linear interpolation through unvoiced frames, edge values held (what official RVC does)"""
    v = np.flatnonzero(f0 > 0)
    return f0 if len(v) == 0 else np.interp(np.arange(len(f0)), v, f0[v]).astype(np.float32)


_M0, _M1 = 1127 * np.log(1 + 50 / 700), 1127 * np.log(1 + 1100 / 700)


def coarse(f0):
    """Hz -> pitch token 1..255 (unvoiced 0 Hz -> 1), rounding half to even"""
    return np.rint(np.clip((1127 * np.log1p(f0.astype(np.float64) / 700) - _M0) * 254 / (_M1 - _M0) + 1, 1, 255)).astype(np.int64)


# ---------------------------------------------------------------- excitation of the NSF decoder
def excitation(f0, upp, sr, phase0, noise):
    """f0 [F] Hz (0 = unvoiced), noise [F*upp] ~ N(0,1), phase0 in cycles -> (source [F*upp] f32, phase at every frame start [F+1])

    voiced:   0.1 sin(2 pi phase) + 0.003 noise        unvoiced: (0.1/3) noise
    """
    step = f0.astype(np.float64) / sr
    ph = np.concatenate([[phase0], phase0 + np.cumsum(step * upp)])
    p = (ph[:-1, None] + step[:, None] * np.arange(1, upp + 1)).ravel(); v = np.repeat(f0 > 0, upp)
    return np.where(v, 0.1 * np.sin(2 * np.pi * (p % 1.0)) + 0.003 * noise, 0.1 / 3 * noise).astype(np.float32), ph % 1.0


# ---------------------------------------------------------------- 48 kHz -> 16 kHz streaming decimator
def fir3(taps=97, cut=7600.0, beta=8.0):
    """Kaiser-windowed sinc at 48 kHz, unit DC gain, group delay (taps-1)/2 = 48 samples = 1 ms"""
    n = np.arange(taps) - (taps - 1) / 2
    h = 2 * cut / 48000 * np.sinc(2 * cut / 48000 * n) * np.kaiser(taps, beta)
    return (h / h.sum()).astype(np.float32)


class Decimator:
    """push 3n samples at 48 kHz, get n at 16 kHz, delayed by 1 ms"""
    def __init__(s): s.h = fir3(); s.hist = np.zeros(len(s.h) - 1, np.float32)

    def push(s, x):
        b = np.concatenate([s.hist, x]); s.hist = b[len(x):].copy()
        return (np.lib.stride_tricks.sliding_window_view(b, len(s.h))[::3] @ s.h[::-1]).astype(np.float32)


# ---------------------------------------------------------------- joining blocks
def fades(n):
    """sin^2 / cos^2 pair that sums to one, for coherent signals"""
    a = np.sin(0.5 * np.pi * (np.arange(n) + 0.5) / n) ** 2
    return a.astype(np.float32), (1 - a).astype(np.float32)


def sola_offset(x, tail, search):
    """start in 0..=search where x lines up best with tail: normalised cross-correlation"""
    n = len(tail); w = np.lib.stride_tricks.sliding_window_view(x[:n + search], n)
    return int(np.argmax(w @ tail / np.sqrt((w ** 2).sum(1) + 1e-8)))


# ---------------------------------------------------------------- quiet input must stay quiet
class Gate:
    """The voice model turns silence into -30..-37 dBFS of hiss. Below thr_db the output is pushed down by 2 dB per dB.

    It opens at once and one frame early, waits 15 frames (150 ms) before it closes, and closes by 3 dB per frame: gaps between words keep
    their natural background, and only real pauses go silent. (Without the wait mos fell by 0.1.)"""
    def __init__(s, thr_db): s.thr, s.db, s.hold, s.last = thr_db, -80.0, 0, 1e-4

    def __call__(s, e, y, n=480):
        """e [B+2] = mean square of the 10 ms input frames before, in and after the block, y [B*n] output samples -> y with gain applied"""
        g = []
        for l in 10 * np.log10(np.maximum(np.maximum(np.maximum(e[:-2], e[1:-1]), e[2:]), 1e-12)):  # the loudest of three neighbours
            v = float(np.clip(2 * (l - s.thr), -80, 0))
            if v >= s.db: s.db, s.hold = v, 15
            elif s.hold > 0: s.hold -= 1
            else: s.db = max(v, s.db - 3)
            g.append(10 ** (s.db / 20))
        a = np.array([s.last] + g[:-1], np.float32); g = np.array(g, np.float32); s.last = float(g[-1])  # ramp from the last frame's gain to this one's
        return (y.reshape(-1, n) * (a[:, None] + (g - a)[:, None] * (np.arange(1, n + 1) / n).astype(np.float32))).ravel()
