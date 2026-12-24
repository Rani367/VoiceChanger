"""What others hear while nobody speaks: synthetic noises, one kind after the other, with speech between them.

usage: noises.py make FOLDER [LEVEL] [SETTING] [SOURCE]   the sound and a script for the example `prove`; LEVEL is how loud the noise is against the
                                                          speech (-14 dB), SETTING that of "Remove noise" (off), SOURCE a recording (Antoni)
       noises.py read FOLDER                              after `prove FOLDER/script.txt FOLDER`: bursts above -50 dBFS, share of the time, loudest 10 ms
"""
import json, pathlib, sys
import numpy as np, soundfile as sf, soxr
from scipy.signal import butter, sosfilt, lfilter

ROOT, R = pathlib.Path(__file__).resolve().parents[3], 48000


def bp(x, lo, hi, o=2): return sosfilt(butter(o, [lo, hi], "band", fs=R, output="sos"), x)
def hp(x, f, o=2): return sosfilt(butter(o, f, "high", fs=R, output="sos"), x)
def lp(x, f, o=2): return sosfilt(butter(o, f, "low", fs=R, output="sos"), x)
def modes(g, n, freqs, decays, amps):
    t = np.arange(n) / R; y = np.zeros(n)
    for f, d, a in zip(freqs, decays, amps): y += a * np.exp(-t / d) * np.sin(2 * np.pi * f * t + g.uniform(0, 6))
    return y
def add(y, at, x, gain=1.0):
    at = int(at); n = min(len(x), len(y) - at)
    if n > 0: y[at:at + n] += gain * x[:n]
def res(x, f, bw):
    r = np.exp(-np.pi * bw / R); a = [1, -2 * r * np.cos(2 * np.pi * f / R), r * r]
    return lfilter([1 - r], a, x)
def tract(x, fs, bws, g): return sum(k * res(x, f, b) for f, b, k in zip(fs, bws, g))

def press(g, heavy=False, clicky=False):
    n = int(.12 * R); lo = (90, 260) if heavy else (180, 700)
    body = modes(g, n, g.uniform(*lo, 3), g.uniform(.008, .03, 3), g.uniform(.5, 1, 3)) + modes(g, n, g.uniform(900, 3500, 4), g.uniform(.002, .008, 4), g.uniform(.2, .6, 4))
    snap = hp(g.standard_normal(n), 2000) * np.exp(-np.arange(n) / R / .0015) * (1.2 if clicky else .5)
    return body + snap
def keys(g, secs, clicky=False, t0=.2):
    y = np.zeros(int(secs * R)); t = t0
    while t < secs - .3:
        s = press(g, g.random() < .12, clicky); k = g.uniform(.5, 1)
        add(y, t * R, s, k); add(y, (t + g.uniform(.06, .13)) * R, press(g, False, clicky), .4 * k)
        t += g.choice([g.uniform(.09, .25), g.uniform(.5, 1.6)], p=[.8, .2])
    return y
def clicks(g, secs):
    y = np.zeros(int(secs * R)); t = .3
    while t < secs - .3:
        for dt, k in ((0, 1), (g.uniform(.05, .12), .7)):
            n = int(.03 * R); add(y, (t + dt) * R, modes(g, n, g.uniform(1200, 5500, 5), g.uniform(.001, .004, 5), g.uniform(.3, 1, 5)) + .4 * hp(g.standard_normal(n), 3000) * np.exp(-np.arange(n) / R / .001), k)
        t += g.uniform(.3, 1.4)
    return y
def breath(g, secs):
    y = np.zeros(int(secs * R)); t = .2
    while t < secs - 1.2:
        for inward in (True, False):
            d = g.uniform(.35, .9); n = int(d * R); e = np.sin(np.pi * np.linspace(0, 1, n) ** g.uniform(.6, 1.4)) ** 1.5
            f = [g.uniform(500, 800), g.uniform(1300, 1900), g.uniform(2400, 3000), g.uniform(3500, 5500)]
            k = [.5, 1, .9, .7] if inward else [1, .7, .4, .3]
            x = tract(g.standard_normal(n), f, [250, 300, 400, 900], k); x *= 1 + .2 * lp(g.standard_normal(n), 12, 1) * 20
            add(y, t * R, x / x.std() * e); t += d + g.uniform(.05, .3)
        t += g.uniform(.5, 1.5)
    return y
