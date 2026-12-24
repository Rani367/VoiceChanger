"""Which voices are best for everybody?  python library/best.py FOLDER... [--in SOURCES] [--json OUT]

FOLDER holds SOURCE__SPEAKER.wav from the live engine (example convert_live), all sources for every speaker; several folders are averaged.
SOURCES is the folder with the recordings they were made from (testdata/sources). One row per voice:

mos      naturalness (DistillMOS, 1-5): mean and lowest source, then the mean for speakers above 140 Hz and below
ovrl     DNSMOS   sim  similarity to the speaker's own clip, mean and lowest
wer      words changed against a transcript of the source, %, on seven sources read one after the other. Andrea and Erick are not in English for the
         transcriber, and Glenn it misreads already in the original
jump     share of voiced frames whose pitch is more than 3 semitones away from the melody of the source, %, mean and highest
buzz     how much noisier than the speaker's own clip the vowels are, dB (harmonics-to-noise ratio of the clip minus that of the conversion)
"""
import argparse, json, pathlib, subprocess, sys, tempfile
import numpy as np, soundfile as sf, torch
from parselmouth import Sound
from parselmouth.praat import call
HERE = pathlib.Path(__file__).resolve().parent; ML = HERE.parent; sys.path[:0] = [str(HERE)]
from measure import pitch_track
src = (ML / "score.py").read_text(); assert src.rstrip().endswith("main()")
S = {"__name__": "score", "__file__": str(ML / "score.py")}; exec(compile(src.rstrip()[:-len("main()")], "score.py", "exec"), S)
MUTE = ("Andrea", "Erick", "Glenn"); PIECE = 28 * 16000  # the transcriber hears 30 s at a time


def hnr(path, hz):
    x, sr = sf.read(path, always_2d=True); h = call(Sound(x.mean(1), sr), "To Harmonicity (cc)", 0.01, max(40, 0.45 * hz), 0.1, 1.0).values[0]
    return float(np.mean(h[h > 0]))


def track(path):
    x, sr = sf.read(path, dtype="float32", always_2d=True); return pitch_track(x.mean(1), sr)


def jumps(a, b):
    n = min(len(a), len(b)); a, b = a[:n], b[:n]; k = (a > 0) & (b > 0); d = 12 * np.log2(b[k] / a[k])
    return 100 * float(np.mean(np.abs(d - np.median(d)) > 3))


def words(files):
    """Transcript of all files together, a pause between them, in pieces that fit."""
    pieces, now = [], []
    for f in files:
        x = np.concatenate([S["load16"](f), np.zeros(8000, "f4")])
        if now and sum(map(len, now)) + len(x) > PIECE: pieces.append(now); now = []
        now.append(x)
    with tempfile.TemporaryDirectory() as d:
        names = [f"{d}/{i}.wav" for i in range(len(pieces) + 1)]
        for n, p in zip(names, [*pieces, now]): sf.write(n, np.concatenate(p), 16000)
        return sum(S["transcribe"](names), [])


def main():
    a = argparse.ArgumentParser(); a.add_argument("folders", nargs="+", type=pathlib.Path); a.add_argument("--in", dest="sources", type=pathlib.Path, default=S["SRC"]); a.add_argument("--json"); a = a.parse_args()
    import distillmos
    torch.set_num_threads(3); mos = distillmos.ConvTransformerSQAModel().eval(); known = {v["parts"][0][1]: v for v in json.loads((HERE / "measured.json").read_text()) if len(v["parts"]) == 1}
    f0 = json.loads((S["ROOT"] / "models/onnx/rvc/source_f0.json").read_text()); names = sorted({f.stem.split("__")[0] for d in a.folders for f in d.glob("*__p*.wav")}); spoken = [n for n in names if n not in MUTE]
    voices = sorted({f.stem.split("__")[1] for d in a.folders for f in d.glob("*__p*.wav")}); melody = {n: track(a.sources / f"{n}.wav") for n in names}; said = words([a.sources / f"{n}.wav" for n in spoken]); out = []
    for v in voices:
        ref = S["REF"] / f"{v}_023.wav"; own, hz = S["embed"](S["load16"](ref)), known[v]["pitch"][1]; clean = hnr(ref, hz); rows = []; at = lambda n: [p for d in a.folders if (p := d / f"{n}__{v}.wav").exists()]
        for n in names:
            for f in at(n):
                x = S["load16"](f)
                with torch.no_grad(): m = float(mos(torch.from_numpy(x)[None]))
                rows.append(dict(source=n, mos=m, ovrl=S["dnsmos"](x), sim=float(S["embed"](x) @ own), jump=jumps(melody[n], track(f)), buzz=clean - hnr(f, hz)))
        out.append(dict(voice=v, wer=S["wer"](said, words([at(n)[0] for n in spoken])), rows=rows)); g = lambda k, keep=lambda n: True: np.array([r[k] for r in rows if keep(r["source"])]); m, j = g("mos"), g("jump")
        high = lambda n: f0[n] > 140; h, l = g("mos", high), g("mos", lambda n: not high(n))
        print(f"{v} {hz:4.0f} Hz  mos {m.mean():.2f} lowest {m.min():.2f} | high {h.mean():.2f} low {l.mean():.2f} | ovrl {g('ovrl').mean():.2f} | sim {g('sim').mean():.2f} {g('sim').min():.2f} | wer {out[-1]['wer']:4.1f} | jump {j.mean():4.1f} {j.max():4.1f} | buzz {g('buzz').mean():4.1f}", flush=True)
    if a.json: pathlib.Path(a.json).write_text(json.dumps(out, indent=1))


main()
