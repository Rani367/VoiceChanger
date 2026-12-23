"""Run score.py on folders, two at a time: rescore.py JSON_DIR FOLDER... Fails loudly if any result is missing."""
import pathlib, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
ML = pathlib.Path(__file__).resolve().parents[1]; out = pathlib.Path(sys.argv[1]); out.mkdir(parents=True, exist_ok=True)
def one(d):
    r = subprocess.run([sys.executable, str(ML / "score.py"), d, "--json", str(out / (pathlib.Path(d).name + ".json"))], capture_output=True, text=True)
    (out / (pathlib.Path(d).name + ".txt")).write_text(r.stdout + r.stderr[-2000:]); return d, r.returncode, r.stdout.strip().splitlines()[-1:] 
with ThreadPoolExecutor(2) as ex: rs = list(ex.map(one, sys.argv[2:]))
for r in rs: print(*r)
sys.exit(any(r[1] for r in rs))
