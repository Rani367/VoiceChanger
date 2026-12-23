"""Export every graph as one self-contained file (f32, opset 17, dynamic time axis); pack.py then builds models/onnx/chatterbox.
usage: export.py WORKDIR [name ...]"""
import pathlib, sys, warnings; warnings.filterwarnings("ignore")
import onnx, onnxruntime as ort, torch
import net, weights

OUT = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else sys.exit(__doc__)


def specs():
    std, mf = weights.state("std"), weights.state("mf")
    tok = torch.randint(0, 6561, (1, 60)); xv = torch.randn(1, 192)
    x = torch.randn(2, 80, 120); x1 = x[:1]
    def speaker():
        net_ = weights.official("std").speaker_encoder
        return net.Speaker(std, net_)
    b, tm = {0: "batch"}, {0: "batch", 2: "frames"}
    return dict(
        tokenizer=(lambda: net.Tokenizer(std), (torch.randn(1, 32000), torch.tensor([-10.0])), ["wav16", "peak"], ["tokens", "top"], dict(wav16={1: "samples"}, tokens={1: "tokens"})),
        prompt_mel=(net.PromptMel, (torch.randn(1, 48000),), ["wav24"], ["mel"], dict(wav24={1: "samples"}, mel={2: "frames"})),
        speaker=(speaker, (torch.randn(1, 40000),), ["wav16"], ["xvector"], dict(wav16={1: "samples"})),
        **{f"encoder_{k}": ((lambda sd=sd: net.FlowEncoder(sd)), (tok, xv), ["tokens", "xvector"], ["mu", "spk"], dict(tokens={1: "tokens"}, mu={2: "frames"}))
           for k, sd in (("std", std), ("mf", mf))},
        estimator_std=(lambda: net.Estimator(std, False), (x, x, x[:, :, 0], x, torch.tensor([.3, .3])), ["x", "mu", "spk", "cond", "t"], ["v"],
                       dict(x=tm, mu=tm, spk=b, cond=tm, t=b, v=tm)),
        estimator_mf=(lambda: net.Estimator(mf, True), (x1, x1, x1[:, :, 0], x1, torch.tensor([.0]), torch.tensor([.5])), ["x", "mu", "spk", "cond", "t", "r"], ["v"],
                      {k: {2: "frames"} for k in ("x", "mu", "cond", "v")}),
        prompt_mf=(lambda: net.Prompt(net.Estimator(mf, True)), (x1, x1, x1[:, :, 0], x1, torch.tensor([.0]), torch.tensor([.5])),
                   ["x", "mu", "spk", "cond", "t", "r"], ["v", "keys", "values", "conv"], {**{k: {2: "prompt"} for k in ("x", "mu", "cond", "v", "keys")}, "values": {3: "prompt"}}),
        cached_mf=(lambda: net.Cached(net.Estimator(mf, True)), (x1, x1, x1[:, :, 0], x1, torch.tensor([.0]), torch.tensor([.5]), torch.randn(56, 8, 60, 64), torch.randn(56, 8, 64, 60), torch.randn(1, 8256, 2)),
                   ["x", "mu", "spk", "cond", "t", "r", "keys", "values", "conv"], ["v"], {**{k: {2: "frames"} for k in ("x", "mu", "cond", "v")}, "keys": {2: "prompt"}, "values": {3: "prompt"}}),
        vocoder=(lambda: net.Hift(std), (x1,), ["mel"], ["wav"], dict(mel={2: "frames"}, wav={1: "samples"})),
    )


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for name, (make, args, i, o, dyn) in specs().items():
        if sys.argv[2:] and name not in sys.argv[2:]: continue
        p = OUT / f"{name}.onnx"
        with torch.inference_mode():
            torch.onnx.export(make().eval(), args, str(p), input_names=i, output_names=o, dynamic_axes=dyn, opset_version=17, dynamo=False)
        m = onnx.load(str(p)); onnx.checker.check_model(m)
        ops = sorted({n.op_type for n in m.graph.node})
        print(f"{name}: {p.stat().st_size / 1e6:.1f} MB, {len(m.graph.node)} nodes, {' '.join(ops)}", flush=True)
        s = ort.InferenceSession(str(p), providers=["CPUExecutionProvider"])
        print("   in ", [(a.name, a.type, a.shape) for a in s.get_inputs()]); print("   out", [(a.name, a.type, a.shape) for a in s.get_outputs()], flush=True)


if __name__ == "__main__": main()
