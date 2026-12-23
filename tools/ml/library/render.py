"""Speech in blended voices:  python render.py OUTDIR RECIPES.json [SOURCE,SOURCE...]
RECIPES.json: [{"id": "...", "parts": [["p254", 1], ["p326", 1]], "f0": 70}, ...]  weights are normalised, f0 is the median pitch in Hz.
Files are SOURCE__FIRSTPART__ID.wav, which score.py reads (its `tgt` column then means similarity to the first part only)."""
import json, pathlib, sys
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1] / "rvc"))
from offline import *


def vector(table, ids, parts):
    total = sum(w for _, w in parts)
    return sum(table[ids[p]] * (w / total) for p, w in parts)


if __name__ == "__main__":
    out, recipes = pathlib.Path(sys.argv[1]), json.loads(pathlib.Path(sys.argv[2]).read_text()); out.mkdir(parents=True, exist_ok=True)
    sources = sys.argv[3].split(",") if len(sys.argv) > 3 else SOURCES
    eng, ids = Offline(48), speaker_ids()
    for s in sources:
        x = load16(ROOT / f"testdata/sources/{s}.wav"); phone, f0 = eng.analyse(x); mine = median_f0(f0[100:-100])
        for r in recipes:
            y = eng.render(phone, f0, vector(eng.emb, ids, r["parts"]), r["f0"] / mine, len(x) * 3, "zero", 0.5)
            sf.write(out / f"{s}__{r['parts'][0][0]}__{r['id']}.wav", y, 48000, subtype="PCM_16")
    print(len(sources) * len(recipes), "files ->", out)
