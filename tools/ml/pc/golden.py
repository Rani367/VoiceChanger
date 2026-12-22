"""Reference vectors of the signal processing for test machines, which have neither the networks nor the recordings behind testdata/golden:
the same steps as in ../rvc/golden.py and ../chatterbox/golden.py, on a made-up voice. Needs only numpy and onnx.
usage: golden.py OUT      writes OUT/rvc/*.npz and OUT/chatterbox/resample.npz; put them into testdata/golden of a fresh copy of the project"""
import pathlib, sys, tempfile, wave
import numpy as np
import stand_in
ML = pathlib.Path(__file__).resolve().parents[1]; sys.path[:0] = [str(ML / "rvc"), str(ML / "chatterbox")]
import dsp
from resample import resample

OUT = pathlib.Path(sys.argv[1]); [(OUT / d).mkdir(parents=True, exist_ok=True) for d in ("rvc", "chatterbox")]
save = lambda name, **a: np.savez(OUT / f"{name}.npz", **{k: np.ascontiguousarray(v) for k, v in a.items()})
with tempfile.TemporaryDirectory() as t:
    stand_in.speech(f"{t}/x.wav")
    with wave.open(f"{t}/x.wav") as w: x = np.frombuffer(w.readframes(w.getnframes()), "<i2").astype(np.float32) / 32768
rng = np.random.default_rng(7)
d = dsp.Decimator(); a, b = d.push(x[:1920]), d.push(x[1920:4800]); save("rvc/decimator", fir=d.h, input=x[:4800], output=np.concatenate([a, b]))
frame = dsp.Decimator().push(x[:96000])[8000:8000 + 160 * 31 + 1024]; save("rvc/mel", audio=frame, filters=dsp.MEL, log_mel=dsp.log_mel(frame))
steps = np.arange(360); peak = 60 + 40 * np.sin(np.arange(32) / 5); sal = np.exp(-((steps - peak[:, None]) / 1.7) ** 2) * np.where(np.arange(32) % 9 < 7, 0.8, 0.02)[:, None] + rng.random((32, 360)) * 0.01
sal = sal.astype(np.float32)[None]; save("rvc/rmvpe", salience=sal, f0=dsp.decode_f0(sal[0]))
f = np.array([0, 40, 50, 77.7, 110, 220.5, 440, 1099, 1100, 2000, 0, 150], np.float32); save("rvc/coarse", f0=f, pitch=dsp.coarse(f))
n = rng.standard_normal(12 * 480, np.float32); src, ph = dsp.excitation(f, 480, 48000, 0.25, n); save("rvc/excitation", f0=f, phase0=np.array(0.25), noise=n, source=src, phase=ph)
up, down = dsp.fades(480); save("rvc/fade", up=up, down=down)
e = np.concatenate([np.full(8, 1e-8), np.full(4, 1e-3), np.full(30, 1e-9)]).astype(np.float32); s = rng.standard_normal(40 * 480, np.float32) * np.float32(0.1); gt = dsp.Gate(-60.0)
save("rvc/gate", energy=e, threshold_db=np.array(-60.0), input=s, output=np.concatenate([gt(e[i:i + 10], s[i * 480:(i + 8) * 480]) for i in range(0, 40, 8)]))
c = x[:48000]; r = lambda y, p, q: resample(y, p, q)
save("chatterbox/resample", in_48k=c, out_16k=r(c, 48000, 16000), out_24k=r(c, 48000, 24000), back_48k=r(r(c, 48000, 24000), 24000, 48000), from24_16k=r(r(c, 48000, 24000), 24000, 16000))
print(*(f"{p.relative_to(OUT)}  {p.stat().st_size} bytes" for p in sorted(OUT.rglob("*.npz"))), sep="\n")
