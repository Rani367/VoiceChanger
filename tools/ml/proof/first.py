"""The first run with the real engine: from the last word of the line that is read to the voices.

usage: first.py LINE.wav OUT [seconds before the line is asked for]

Every run has an empty data folder. Set VC_CACHE to an empty folder as well for a computer that has not been measured.
"""
import json, os, pathlib, subprocess, sys
import numpy as np, soundfile as sf

ROOT = pathlib.Path(__file__).resolve().parents[3]
line, out, wait = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2]), float(sys.argv[3]) if len(sys.argv) > 3 else 6
out.mkdir(parents=True, exist_ok=True)
(out / "script.txt").write_text(f"{wait} read {line}\n{wait + 45} end\n")
r = subprocess.run([os.environ.get("PROVE", str(ROOT / "target/release/examples/prove")), str(out / "script.txt"), str(out)], check=True, capture_output=True, text=True)
log = [l for l in map(json.loads, open(out / "log.jsonl")) if "misses" in l]
x, rate = sf.read(line)
loud = np.abs(x) > 0.02 * np.abs(x).max()
# prove starts to speak half a second after the command.
spoken = wait + 0.5 + np.nonzero(loud)[0][-1] / rate
done = [next((l["t"] for l in log if l["versions"] >= n), float("nan")) for n in range(1, 7)]
shown = next(l["t"] for l in log if l["t"] > wait + 1 and not l["reading"])
print(f"{line.stem}: the app noticed the end {shown - spoken:.2f} s after the last word; voices after it: " + " ".join(f"{d - shown:.2f}" for d in done)
      + f"; the first {done[0] - spoken:.2f} s after the last word, all {done[5] - spoken:.2f} s; measuring meanwhile {any(l['measuring'] for l in log if shown < l['t'] < done[5])};"
      + f" memory at most {max(l['mb'] for l in log)} MB, load average {np.mean([l['average'] for l in log]):.1f}")
