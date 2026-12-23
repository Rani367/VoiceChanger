"""Print what Whisper hears. usage: words.py FILE..."""
import pathlib, sys, fair
src = (fair.ML / "score.py").read_text(); ns = {"__name__": "score", "__file__": str(fair.ML / "score.py")}; exec(src.rstrip()[:-len("main()")], ns)
f = [pathlib.Path(p) for p in sys.argv[1:]]
for p, w in zip(f, ns["transcribe"](f)): print(f"{p.parent.name[:22]:22} {p.stem[:26]:26} {' '.join(w)}")