def sniff(g, secs):
    y = np.zeros(int(secs * R)); t = .3
    while t < secs - .6:
        n = int(g.uniform(.15, .4) * R); e = np.linspace(0, 1, n) ** 1.5 * np.minimum(1, np.linspace(12, 0, n))
        x = bp(g.standard_normal(n), 1200, 8000, 1) + .4 * tract(g.standard_normal(n), [900, 2300], [300, 400], [1, 1]) * 20
        add(y, t * R, x / x.std() * e); t += g.uniform(.7, 2)
    return y
def knocks(g, secs):
    y = np.zeros(int(secs * R)); t = .4
    while t < secs - .8:
        fs = g.uniform(70, 500, 5); ds = g.uniform(.02, .08, 5)
        for i in range(g.integers(1, 4)):
            n = int(.35 * R); x = modes(g, n, fs, ds, g.uniform(.4, 1, 5)) + .5 * modes(g, n, g.uniform(700, 2500, 4), g.uniform(.003, .01, 4), g.uniform(.3, .8, 4))
            add(y, (t + i * g.uniform(.15, .22)) * R, x, g.uniform(.6, 1))
        t += g.uniform(1, 2)
    return y
def chair(g, secs):
    y = np.zeros(int(secs * R)); t = .4
    while t < secs - 1.2:
        d = g.uniform(.2, .8); n = int(d * R); f = np.interp(np.linspace(0, 1, n), np.linspace(0, 1, 5), g.uniform(25, 160, 5)); ph = np.cumsum(f * (1 + .25 * lp(g.standard_normal(n), 30, 1) * 25) / R)
        p = np.zeros(n); at = np.flatnonzero(np.diff(np.floor(ph)) > 0); p[at] = g.uniform(.3, 1, len(at))
        x = tract(p + .002 * g.standard_normal(n), g.uniform(350, 2600, 4), g.uniform(60, 200, 4), g.uniform(.4, 1, 4)); x *= np.sin(np.pi * np.linspace(0, 1, n)) ** .5
        add(y, t * R, x / np.abs(x).max())
        if g.random() < .6: add(y, (t + d) * R, modes(g, int(.2 * R), g.uniform(50, 220, 3), g.uniform(.02, .05, 3), [1, 1, 1]) / 3)
        t += d + g.uniform(.6, 1.5)
    return y
def rustle(g, secs):
    y = np.zeros(int(secs * R)); t = .3
    while t < secs - .8:
        d = g.uniform(.3, 1.4); n = int(d * R); imp = (g.random(n) < 250 / R) * g.exponential(1, n)
        x = lfilter([1], [1, -np.exp(-1 / (.0015 * R))], imp) * hp(g.standard_normal(n), 1500, 1) + .15 * hp(g.standard_normal(n), 2500, 1)
        e = np.interp(np.linspace(0, 1, n), np.linspace(0, 1, 8), np.r_[0, g.uniform(.3, 1, 6), 0]); add(y, t * R, x / x.std() * e); t += d + g.uniform(.4, 1.2)
    return y
def fan(g, secs):
    n = int(secs * R); w = g.standard_normal(n); x = lp(w, 400, 1) * 3 + lp(w, 3000, 1) * .5 + .03 * w; t = np.arange(n) / R
    x = x / x.std() * (1 + .1 * np.sin(2 * np.pi * 23 * t)); x += .25 * sum(np.sin(2 * np.pi * 118 * h * t + h) / h for h in range(1, 6))
    return x * np.clip((t - .5) / 1.0, 0, 1)
def cough(g, secs):
    y = np.zeros(int(secs * R)); t = .5
    while t < secs - 1:
        f0 = g.uniform(110, 260)
        for i in range(g.integers(1, 4)):
            n1, n2 = int(g.uniform(.03, .07) * R), int(g.uniform(.12, .28) * R); fs = [g.uniform(500, 900), g.uniform(1200, 1800), g.uniform(2300, 3000), 4200]
            a = tract(g.standard_normal(n1), fs, [150, 200, 250, 500], [1, 1, .8, .6]); a = a / a.std() * np.exp(-np.arange(n1) / n1 * 1.2)
            f = f0 * np.linspace(1.1, .7, n2) * (1 + .1 * lp(g.standard_normal(n2), 60, 1) * 15); ph = np.cumsum(f / R); p = np.zeros(n2); p[np.flatnonzero(np.diff(np.floor(ph)) > 0)] = 1
            b = tract(p * 6 + .25 * g.standard_normal(n2), fs, [120, 160, 220, 400], [1, .7, .5, .3]); b = b / b.std() * .5 * np.exp(-np.arange(n2) / n2 * 2.5)
            add(y, t * R, np.r_[a, b]); t += (n1 + n2) / R + g.uniform(.06, .2)
        t += g.uniform(1, 2)
    return y
