"""Twenty minutes of speaking live, with everything that people do meanwhile.

usage: soak.py run OUT [minutes]    writes the script, plays it, and starts BURN (a program that keeps N threads busy) for its part
       soak.py read OUT             misses, gaps, delay, memory, and whether the speaker's own voice came through
"""
import json, os, pathlib, random, subprocess, sys, threading, time
import numpy as np, soundfile as sf
from scipy.signal import correlate

ROOT = pathlib.Path(__file__).resolve().parents[3]
VOICES = ["Serenade", "Anchor", "Oxbow", "Galleon", "Lullaby", "Solstice", "Tundra", "Granite", "Prairie"]
SPEECH = ["Antoni", "english_with_german_accent", "Andrea", "Darius", "Butter", "Blake"]
SLOT = 11.0


def plan(minutes):
    """The parts of the time: alone, beside conversions, alone, beside a busy computer, alone."""
    q = minutes * 60 / 20
    return {"alone": (0, 4 * q), "conversions": (4 * q, 9 * q), "alone again": (9 * q, 11 * q), "busy": (11 * q, 16 * q), "alone at the end": (16 * q, 20 * q)}


def script(minutes):
    dice, lines, end = random.Random(4), [], minutes * 60
    for i in range(int(end / SLOT)):
        t = i * SLOT
        lines.append((t, f"say {ROOT}/testdata/sources/{SPEECH[i % 6]}.wav"))
        # In the middle of a sentence, like everything here.
        lines.append((t + dice.uniform(1, 9), f"voice {VOICES[i % 9]}"))
        if i % 3 == 1:
            a = t + dice.uniform(2, 6); lines += [(a, "mute on"), (a + 2, "mute off")]
        if i % 5 == 2:
            a = t + dice.uniform(1, 6); lines += [(a, "me on"), (a + 3, "me off")]
        if i % 4 == 3:
            lines += [(t + 3, f"character {['robot', 'radio', 'ghost', 'giant'][i // 4 % 4]} 0.6"), (t + SLOT + 4, "character off")]
        if i % 7 == 5:
            lines += [(t + 2, "pitch 3"), (t + 8, "pitch 0")]
    a, b = plan(minutes)["conversions"]
    # More than fit into the time are not started: each takes a few seconds.
    lines += [(a + 15 * k, f"convert {ROOT}/testdata/sources/{SPEECH[k % 6]}.wav") for k in range(int((b - a) / 15))]
    return "\n".join(["quality best", "voice Serenade", "others", "start"] + [f"{t:.2f} {c}" for t, c in sorted(lines)] + [f"{end} end"]) + "\n"


def run(out, minutes):
    out.mkdir(parents=True, exist_ok=True)
    (out / "script.txt").write_text(script(minutes))
    a, b = plan(minutes)["busy"]
    def busy():
        while not (out / "log.jsonl").exists(): time.sleep(0.1)
        time.sleep(a)
        p = subprocess.Popen([os.environ["BURN"], "8"]); time.sleep(b - a); p.terminate()
    (out / "log.jsonl").unlink(missing_ok=True)
    if os.environ.get("BURN"): threading.Thread(target=busy, daemon=True).start()
    subprocess.run([os.environ["PROVE"], str(out / "script.txt"), str(out)], check=True)


