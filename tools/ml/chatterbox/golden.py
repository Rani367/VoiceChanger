"""Golden vectors for the Rust port + ONNX/PyTorch parity.  usage: golden.py   (writes testdata/golden/chatterbox)
Every graph file holds the exact inputs, the ONNX Runtime CPU outputs and, in the printout, the largest difference from PyTorch."""
import sys, warnings; warnings.filterwarnings("ignore")
import numpy as np, onnxruntime as ort, torch
import net, weights
from engine import *
from resample import bank, resample
from stream import LIVE, Stream

OUT = ROOT / "testdata/golden/chatterbox"; OUT.mkdir(parents=True, exist_ok=True)
torch.set_num_threads(3)
rng = np.random.default_rng(7); N = lambda *s: rng.standard_normal(s, np.float32)


def save(name, **a):
    np.savez(OUT / f"{name}.npz", **a); print(f"{name}.npz", {k: (v.shape, str(v.dtype)) for k, v in a.items()}, flush=True)


def graph(name, module, **feeds):
    o = ort.SessionOptions(); o.intra_op_num_threads = 3
    s = ort.InferenceSession(str(ONNX / f"{name}.onnx"), o, providers=["CPUExecutionProvider"])
    y = s.run(None, feeds); names = [q.name for q in s.get_outputs()]
    with torch.inference_mode(): z = module(*(torch.from_numpy(feeds[i.name]) for i in s.get_inputs()))
    z = [q.numpy() for q in (z if isinstance(z, tuple) else (z,))]
    for n, a, b in zip(names, y, z):
        d = np.abs(a.astype(np.float64) - b); print(f"  {name}.{n}: max error vs PyTorch {d.max():.2e}, rms {np.sqrt((d ** 2).mean()):.1e}, value range +-{np.abs(b).max():.3g}")
    save(name, **{f"in_{k}": v for k, v in feeds.items()}, **{f"out_{k}": v for k, v in zip(names, y)})
    return dict(zip(names, y))


def main():
    std, mf = weights.state("std"), weights.state("mf")
    raw, sr = sf.read(ROOT / "models/voices/vctk/p276_023.wav", dtype="float32"); assert sr == 48000
    clip = raw[24000:24000 + 48000]
    save("resample", in_48k=clip, out_16k=resample(clip, 48000, 16000), out_24k=resample(clip, 48000, 24000),
         back_48k=resample(resample(clip, 48000, 24000), 24000, 48000), from24_16k=resample(resample(clip, 48000, 24000), 24000, 16000),
         bank_48_16=bank(48000, 16000)[0], bank_48_24=bank(48000, 24000)[0], bank_24_48=bank(24000, 48000)[0], bank_24_16=bank(24000, 16000)[0])
    src = read(ROOT / "testdata/sources/Andrea.wav", 16000)
    w16 = src[:16000 * 2]; low = np.array([1.5], np.float32)
    tk = net.Tokenizer(std)
    tok = graph("tokenizer", tk, wav16=w16[None], peak=low)["tokens"]
    with torch.inference_mode(): save("tokenizer_logmel", in_wav16=w16[None], in_peak=low, out_logmel=tk.logmel(torch.from_numpy(w16[None]), torch.from_numpy(low))[0].numpy())
    r16, r24 = resample(raw, 48000, 16000), resample(raw, 48000, 24000)
    mel = graph("prompt_mel", net.PromptMel(), wav24=r24[None, :24000])["mel"]
    xv = graph("speaker", net.Speaker(std, weights.official("std").speaker_encoder), wav16=r16[None, :48000])["xvector"]
    ptok = Engine().tokens(r16[:16000])[0]; seq = np.concatenate([ptok, tok[:, :20]], 1); P = mel.shape[2]
    for k, sd in (("std", std), ("mf", mf)): e = graph(f"encoder_{k}", net.FlowEncoder(sd), tokens=seq, xvector=xv)
    mu, spk = e["mu"], e["spk"]; T = mu.shape[2]; cond = np.zeros_like(mu); cond[..., :P] = mel; x = N(1, 80, T)
    t, r = np.array([0.0], np.float32), np.array([0.5], np.float32); em = net.Estimator(mf, True)
    full = graph("estimator_mf", em, x=x, mu=mu, spk=spk, cond=cond, t=t, r=r)["v"]
    p = graph("prompt_mf", net.Prompt(em), x=x[..., :P], mu=mu[..., :P], spk=spk, cond=mel, t=t, r=r)
    c = graph("cached_mf", net.Cached(em), x=x[..., P:], mu=mu[..., P:], spk=spk, cond=cond[..., P:], t=t, r=r, keys=p["keys"], values=p["values"], conv=p["conv"])["v"]
    s = ort.InferenceSession(str(ONNX / "cached_mf.onnx"), providers=["CPUExecutionProvider"])
    z = s.run(None, dict(x=x, mu=mu, spk=spk, cond=cond, t=t, r=r, keys=np.zeros((56, 8, 0, 64), np.float32), values=np.zeros((56, 8, 64, 0), np.float32), conv=np.zeros((1, 8256, 2), np.float32)))[0]
    print(f"  cached_mf with an empty cache vs estimator_mf: {np.abs(z - full).max():.2e}")
    two = lambda a: np.concatenate([a, np.zeros_like(a)])
    graph("estimator_std", net.Estimator(std, False), x=np.concatenate([x, x]), mu=two(mu), spk=two(spk), cond=two(cond), t=np.array([0.3, 0.3], np.float32))
    graph("vocoder", net.Hift(std), mel=mel)

    lv = levels(src[:len(src) // 640 * 640]); save("quiet", in_levels=lv, out_file=quiet(lv, lv), out_live_60=quiet(lv[10:60], lv[:60]), in_wav16=src[:len(src) // 640 * 640])
    # End to end: 10 live blocks with recorded noise. noise is [80, frames] in time order.
    e = Engine(); v = load_voice(e, "p276", 10.0); st = Stream(e, v, record=True, **LIVE)
    k = st.B * TOK16; w = src[:10 * k]; ys = [st.push(w[i:i + k]) for i in range(0, len(w), k)]
    save("voice_p276", tokens=v["tokens"], mel=v["mel"], xvector=v["xvector"], in_wav16=r16[:160000], in_wav24=r24[:240000])
    save("stream", in_wav16=w, noise=np.concatenate(st.rec["noise"], 2)[0], out_wav24=np.concatenate(ys),
         tokens=np.stack(st.rec["tokens"]), block_mel=np.stack(st.rec["mel"]), prev_tail=np.stack(st.rec["tail"]), head=np.stack(st.rec["head"]), fade=st.fade)
    save("prompt_noise", noise=prompt_noise(500))
    np.save(ONNX / "prompt_noise.npy", prompt_noise(500))


if __name__ == "__main__": main()
