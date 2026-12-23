"""Compare net.py with the unmodified upstream code, module by module, on real speech. Prints max absolute errors."""
import sys, warnings; warnings.filterwarnings("ignore")
import librosa, numpy as np, torch
import net, weights
torch.set_num_threads(3)
R = weights.ROOT
err = lambda a, b: f"max {float((a - b).abs().max()):.2e}  (range {float(b.abs().max()):.3g})  shape {tuple(b.shape)}"

with torch.inference_mode():
    sd = weights.state("std"); off = weights.official("std")
    src = torch.from_numpy(librosa.load(R / "testdata/sources/Andrea.wav", sr=16000)[0])[None]
    ref = torch.from_numpy(librosa.load(R / "models/voices/vctk/p276_023.wav", sr=24000)[0][:240000])[None]
    ref16 = torch.from_numpy(librosa.load(R / "models/voices/vctk/p276_023.wav", sr=16000)[0][:160000])[None]
    low = torch.tensor([-10.0])
    tk = net.Tokenizer(sd).eval()
    print("logmel ", err(tk.logmel(src, low)[0], off.tokenizer.log_mel_spectrogram(src)))
    a, b = tk(src, low)[0], off.tokenizer(src)[0]; print("tokens ", int((a != b).sum()), "differ of", b.numel())
    pm = net.PromptMel(); mel = off.mel_extractor(ref); print("mel24  ", err(pm(ref), mel))
    xv = off.speaker_encoder.inference(ref16)
    import copy; sp = net.Speaker(sd, copy.deepcopy(off.speaker_encoder)).eval()
    from chatterbox.models.s3gen.xvector import extract_feature
    print("fbank  ", err(sp.fbank(ref16), extract_feature(ref16)[0])); print("xvector", err(sp(ref16), xv))
    ptok = off.tokenizer(ref16)[0]
    g = torch.Generator().manual_seed(1)
    for kind in ("std", "mf"):
        if kind == "mf": del off; sd = weights.state("mf"); off = weights.official("mf")
        n = net.build(sd, kind); tok = torch.cat((ptok, b), 1)
        h, _ = off.flow.encoder(off.flow.input_embedding(tok), torch.tensor([tok.shape[1]])); mu = off.flow.encoder_proj(h).transpose(1, 2)
        mu2, spk2 = n["encoder"](tok, xv); spk = off.flow.spk_embed_affine_layer(torch.nn.functional.normalize(xv, dim=1))
        print(kind, "mu       ", err(mu2, mu)); print(kind, "spk      ", err(spk2, spk))
        T = mu.shape[2]; x = torch.randn(1, 80, T, generator=g); cond = torch.zeros_like(x); cond[..., :mel.shape[2]] = mel
        t, r = torch.tensor([0.5]), torch.tensor([1.0])
        kw = dict(r=r) if kind == "mf" else {}
        v = off.flow.decoder.estimator(x, mask=torch.ones(1, 1, T), mu=mu, t=t, spks=spk, cond=cond, **kw)
        print(kind, "estimator", err(n["estimator"](x, mu, spk, cond, t, *kw.values()), v))
    hn, top = net.Hift(sd), 0.0
    for p in sorted((R / "testdata/sources").glob("*.wav")) + sorted((R / "models/voices/vctk").glob("*.wav"))[::4]:
        w = torch.from_numpy(librosa.load(p, sr=24000)[0])[None]
        top = max(top, float(off.mel2wav.f0_predictor(pm(w[:, :w.shape[1] // 480 * 480])).max()))
    print(f"highest F0 the upstream predictor returns on real speech: {top:.2f} Hz (voiced needs > 10)")
    y0, y1 = (off.mel2wav.inference(mel)[0] for _ in range(2)); y = hn(mel)       # upstream draws new noise each time
    db = lambda a, b: 10 * float(torch.log10(((a - b) ** 2).mean() / (b ** 2).mean()))
    print(f"vocoder: upstream vs itself with other noise {db(y1, y0):.1f} dB, ours vs upstream {db(y, y0):.1f} dB")
    off.mel2wav.m_source.forward = lambda f0: (torch.tanh(off.mel2wav.m_source.l_linear.bias).expand(1, f0.shape[1], 1), None, None)
    q = off.mel2wav.inference(mel)[0]; print("wav, upstream with its noise set to 0", err(y, q)); print("   the same without 20 frames at each end", err(y[:, 9600:-9600], q[:, 9600:-9600]))
