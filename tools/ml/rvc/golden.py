"""Golden vectors for the Rust port -> testdata/golden/rvc/*.npz (uncompressed). Every key is an exact input or output of one step."""
import sys
from stream import *
G = ROOT / "testdata/golden/rvc"; G.mkdir(parents=True, exist_ok=True)


def save(name, **kv):
    np.savez(G / f"{name}.npz", **{k: np.ascontiguousarray(v) for k, v in kv.items()}); print(f"{name:12} {(G / (name + '.npz')).stat().st_size / 1e6:6.2f} MB ", {k: tuple(np.shape(v)) for k, v in kv.items()})


class Replay:
    """hands out recorded noise, so that a port can reproduce the stream without numpy's generator"""
    def __init__(s, z, w): s.z, s.w = z, w
    def standard_normal(s, n, dtype):
        if isinstance(n, tuple): r, s.z = s.z[:, :n[1]], s.z[:, n[1]:]
        else: r, s.w = s.w[:n], s.w[n:]
        return r.astype(dtype)


def main():
    rng = np.random.default_rng(7); m = Models(1); x = load48(ROOT / "testdata/sources/Antoni.wav")[48000:]; B, R, W = 4, 4, 100
    # DSP steps
    d = dsp.Decimator(); a, b = d.push(x[:1920]), d.push(x[1920:4800]); save("decimator", fir=d.h, input=x[:4800], output=np.concatenate([a, b]))
    y = np.concatenate([np.zeros(0, np.float32), dsp.Decimator().push(x[:96000])]); frame = y[8000:8000 + 160 * 31 + 1024]; mel = dsp.log_mel(frame)
    save("mel", audio=frame, hann=dsp.HANN, filters=dsp.MEL, log_mel=mel)
    sal = m.rm.run(None, {"mel": mel[None]})[0]; f0 = dsp.decode_f0(sal[0]); save("rmvpe", mel=mel[None], salience=sal, f0=f0)
    f = np.array([0, 40, 50, 77.7, 110, 220.5, 440, 1099, 1100, 2000, 0, 150], np.float32); save("coarse", f0=f, pitch=dsp.coarse(f), filled=dsp.fill_unvoiced(f))
    n = rng.standard_normal(12 * 480, np.float32); src, ph = dsp.excitation(f, 480, 48000, 0.25, n); save("excitation", f0=f, phase0=np.array(0.25), noise=n, source=src, phase=ph)
    up, down = dsp.fades(480); save("fade", up=up, down=down)
    e = np.concatenate([np.full(8, 1e-8), np.full(4, 1e-3), np.full(30, 1e-9)]).astype(np.float32); s = rng.standard_normal(40 * 480, np.float32) * np.float32(0.1); gt = dsp.Gate(-60.0)
    save("gate", energy=e, threshold_db=np.array(-60.0), input=s, output=np.concatenate([gt(e[i:i + 10], s[i * 480:(i + 8) * 480]) for i in range(0, 40, 8)]))  # five blocks of 8 frames
    # graphs
    au = y[4000:4000 + 160 * W + 80][None]; feed = {"audio": au, "acc": np.full((1, 2, 512), 0.5, np.float32), "count": np.array(100, np.float32)}
    feats, acc = m.fr.run(None, feed); save("front", **feed, feats=feats, acc_out=acc)
    feats = np.concatenate([feats, np.repeat(feats[:, -1:], PAD - 2, 1)], 1); phone = m.cv.run(None, {"feats": feats})[0]; save("content", feats=feats, phone=phone)
    ph2 = np.repeat(phone[:, :W // 2], 2, 1); pi = dsp.coarse(np.linspace(90, 200, W).astype(np.float32))[None]; g = m.emb[80].reshape(1, 256, 1); nz = rng.standard_normal((1, 192, B + R + WARM), np.float32) * np.float32(0.5)
    z = m.lat.run(None, {"phone": ph2, "pitch": pi, "g": g, "noise": nz, "flow_head": np.array(W - nz.shape[2])})[0]; save("latent", phone=ph2, pitch=pi, g=g, noise=nz, flow_head=np.array(W - nz.shape[2]), z=z)
    s0 = (rng.standard_normal((1, m.state)) * 0.1).astype(np.float32); src, _ = dsp.excitation(np.linspace(150, 160, B + R).astype(np.float32), 480, 48000, 0.0, rng.standard_normal((B + R) * 480, np.float32))
    au, s1 = m.dec.run(None, {"z": z, "source": src[None], "g": g, "ctx": s0, "advance": np.array(B)}); save("decoder", z=z, source=src[None], g=g, ctx=s0, advance=np.array(B), audio=au, ctx_out=s1)
    # the whole engine: 1.2 s, voice switched and pitch factor changed after 0.8 s
    nb = 30; zn, wn = rng.standard_normal((192, nb * B), np.float32), rng.standard_normal(nb * B * 480, np.float32)
    st = Stream(m, m.emb[80], 0.9, block=B, look=R); st.rng = Replay(zn, wn); out = []; f0s = []
    for i in range(nb):
        if i == 20: st.g, st.ratio = m.emb[50], 2.0
        out.append(st.push(x[i * B * 480:(i + 1) * B * 480])); f0s.append(st.f0.copy())
    save("stream", settings=np.array([B, R, st.tail.size // 480, st.W, st.U, st.T, 32]), norm_seconds=np.array(4.0), input=x[:nb * B * 480], znoise=zn, wnoise=wn, g0=m.emb[80], g1=m.emb[50], ratio=np.array([0.9, 2.0]), noise_scale=np.array(0.5), gate_db=np.array(-60.0), switch_block=np.array(20), f0=np.stack(f0s), output=np.stack(out))


if __name__ == "__main__": main()
