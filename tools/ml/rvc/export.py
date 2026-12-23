"""Write models/onnx/rvc/{front,content,rmvpe,latent48,decoder48}.onnx (opset 17, f32) + the speaker tables, and check them against
the reference networks in rvcnet.py (themselves checked against the official code by parity.py).  usage: python export.py [cv rm 48 40]"""
import pathlib, sys, warnings
import numpy as np, onnx, onnxruntime as ort, torch
sys.path.insert(0, str(pathlib.Path(__file__).parent))
import rvcnet, fastnet, dsp
from offline import ROOT, load16
OUT = ROOT / "models/onnx/rvc"; warnings.filterwarnings("ignore"); torch.set_num_threads(3)


def export(name, net, args, inputs, outputs, dyn):
    torch.onnx.export(net, args, str(OUT / f"{name}.onnx"), dynamo=False, opset_version=17, input_names=inputs, output_names=outputs, dynamic_axes=dyn)
    m = onnx.load(OUT / f"{name}.onnx"); onnx.checker.check_model(m); assert not [i for i in m.graph.initializer if i.data_type == onnx.TensorProto.DOUBLE]


def check(name, ref, cases):
    """ref(*args) gives the reference outputs as a tuple"""
    o = ort.SessionOptions(); o.intra_op_num_threads = 3
    se = ort.InferenceSession(str(OUT / f"{name}.onnx"), o, providers=["CPUExecutionProvider"]); worst, peak = [], []
    for args in cases:
        with torch.no_grad(): A = [a.numpy() for a in ref(*args)]
        B = se.run(None, {i.name: v.numpy() for i, v in zip(se.get_inputs(), args)})
        assert [a.shape for a in A] == [b.shape for b in B], ([a.shape for a in A], [b.shape for b in B])
        worst.append([np.abs(a - b).max() for a, b in zip(A, B)]); peak.append([np.abs(a).max() for a in A])
    print(f"{name:12} {(OUT / (name + '.onnx')).stat().st_size / 1e6:7.1f} MB   max |onnx - reference| {np.max(worst):.2e}   peak {np.max(peak):.3f}", flush=True)


