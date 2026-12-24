"""Writes crates/vc-voice/data/voices.json and the table at the end of docs/voices.md:  python build.py

measured.json (from collect.py)   pitch, traits, scores, speakers
words.tsv (written by hand)       id, shelf, name, tagline, about. A voice on the shelf "Hidden" stays out of the library
`cargo test -p vc-voice library` checks the result against every rule in docs/voices.md.
"""
import json, pathlib
HERE = pathlib.Path(__file__).resolve().parent; OUT = HERE.parents[2] / "crates/vc-voice/data/voices.json"
ACCENT = {None: "Unknown", "NorthernIrish": "Northern Irish", "SouthAfrican": "South African", "NewZealand": "New Zealand"}
CORPUS = "Junichi Yamagishi, Christophe Veaux, Kirsten MacDonald: CSTR VCTK Corpus (version 0.92), University of Edinburgh, 2019, https://doi.org/10.7488/ds/2645."
MODEL = "Changes: the recordings trained the RVC v2 voice model of the RVC-Project, which makes new speech and contains no recording."
OPEN = "What they agreed to in detail is not published, and nobody has asked them about this app. The corpus page asks everyone not to find out who its speakers are."

# The voices that are offered first, in this order. best.json has the scores behind the choice, docs/voices.md the reasons.
BEST = {"Woman": "vctk-p233", "Man": "vctk-p274", "Soft woman": "vctk-p269", "Deep man": "vctk-p254", "Bright woman": "vctk-p307", "Husky woman": "vctk-p283"}

words = [l.split("\t") for l in (HERE / "words.tsv").read_text().splitlines()[1:]]; seen = {v["id"]: v for v in json.loads((HERE / "measured.json").read_text())}
assert {w[0] for w in words} == set(seen), {w[0] for w in words} ^ set(seen)
rows = []
for i, shelf, name, tagline, about in words:
    if shelf == "Hidden": continue
    v = seen[i]
    rows.append(dict(id=i, name=name, tagline=tagline, about=about, presents=v["presents"], accent=ACCENT.get(v["accent"], v["accent"]) if len(v["parts"]) == 1 else "Mixed", shelf=shelf, pitch=v["pitch"],
                     **{k: v["traits"][k] for k in ("breath", "grit", "brightness", "energy")}, parts=[dict(row=r, speaker=s, share=w) for r, s, w in v["parts"]]))
rows.sort(key=lambda r: r["pitch"][1]); line = lambda x: json.dumps(x, ensure_ascii=False, separators=(",", ":"))
head = dict(provenance=dict(source="VCTK Corpus 0.92, speaker {speakers}", license="CC BY 4.0", attribution=f"{CORPUS} {MODEL}", consent=f"This speaker read sentences aloud for a public speech research corpus. {OPEN}"),
            blend=dict(source="Blend of speakers {speakers} from VCTK Corpus 0.92", license="CC BY 4.0", attribution=f"{CORPUS} {MODEL} This voice averages several speakers.", consent=f"Nobody has exactly this voice. The speakers behind it read sentences aloud for a public speech research corpus. {OPEN}"))
OUT.parent.mkdir(exist_ok=True)
head["best"] = [dict(label=k, voice=v) for k, v in BEST.items()]
OUT.write_text("{\n" + "".join(f"{line(k)}:{line(v)},\n" for k, v in head.items()) + '"voices":[\n' + ",\n".join(map(line, rows)) + "\n]\n}\n")
print(len(rows), "voices,", OUT.stat().st_size, "bytes ->", OUT)

page = HERE.parents[2] / "docs/voices.md"; text = page.read_text().split("<!-- table -->")[0]; label = {v: f" **({k})**" for k, v in BEST.items()}
table = ["| Voice | Tagline | Hz | Comes across as | Accent of the speaker | Breath | Grit | Bright | mos | ovrl | wer | Source |", "|---|---|---|---|---|---|---|---|---|---|---|---|"]
for r in rows:
    q = seen[r["id"]]["scores"]
    table.append(f"| {r['name']}{label.get(r['id'], ' (featured)' if r['shelf'] == 'Featured' else '')} | {r['tagline']} | {r['pitch'][1]:.0f} | {r['presents'].lower()} | {r['accent']} | " + " | ".join(f"{r[k]:.1f}" for k in ("breath", "grit", "brightness"))
                 + f" | {q['mos']:.2f} | {q['ovrl']:.2f} | {q['wer']:.0f} | {' + '.join(p['speaker'] for p in r['parts'])} |")
page.write_text(text + "<!-- table -->\n\n" + "\n".join(table) + "\n")