def smack(g, secs):
    y = np.zeros(int(secs * R)); t = .3
    while t < secs - .4:
        for i in range(g.integers(1, 5)):
            n = int(.03 * R); add(y, (t + i * g.uniform(.02, .09)) * R, tract(np.r_[1, np.zeros(n - 1)] + .1 * g.standard_normal(n) * np.exp(-np.arange(n) / 200), g.uniform(800, 4200, 3), g.uniform(150, 500, 3), [1, 1, 1]) * 20, g.uniform(.4, 1))
        t += g.uniform(.5, 1.5)
    return y
KINDS = dict(keys=keys, clicky_keys=lambda g, s: keys(g, s, True), clicks=clicks, breath=breath, sniff=sniff, knocks=knocks, chair=chair, rustle=rustle, fan=fan, cough=cough, lips=smack)


def rms(x): return np.sqrt((x[:len(x) // 480 * 480].reshape(-1, 480) ** 2).mean(1) + 1e-14)
def loud(x, share, db): return x * 10 ** (db / 20) / np.percentile(rms(x), share)


def make(folder, level=-14.0, setting="off", source="Antoni"):
    out, g = pathlib.Path(folder), np.random.default_rng(1); out.mkdir(parents=True, exist_ok=True)
    x, r = sf.read(ROOT / f"testdata/sources/{source}.wav", dtype="float32", always_2d=True); speech = loud(soxr.resample(x.mean(1), r, R), 90, -26); parts, marks, at, said = [], [], 0, 4.0
    def put(kind, y):
        nonlocal at
        marks.append([kind, at / R, (at + len(y)) / R]); parts.append(y); at += len(y)
    put("speech", speech[:4 * R])
    for kind, f in KINDS.items():
        put("pause", np.zeros(int(.9 * R))); put(kind, loud(f(g, 6.0), 98, -26 + float(level))); put("pause", np.zeros(int(.9 * R))); put("speech", speech[int(said * R):int((said + 1.5) * R)]); said = 0 if said > 7 else said + 1.5
    y = np.concatenate(parts); y = y + 8e-4 * lp(g.standard_normal(len(y)), 3000, 1)
    sf.write(out / "noises.wav", np.clip(y, -1, 1), R, subtype="PCM_24"); (out / "marks.json").write_text(json.dumps(marks))
    (out / "script.txt").write_text(f"noise {setting}\nquality best\nvoice Tundra\nstart\n0 say {(out / 'noises.wav').resolve()}\n{len(y) / R + 1:.1f} end\n")


def read(folder):
    out = pathlib.Path(folder); a, b = [20 * np.log10(rms(sf.read(out / f"{n}.wav", dtype="float32")[0])) for n in ("in", "out")]; marks = json.loads((out / "marks.json").read_text())
    u, v = np.maximum(a[:400], -60), np.maximum(b, -60); late = max(range(10, 80), key=lambda k: np.corrcoef(u, v[k:400 + k])[0, 1]); total = []
    print(f"delay {10 * late} ms; what comes out of")
    for kind, start, end in marks:
        # The voice before may take 0.3 s to die away.
        e = b[int(100 * start) + late + 12:int(100 * end) + late + 12]; on = np.convolve(e > -50, np.ones(5), "same") > 0; bursts = int((np.diff(np.r_[0, on]) == 1).sum())
        if kind not in ("speech", "pause"): total.append((bursts, np.mean(e > -50))); print(f"  {kind:12} {bursts:3} bursts, {100 * total[-1][1]:3.0f} % audible, loudest {max(e.max(), -99):4.0f} dBFS")
    print(f"  all          {sum(t[0] for t in total):3} bursts, {100 * np.mean([t[1] for t in total]):.1f} % of the time")


{"make": make, "read": read}[sys.argv[1]](*sys.argv[2:])
