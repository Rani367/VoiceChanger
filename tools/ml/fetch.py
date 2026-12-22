"""Download one file into models/ or testdata/, record it, and never exceed the size budget.

usage: python -I fetch.py <url> <dest relative to project root> <license> [--range START-END]
"""
import contextlib, fcntl, hashlib, json, pathlib, sys, urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[2]
LEDGER = ROOT / "models" / "downloads.json"
BUDGET = 3_000_000_000
HOSTS = ("https://huggingface.co/", "https://github.com/", "https://raw.githubusercontent.com/",
         "https://datasets-server.huggingface.co/", "https://www.openslr.org/")


def main():
    args = sys.argv[1:]
    rng = None
    if "--range" in args:
        i = args.index("--range"); rng = args[i + 1]; del args[i:i + 2]
    url, dest, lic = args
    if not url.startswith(HOSTS):
        sys.exit(f"refused: {url} is not on an approved host")
    out = (ROOT / dest).resolve()
    if ROOT not in out.parents:
        sys.exit("refused: destination is outside the project")
    LEDGER.parent.mkdir(exist_ok=True)
    headers = {"User-Agent": "model-fetch/1.0"}
    if rng: headers["Range"] = f"bytes={rng}"
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as r:
        n = int(r.headers.get("Content-Length") or 0)
        if not n:
            sys.exit(f"refused: {url} did not report a size")
        if rng and r.status != 206:
            sys.exit("refused: server ignored the byte range")
        with ledger() as led:  # reserve the bytes first, so parallel downloads share one budget
            if any(e["dest"] == dest for e in led) and out.exists():
                print("have", dest); return
            led[:] = [e for e in led if e["dest"] != dest]
            used = sum(e["bytes"] for e in led)
            if used + n > BUDGET:
                sys.exit(f"refused: {n/1e6:.0f} MB would exceed the budget ({used/1e6:.0f} MB used)")
            led.append(dict(dest=dest, url=url, range=rng, bytes=n, sha256=None, license=lic))
        out.parent.mkdir(parents=True, exist_ok=True)
        tmp = out.with_name(out.name + ".part"); h = hashlib.sha256(); got = 0
        try:
            with open(tmp, "wb") as f:
                while chunk := r.read(1 << 20):
                    got += len(chunk)
                    if got > n: raise OSError("server sent more than it reported")
                    h.update(chunk); f.write(chunk)
            if got != n: raise OSError(f"short read: {got} of {n}")
            tmp.rename(out)
        except BaseException:
            tmp.unlink(missing_ok=True)
            with ledger() as led: led[:] = [e for e in led if e["dest"] != dest]
            raise
    with ledger() as led:
        next(e for e in led if e["dest"] == dest)["sha256"] = h.hexdigest()
        print(f"ok {dest} {got/1e6:.1f} MB (total {sum(e['bytes'] for e in led)/1e6:.0f} MB)")


@contextlib.contextmanager
def ledger():
    with open(LEDGER.parent / ".lock", "w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        led = json.loads(LEDGER.read_text()) if LEDGER.exists() else []
        yield led
        LEDGER.write_text(json.dumps(led, indent=1))


main()