def main():
    x = load16(ROOT / "testdata/sources/Andrea.wav"); T = torch.from_numpy; rng = np.random.default_rng(1); which = sys.argv[1:] or ["cv", "rm", "48"]
    randn = lambda *s: T(rng.standard_normal(s).astype(np.float32)); i64 = lambda v: torch.tensor(v)
    if "cv" in which:
        cv = rvcnet.contentvec(); a = lambda w, o=8000: T(x[o:o + 160 * w + 80].copy())[None]; z = torch.zeros(1, 2, 512); f1 = lambda v: torch.tensor(v, dtype=torch.float32)

        def front_ref(audio, acc, count):  # the published layers, normalised over exactly the frames that Front sees
            c = cv.feature_extractor["conv_layers"]; y = c[0]["conv"](torch.nn.functional.pad(audio, (0, 640))[:, None]); q = y[:, :, :-143]; n = c[0]["layer_norm"]
            h = (y - q.mean(2, True)) / torch.sqrt(q.var(2, unbiased=False, keepdim=True) + n.eps) * n.weight[:, None] + n.bias[:, None]
            for l in c[1:]: h = l["conv"](torch.nn.functional.gelu(h))
            return torch.nn.functional.gelu(h).transpose(1, 2), torch.stack((q.sum(2), (q * q).sum(2)), 1)
        export("front", fastnet.Front(cv), (a(8), z, f1(0.0)), ["audio", "acc", "count"], ["feats", "acc_out"], {"audio": {1: "samples"}, "feats": {1: "frames"}})
        check("front", front_ref, [(a(100), z, f1(0.0)), (a(8, 30000), z, f1(0.0)), (a(4, 60000), z, f1(0.0))])
        clips = [load16(p) for p in sorted((ROOT / "models/voices/vctk").glob("*.wav"))[::5]]; n = 0; acc = torch.zeros(1, 2, 512)  # average speech at -23 dBFS
        for y in clips: y = y[:len(y) // 320 * 320 - 240] * 10 ** (-23 / 20) / np.sqrt(np.mean(y ** 2)); acc += front_ref(T(y)[None], z, None)[1]; n += (len(y) + 640 - 10) // 5 + 1 - 143
        np.save(OUT / "front_prior.npy", (acc / n).numpy())
        feats = lambda w, o=8000: front_ref(a(w, o), z, None)[0]

        def content_ref(f):
            e = cv.encoder; h = cv.feature_projection["projection"](cv.feature_projection["layer_norm"](f))
            h = e["layer_norm"](h + torch.nn.functional.gelu(e["pos_conv_embed"]["conv"](h.transpose(1, 2))[:, :, :-1]).transpose(1, 2))
            for l in e["layers"]: h = l(h)
            return (h,)
        export("content", fastnet.Content(cv), (feats(100),), ["feats"], ["phone"], {"feats": {1: "frames"}, "phone": {1: "frames"}})
        check("content", content_ref, [(feats(100),), (feats(60, 50000),), (feats(200),), (feats(300),)])
    if "rm" in which:
        rm = rvcnet.rmvpe(); mel = lambda n, o=8000: (T(dsp.pad32(dsp.log_mel(x[o:o + 160 * n + 864]))),)
        cases = [mel(32), mel(64), mel(256)]; y = {c[0].shape: rm(*c) for c in cases}
        export("rmvpe", fastnet.FastRMVPE(rm), mel(32), ["mel"], ["salience"], {"mel": {2: "frames"}, "salience": {1: "frames"}}); check("rmvpe", lambda q: (y[q.shape],), cases)
    for khz in (48, 40):
        if str(khz) not in which: continue
        net, emb = rvcnet.synth(khz); upp = khz * 10; np.save(OUT / f"speakers{khz}.npy", emb.numpy().astype("<f4"))
        la = lambda t, h, sid: (randn(1, t, 768) * 0.3, T(rng.integers(1, 200, (1, t))), emb[sid][None, :, None], randn(1, 192, t - h) * 0.66666, i64(h))
        export(f"latent{khz}", fastnet.Latent(net), la(100, 60, 5), ["phone", "pitch", "g", "noise", "flow_head"], ["z"],
               {"phone": {1: "frames"}, "pitch": {1: "frames"}, "noise": {2: "flow_frames"}, "z": {1: "new_frames"}})
        check(f"latent{khz}", lambda *q: (net.latent(*q)[:, :, 24:].transpose(1, 2),), [la(100, 60, 5), la(60, 20, 30), la(250, 200, 108), la(40, 0, 77)])
        dec = fastnet.StreamDecoder(net.dec, net.CFG[khz][0]); S = dec.size
        def da(n, sid, adv, zero=False):
            src, _ = dsp.excitation(np.where(np.arange(n) % 9 < 6, 180.0 + np.arange(n), 0).astype(np.float32), upp, khz * 1000, 0.25, rng.standard_normal(n * upp))
            return randn(1, n, 192), T(src)[None], emb[sid][None, :, None], torch.zeros(1, S) if zero else randn(1, S) * 0.1, i64(adv)
        ax = {"z": {1: "frames"}, "source": {1: "samples"}, "audio": {1: "samples"}}
        export(f"decoder{khz}", dec, da(8, 5, 4), ["z", "source", "g", "ctx", "advance"], ["audio", "ctx_out"], ax)
        check(f"decoder{khz}", dec, [da(8, 5, 4), da(14, 30, 8), da(20, 108, 3)])
        off = lambda z, s, g, st, adv: (net.dec(z.transpose(1, 2), s[:, None], g)[0],)  # zero state = the offline decoder
        o = ort.InferenceSession(str(OUT / f"decoder{khz}.onnx"), providers=["CPUExecutionProvider"]); q = da(60, 9, 60, True)
        print("   whole-signal call vs offline decoder", float(np.abs(o.run(["audio"], {i.name: v.numpy() for i, v in zip(o.get_inputs(), q)})[0] - off(*q)[0].numpy()).max()), "state", S)


main()
