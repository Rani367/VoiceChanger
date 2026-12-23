"""Which part of a network does a graphics card refuse? DirectML says "The parameter is incorrect" about a whole graph and names no node.
This cuts the graph into pieces and lets `which_parts_the_device_accepts` in crates/vc-voice/tests/graphics.rs open them:

  1. the whole graph
  2. every kind of node by itself, with the sizes that it has there, and how near its numbers are to the processor's
  3. the shortest end that is refused, and of that the shortest beginning: the fault lies there. In this order, because a cut makes
     a node an output, and some chains are refused only as outputs
  4. whole graphs that are accepted run, and are compared with the processor

usage: cuts.py MODELS FOLDER/NAME.onnx FREE_SIZE [OTHER.onnx ...] -- COMMAND ...
MODELS is what VC_MODELS names. FREE_SIZE takes the place of every open dimension. The others lie beside NAME, for example other
ways to write the same, and are only opened and run as a whole. COMMAND starts the test, for example: cargo test -p vc-voice --test graphics -- --nocapture --ignored which_parts"""
import hashlib, json, os, pathlib, re, subprocess, sys, time
import numpy as np, onnx
from onnx import helper, numpy_helper, shape_inference
TOGETHER = 12  # cuts per start of the test


class Cutter:
    def __init__(s, path, free):
        s.m = onnx.load(str(path), load_external_data=False); g = s.m.graph; s.out, s.name, s.count = path.parent, path.stem, 0
        for d in [d for i in g.input for d in i.type.tensor_type.shape.dim if d.dim_param]: d.dim_value = free
        del g.value_info[:]; [o.type.tensor_type.ClearField("shape") for o in g.output]
        known = shape_inference.infer_shapes(s.m, data_prop=True).graph; s.type = {v.name: v for v in [*known.value_info, *known.input, *known.output]}
        s.numbers = {t.name: t for t in g.initializer}; s.fixed, s.live = {}, []  # fixed: nodes that need no input, and go along with those that use them
        for n in g.node:
            if n.op_type == "Shape": s.numbers[n.output[0]] = numpy_helper.from_array(np.array(s.size(n.input[0]), np.int64), n.output[0])
            elif all(not i or i in s.numbers or i in s.fixed for i in n.input): s.fixed[n.output[0]] = n
            else: s.live.append(n)

    def size(s, name): return list(s.numbers[name].dims) if name in s.numbers else [d.dim_value for d in s.type[name].type.tensor_type.shape.dim] if name else None
    def kind(s, n): return str((n.op_type, [s.size(i) for i in [*n.input, *n.output]], sorted(str(a) for a in n.attribute)))
    def tell(s, k): n = s.live[k]; return f"{k:5} {n.op_type:14} {[s.size(i) for i in n.input]} -> {s.size(n.output[0])}  {n.output[0]}"

    def cut(s, first, last, run=False):
        """of the live nodes first..last those that the last one needs -> an entry in the test's list"""
        need, chosen, nodes, numbers, inputs = set(s.live[last].output), [], {}, {}, []
        for n in reversed(s.live[first:last + 1]):
            if need & set(n.output): chosen.insert(0, n); need |= set(n.input)
        made = {o for n in chosen for o in n.output}
        def bring(i):
            if i in s.numbers: numbers[i] = s.numbers[i]
            elif i in s.fixed and i not in nodes: [bring(k) for k in s.fixed[i].input]; nodes[i] = s.fixed[i]
            elif i and i not in s.fixed and i not in made and i not in inputs: inputs.append(i)
        for n in chosen: [bring(i) for i in n.input]; nodes[n.output[0]] = n
        end = s.live[last].output[0]; g = helper.make_graph(list(nodes.values()), "cut", [s.type[i] for i in inputs], [s.type[end]], list(numbers.values()))
        s.count += 1; p = s.out / f"cut-{s.name}-{s.count:03}.onnx"; raw = helper.make_model(g, opset_imports=s.m.opset_import, ir_version=s.m.ir_version).SerializeToString(); p.write_bytes(raw)
        spec = dict(file=p.name, bytes=len(raw), sha256=hashlib.sha256(raw).hexdigest(), device="gpu", threads=1, inputs=inputs, outputs=[end], free=[])
        return spec, [s.size(i) for i in inputs], [s.size(end)], run


def first_refused(places, make, ask):
    """places from accepted to refused -> the first refused one, if a longer cut never helps"""
    lo, hi = 0, len(places)
    while lo < hi:
        some = list(range(lo, hi, max(1, (hi - lo) // TOGETHER))); bad = next((k for k, a in enumerate(ask([make(places[i]) for i in some])) if not a.startswith("ok")), None)
        if bad is None: lo = some[-1] + 1
        else: hi = some[bad]; lo = some[bad - 1] + 1 if bad else hi
    return places[lo] if lo < len(places) else None


def main():
    at = sys.argv.index("--"); (models, name, free, *others), command = sys.argv[1:at], sys.argv[at + 1:]; models = pathlib.Path(models).resolve(); path = models / name; out = path.parent  # beside the weights
    begin = time.time(); say = lambda *a: print(f"[{time.time() - begin:4.0f} s]", *a, flush=True)

    def ask(cuts):
        """what the test says about each"""
        (out / "cuts.json").write_text(json.dumps(cuts)); r = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", errors="replace", env=dict(os.environ, VC_MODELS=str(models), VC_CUTS=str(out / "cuts.json")))
        said = dict(re.findall(r"CUT (\S+) (.*)", r.stdout)); names = [c[0]["file"] for c in cuts]
        if set(names) - set(said): print(f"no answer about {sorted(set(names) - set(said))}; the test ended with {r.returncode}\n{r.stdout[-1500:]}\n{r.stderr[-3000:]}", flush=True)
        return [said.get(n, "no answer") for n in names]

    s = Cutter(path, int(free)); last = len(s.live) - 1; whole = lambda c, run=False: ask([c.cut(0, len(c.live) - 1, run)])[0]; accepted = []
    for c in [s, *(Cutter(out / o, int(free)) for o in others)]:
        a = whole(c); say(f"{c.name}, {len(c.live)} nodes: {a}")
        if a.startswith("ok"): accepted.append(c)
    kinds = list({s.kind(n): k for k, n in enumerate(s.live)}.values()); answers = ask([s.cut(k, k, True) for k in kinds]); say(f"{sum(a.startswith('ok') for a in answers)} of {len(kinds)} kinds of nodes are accepted")
    for k, a in zip(kinds, answers): print(f"  {a:10} {s.tell(k)}")
    if s in accepted: say("nothing to look for")
    else:
        start = first_refused(range(last, -1, -1), lambda k: s.cut(k, last), ask); end = first_refused(range(start, last + 1), lambda k: s.cut(start, k), ask)
        say(f"the fault lies in these {end - start + 1} nodes:", *(f"\n  {s.tell(k)}" for k in [*range(start, end + 1)][-60:]))
    for c in accepted: say(f"{c.name}, run: {whole(c, True)}")


if __name__ == "__main__": main()
