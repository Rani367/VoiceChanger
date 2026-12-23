"""Scores of the whole app, from the microphone to the headphones, in real time.

usage: scores.py run  FOLDER QUALITY SOURCE...   writes the scripts and plays them one after the other (70 s each)
       scores.py cut  FOLDER                     cuts the results into SOURCE__TARGET.wav for ../score.py
       scores.py diff A.json B.json [...]        compares score files with the first one, file by file

Every recording is said once for each voice. Its last 4 seconds come first, as in the other sets of docs/engines/README.md:
an engine that has just started does not know the speaker.
"""
import json, os, pathlib, subprocess, sys
import numpy as np, soundfile as sf

ROOT = pathlib.Path(__file__).resolve().parents[3]
VOICES = {"Granite": "p227", "Tundra": "p237", "Mulberry": "p265", "Prairie": "p276", "Solstice": "p307", "Tempo": "p311"}
RATE, FIRST, SLOT = 48000, 5.0, 11.0
PROVE = os.environ.get("PROVE", str(ROOT / "target/release/examples/prove"))


def order(i):
    names = list(VOICES)
    return names[i % 6:] + names[:i % 6]


def run(folder, quality, sources):
    for i, s in enumerate(sources):
        out = pathlib.Path(folder) / f"{s}.run"
        out.mkdir(parents=True, exist_ok=True)
        wav, names = ROOT / f"testdata/sources/{s}.wav", order(i)
        lines = [f"quality {quality}", f"voice {names[0]}", "start", f"0 say {wav} 6"]
        for k, v in enumerate(names):
            at = FIRST + SLOT * k
            if k: lines.append(f"{at - 0.8} voice {v}")
            lines.append(f"{at} say {wav}")
        (out / "script.txt").write_text("\n".join(lines + [f"{FIRST + SLOT * 6} end"]) + "\n")
        (out / "order.json").write_text(json.dumps(names))
        print(s, subprocess.run([PROVE, str(out / "script.txt"), str(out)], check=True, capture_output=True, text=True).stdout.splitlines()[-1], flush=True)


def envelope(x):
    n = len(x) // 240
    return np.sqrt(np.mean(x[: n * 240].reshape(n, 240) ** 2, 1))


def lag(a, b):
    """How much later b is than a, in samples: 5 ms steps of the loudness, up to 1 s."""
    a, b = envelope(a), envelope(b)
    a, b = np.log(a + 1e-3), np.log(b + 1e-3)
    score = [np.corrcoef(a[: len(b) - k], b[k:][: len(a)][: len(a[: len(b) - k])])[0, 1] for k in range(200)]
    return int(np.argmax(score)) * 240


def cut(folder):
    lags, folder, dice = [], pathlib.Path(folder), np.random.default_rng(1)
    for r in sorted(folder.glob("*.run")):
        x, y = sf.read(r / "in.wav", dtype="float32")[0], sf.read(r / "out.wav", dtype="float32")[0]
        log = [json.loads(l) for l in open(r / "log.jsonl")]
        states = [l for l in log if "misses" in l]
        if not states: continue  # still running
        late = lag(x, y)
        lags.append(late / 48)
        for k, v in enumerate(json.loads((r / "order.json").read_text())):
            at = int((FIRST + SLOT * k) * RATE)
            z = y[at + late:][: 10 * RATE]
            # The app is digitally silent in pauses, and the speaker score takes that for a trait of the voice: a noise of one step, as in the other sets.
            z = z + (dice.random(len(z)) - dice.random(len(z))) / 32768
            sf.write(folder / f"{r.stem}__{VOICES[v]}.wav", z, RATE, subtype="PCM_16")
        print(f"{r.stem:32} delay heard {late / 48:4.0f} ms, told {states[-1]['delay']} ms, {states[-1]['misses'] - states[0]['misses']} blocks missed, step {states[-1]['step']}, "
              f"load {np.mean([s['load'] for s in states]):3.0f} %, load average {np.mean([s['average'] for s in states]):.1f}, voices {sorted({s['voice'] for s in states})}")
    print(f"delay heard: {np.mean(lags):.0f} ms")


def diff(files):
    sets = [{(r["source"], r["target"]): r for r in json.load(open(f))} for f in files]
    keys = ["mos", "ovrl", "tgt", "src", "wer", "f0r"]
    print(f"{'':40}" + "".join(f"{k:>16}" for k in keys) + "   lowest mos")
    for f, s in zip(files, sets):
        both = sorted(set(s) & set(sets[0]))
        line = f"{f[-32:]:34}{len(both):4}  "
        for k in keys:
            # Andrea and Erick have no transcript, so every word there would count as wrong.
            rows = [b for b in both if k != "wer" or b[0] not in ("Andrea", "Erick")]
            a, d = np.array([s[b][k] for b in rows]), np.array([s[b][k] - sets[0][b][k] for b in rows])
            line += f"{np.nanmean(a):6.2f}({np.nanmean(d):+.2f}±{np.nanstd(d) / np.sqrt(max(1, len(d))):.2f})"[:17].rjust(17)
        print(line + f"  {min(s[b]['mos'] for b in both):.2f}")


{"run": lambda a: run(a[0], a[1], a[2:]), "cut": lambda a: cut(a[0]), "diff": diff}[sys.argv[1]](sys.argv[2:])
