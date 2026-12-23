"""Golden vectors for a Rust port: one .npz per graph and per hand-written step, from real speech. usage: python golden.py VOICES.npz"""
import sys
import numpy as np
from dsp import MEL, WINDOW, fbank, load16
from stream import HANN2, ROOT, Models, Stream, Voice

OUT = ROOT / "testdata/golden/meanvc2"; OUT.mkdir(parents=True, exist_ok=True)
save = lambda name, **k: (np.savez(OUT / f"{name}.npz", **k), print(name, {a: np.asarray(b).shape for a, b in k.items()}))


class Tap:  # records the inputs and outputs of call number `at`
    def __init__(s, sess, at): s.sess, s.at, s.n, s.got = sess, at, 0, None

    def run(s, names, feed):
        out = s.sess.run(names, feed); s.n += 1
        if s.n == s.at: s.got = {f"in_{k}": np.array(v) for k, v in feed.items()} | {f"out_{o.name}": v for o, v in zip(s.sess.get_outputs(), out)}
        return out


v = np.load(sys.argv[1]); x = load16(ROOT / "testdata/sources/Butter.wav")[:16000 * 4]; rng = np.random.default_rng(7)
save("fbank", samples=x[8000:16000], features=fbank(x[8000:16000]), window=WINDOW, mel=MEL)
for chunk, history in ((4, 32), (12, 32)):
    name = str(chunk * 10); m = Models(chunk, 1); spk = v["spk"][0]; voice = Voice(m, spk); noise = rng.standard_normal((500, 80), np.float32)
    save(f"voice_{name}", in_spk=voice.spk, out_timbre_k=voice.k, out_timbre_v=voice.v)
    taps = dict(content=Tap(m.content, 12), dit=Tap(m.dit, 24), vocos=Tap(m.vocos, 12)); m.content, m.dit, m.vocos = taps["content"], taps["dit"], taps["vocos"]
    s = Stream(m, voice, steps=2, history=history, noise=noise); joins = []; inner = s.vocode
    def vocode(mel, s=s, inner=inner, joins=joins):
        before = s.old_tail.copy(); y = inner(mel); joins.append((mel.copy(), before, y.copy(), s.old_tail.copy())); return y
    s.vocode = vocode
    n = chunk * 160; outs = [s.push(x[i:i + n]) for i in range(0, len(x), n)]; y = np.concatenate(outs)
    for k, t in taps.items():
        if k != "content" or chunk == 4: save(k if k != "dit" else f"dit_{name}", **t.got) if (k != "vocos" or chunk == 4) else None
    j = 11
    save(f"join_{name}", vocoder_frames=taps["vocos"].got["out_frames"], previous_tail=joins[j][1], shift=np.array(s.shifts[j]), block=joins[j][2], next_tail=joins[j][3], hann2=HANN2, fade_in=s.up,
         context=np.array(s.context), chunk=np.array(chunk))
    save(f"stream_{name}", samples=x, spk=spk, noise=noise, output=y, shifts=np.array(s.shifts), mel=np.concatenate([q[0][:chunk] for q in joins]), steps=np.array(2), history=np.array(history))