def read(out, minutes):
    x, y = (sf.read(out / f, dtype="float32")[0] for f in ("in.wav", "out.wav"))
    log = [json.loads(l) for l in open(out / "log.jsonl")]
    did, states = [l for l in log if "did" in l], [l for l in log if "misses" in l]
    n = min(len(x), len(y)) // 480
    level = lambda v: 20 * np.log10(np.sqrt(np.mean(v[: n * 480].reshape(n, 480) ** 2, 1)) + 1e-9)
    loud, heard = level(x) > -32, level(y)
    during = lambda name: [(a["t"], next((b["t"] for b in did if b["t"] > a["t"] and b["did"] == f"{name} off"), 1e9)) for a in did if a["did"] == f"{name} on"]
    # Delay of every 11 s, from the loudness.
    lags = {}
    for k in range(int(n / 1100)):
        a, b = level(x)[k * 1100: (k + 1) * 1100], heard[k * 1100: (k + 1) * 1100]
        a, b = np.maximum(a, -60), np.maximum(b, -60)
        lags[k] = max(range(10, 90), key=lambda s: np.corrcoef(a[: 1100 - s], b[s:])[0, 1])
    lag = lambda i: lags[min(i // 1100, len(lags) - 1)]
    quiet = np.zeros(n, bool)
    for a, b in during("mute"): quiet[max(0, int(100 * a) - 5): int(100 * b) + 25] = True
    # Silence where the speaker was loud for 70 ms around the moment.
    gap = [i for i in range(100, n) if not quiet[i] and heard[i] < -65 and loud[max(0, i - lag(i) - 3): i - lag(i) + 4].all()]
    gaps = np.split(gap, np.nonzero(np.diff(gap) > 1)[0] + 1) if gap else []
    muted = max((np.abs(y[int((a + 0.1) * 48000): int((b - 0.05) * 48000)]).max() for a, b in during("mute") if b < 1e9), default=0)
    me = during("me")
    def alike(i):
        """How much of the microphone is in the output: the correlation of half a second, at the best delay."""
        a, b = x[i: i + 24000], y[i: i + 24000 + 48000]
        if np.sqrt(np.mean(a**2)) < 0.02 or len(b) < 72000: return None
        c = correlate(b, a, "valid", "fft"); k = int(np.argmax(np.abs(c)))
        return abs(c[k]) / (np.linalg.norm(a) * np.linalg.norm(b[k: k + 24000]) + 1e-9)
    own, other = [], []
    for i in range(0, len(x) - 96000, 96000):
        t = i / 48000
        v = alike(i)
        if v is None or any(a - 1.7 < t < b + 1.7 and not (a + 0.1 < t < b - 1.2) for a, b in me): continue
        (own if any(a + 0.1 < t < b - 1.2 for a, b in me) else other).append(v)
    for name, (a, b) in plan(minutes).items():
        s = [l for l in states if a <= l["t"] < b]
        g = [v for v in gaps if a <= v[0] / 100 < b]
        spoken = loud[int(100 * a): int(100 * b)].sum() / 100
        cpu = (s[-1]["cpu"] - s[0]["cpu"]) / (s[-1]["t"] - s[0]["t"])
        print(f"{name:17} {(b - a) / 60:4.1f} min: {s[-1]['misses'] - s[0]['misses']:4} blocks missed, {len(g):3} gaps, {sum(map(len, g)) * 10:5} ms of {spoken:.0f} s spoken, longest {max(map(len, g), default=0) * 10} ms; "
              f"delay {min(lags[k] for k in lags if a <= 11 * k < b) * 10} to {max(lags[k] for k in lags if a <= 11 * k < b) * 10} ms, told {sorted({l['delay'] for l in s})[0]} to {sorted({l['delay'] for l in s})[-1]}, "
              f"steps {sorted({l['step'] for l in s})}, engine {np.mean([l['load'] for l in s]):.0f} %, processor {100 * cpu:.0f} % of a core, "
              f"memory {s[0]['mb']} to {s[-1]['mb']} MB (most {max(l['mb'] for l in s)}), load average {np.mean([l['average'] for l in s]):.1f}, files done {s[-1]['files'] - s[0]['files']}")
    count = lambda w: sum(d["did"].startswith(w) for d in did)
    print(f"{count('voice')} changes of voice, {count('mute on')} times muted (loudest sample {muted:.6f}), {count('me on')} times as me, {count('character') // 2} characters, {states[-1]['files']} files of {states[-1]['of']}")
    print(f"the speaker's own voice in the output: {np.median(own):.2f} while speaking as me (lowest {min(own):.2f}, {len(own)} places), otherwise {np.median(other):.2f} (highest {max(other):.2f}, {len(other)} places)")
    print("notices:", sorted({n for l in states for n in l["notices"]}))


out, minutes = pathlib.Path(sys.argv[2]), float(sys.argv[3]) if len(sys.argv) > 3 else 20
{"run": run, "read": read}[sys.argv[1]](out, minutes)
