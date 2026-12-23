"""From measurements to the numbers on a voice card. Imported by collect.py and build.py.

Every measure is averaged over four converted clips (each source standardised on its own, so the source cancels out), then over that and the
speaker's real clip; the conversions, which are what people will hear, count twice. What depends on pitch alone is taken out of breath and grit: they say "for a voice of this height".

breath      cepstral peak (low), energy above 5 kHz
grit        harmonics-to-noise ratio (low), jitter, shimmer; from the real clip also creak
brightness  loudness-weighted centre of the spectrum, energy above 1 kHz against below (the usual measure of spectral tilt)
energy      from the real clip only: speed on the common text, loudness peaks per second, upward reach of the melody.
            It describes the speaker's delivery. Conversion replaces that by the user's own, so no text on a card may promise it.
"""
import numpy as np
SOURCES = ("Butter", "Antoni", "Andrea", "Blake")
CONV = dict(breath={"cpps": -1, "air": 1}, grit={"hnr": -1, "jitter_ppq5": 1, "shimmer": 1}, brightness={"sharp": 1, "effort": 1})
REAL = dict(breath={"cpps": -1, "air": 1}, grit={"hnr": -1, "jitter_ppq5": 1, "shimmer": 1, "creak": 1}, brightness={"sharp": 1, "effort": 1}, energy={"seconds": -1, "rate": 1, "reach": 1})
PITCH_FREE = ("breath", "grit")


def a_weight(f): return 20 * np.log10(12194 ** 2 * f ** 4 / ((f ** 2 + 20.6 ** 2) * np.sqrt((f ** 2 + 107.7 ** 2) * (f ** 2 + 737.9 ** 2)) * (f ** 2 + 12194 ** 2))) + 2


def derive(x):
    """adds sharp (octaves above 100 Hz, weighted by loudness, about power ** 0.23) and reach (semitones from the median up to the 95th percentile)"""
    b = np.array(x["bands"]); o = (np.arange(len(b)) + 0.5) / 3; l = 10 ** ((b + a_weight(100 * 2 ** o)) / 10 * 0.23)
    return x | dict(sharp=float((l * o).sum() / l.sum()), reach=float(12 * np.log2(x["f0_high"] / x["f0_median"])))


class Scale:
    """learned from the solo voices, then applied to them and to the blends"""
    def __init__(s, real, conv, f0):
        """real {voice: row}, conv {voice: {source: row}}, f0 {voice: Hz}"""
        s.v = sorted(real); s.lf = np.log2([f0[v] for v in s.v]); s.stat, s.fit = {}, {}
        for m in {m for t in CONV.values() for m in t}:
            for c in SOURCES: s.stat[c, m] = s._ms([conv[v][c][m] for v in s.v])
        for m in {m for t in REAL.values() for m in t}: s.stat["real", m] = s._ms([real[v][m] for v in s.v])
        s.ends = {}
        for t in ("breath", "grit", "brightness", "energy"):
            c = np.array([s._conv(t, conv[v], l) for v, l in zip(s.v, s.lf)]) if t in CONV else None; r = np.array([s._real(t, real[v], l) for v, l in zip(s.v, s.lf)])
            if c is not None: s.fit[t, "conv"] = s._line(t, c); s.fit[t, "real"] = s._line(t, r); c = np.array([s._conv(t, conv[v], l) for v, l in zip(s.v, s.lf)]); r = np.array([s._real(t, real[v], l) for v, l in zip(s.v, s.lf)])
            both = r if c is None else (2 * c / c.std() + r / r.std()) / 3; s.ends[t] = np.percentile(both, [3, 97]), (None if c is None else (np.percentile(c, [3, 97]), c.std(), r.std()))
            if c is not None: s.agree = getattr(s, "agree", {}) | {t: float(np.corrcoef(c, r)[0, 1])}

    _ms = staticmethod(lambda a: (float(np.mean(a)), float(np.std(a))))
    def _line(s, t, a): return np.polyfit(s.lf, a, 1) if t in PITCH_FREE else np.zeros(2)
    def _z(s, k, m, x): return (x - s.stat[k, m][0]) / s.stat[k, m][1]
    def _conv(s, t, rows, lf):
        return float(np.mean([sign * np.mean([s._z(c, m, rows[c][m]) for c in SOURCES]) for m, sign in CONV[t].items()]) - np.polyval(s.fit.get((t, "conv"), [0, 0]), lf))
    def _real(s, t, row, lf): return float(np.mean([sign * s._z("real", m, row[m]) for m, sign in REAL[t].items()]) - np.polyval(s.fit.get((t, "real"), [0, 0]), lf))

    def __call__(s, rows, f0, real=None):
        """0..1 per trait: 0 and 1 are the 3rd and 97th percentile of the solo voices. Blends have no real clip and no energy of their own."""
        lf, out = np.log2(f0), {}
        for t, (ends, c) in s.ends.items():
            if real is None and c is None: continue
            if real is None: x, (lo, hi) = s._conv(t, rows, lf), c[0]
            else: x, (lo, hi) = (s._real(t, real, lf) if c is None else (2 * s._conv(t, rows, lf) / c[1] + s._real(t, real, lf) / c[2]) / 3), ends
            out[t] = float(np.clip((x - lo) / (hi - lo), 0, 1))
        return out
