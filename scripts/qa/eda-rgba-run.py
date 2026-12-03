"""Run the Linux 2-up QA workload on disposable copies in EDA_RUN_DIR.

Run inside an isolated loopback namespace and D-Bus session. EDA_FIXTURES
holds bayer-cr3.CR3 and bayer-nef.NEF. EDA_BINARY is a cc.rawtonic.qa.eda8
profiling build. Arguments: new run name, png|timing|verify, fast|idle.
"""

import contextlib
import json
import os
from pathlib import Path
import shutil
import socket
import resource
import subprocess
import sys
import time

if {name for _, name in socket.if_nameindex()} != {"lo"}:
    raise SystemExit("Run in an isolated network namespace with loopback up")
if resource.getrlimit(resource.RLIMIT_NOFILE)[0] < 4096:
    raise SystemExit("QA requires at least 4096 file descriptors")

S = Path(os.environ["EDA_RUN_DIR"]).resolve()
QA_ID = "cc.rawtonic.qa.eda8"
mode, transport, pace = sys.argv[1:]
assert transport in {"png", "timing", "verify"}
assert pace in {"fast", "idle"}
fixtures = Path(os.environ["EDA_FIXTURES"]).resolve()
with socket.socket() as reservation:
    reservation.bind(("127.0.0.1", 0))
    port = reservation.getsockname()[1]
run = S / mode
run.mkdir()
raws = run / "photos"
raws.mkdir()
for name in ("bayer-cr3.CR3", "bayer-nef.NEF"):
    shutil.copyfile(fixtures / name, raws / name)

data = run / "data"
settings = data / QA_ID / "settings.json"
settings.parent.mkdir(parents=True)
with settings.open("x") as fp:
    json.dump({"language": "de", "checkForUpdates": False, "useWgpuRenderer": False}, fp)
runtime = run / "runtime"
runtime.mkdir(mode=0o700)
cache = S / "cache"
cache.mkdir(exist_ok=True)
env = dict(os.environ, XDG_DATA_HOME=str(data), XDG_CONFIG_HOME=str(run / "config"),
           XDG_CACHE_HOME=str(cache), XDG_RUNTIME_DIR=str(runtime), GTK_USE_PORTAL="0",
           LANG="de_CH.UTF-8", GDK_BACKEND="wayland", RAWTONIC_QA_PORT=str(port),
           TMPDIR=str(run), RUST_LOG="info", WGPU_BACKEND="vulkan",
           WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS="1")
env.pop("WAYLAND_DISPLAY", None)
env.pop("DISPLAY", None)
env.pop("RAWTONIC_QA_EDA_RGBA", None)
env.update(WAYLAND_DISPLAY="eda8-wayland", QT_QPA_PLATFORM="offscreen")
if transport != "png":
    env["RAWTONIC_QA_EDA_RGBA"] = transport

def cmd(method, **params):
    req = json.dumps({"id": 1, "method": method, "params": params})
    with socket.create_connection(("127.0.0.1", port), timeout=35) as conn:
        conn.sendall((req + "\n").encode())
        response = json.loads(conn.makefile().readline())
    if "error" in response:
        raise RuntimeError(f"{method} {params}: {response['error']}")
    return response["result"]

def wait(fn, max_wait=90):
    t = time.monotonic() + max_wait
    last = None
    while time.monotonic() < t:
        try:
            answer = fn()
            if answer:
                return answer
        except (RuntimeError, OSError) as error:
            last = error
        time.sleep(0.5)
    raise RuntimeError(f"wait failed: {last}")

def click(name, **kw):
    return cmd("ui.click", name=name, exact=True, **kw)

def type_ev(value):
    return cmd("ui.type", name="Belichtung – Wert", exact=True, text=str(value))

def enter():
    return cmd("ui.key", key="Enter", code="Enter")

def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()

binary = Path(os.environ["EDA_BINARY"]).resolve()
with binary.open("rb") as fp, contextlib.ExitStack() as context:
    import mmap
    with mmap.mmap(fp.fileno(), 0, access=mmap.ACCESS_READ) as contents:
        assert contents.find(QA_ID.encode()) >= 0
    out = context.enter_context((run / "stdout.log").open("w"))
    compositor = subprocess.Popen(
        ["kwin_wayland", "--virtual", "--socket", "eda8-wayland", "--width", "1440",
         "--height", "900", "--scale", "2", "--no-lockscreen", "--no-global-shortcuts",
         "--no-kactivities"],
        stdout=out, stderr=out, env=env,
    )
    context.callback(stop, compositor)
    wait(lambda: (runtime / "eda8-wayland").exists() or compositor.poll() is not None, 15)
    if compositor.poll() is not None:
        raise RuntimeError("virtual Wayland compositor failed")
    subprocess.run(["kscreen-doctor", "output.1.scale.2"], timeout=10, check=True,
                   stdout=out, stderr=out, env=dict(env, QT_QPA_PLATFORM="wayland"))
    process = subprocess.Popen(["chrt", "--other", "0", str(binary)], cwd=S, env=env, stdout=out, stderr=out)
    context.callback(stop, process)
    wait(lambda: cmd("ping"))
    time.sleep(2)
    wait(lambda: cmd("ui.text", max=500))
    print(f"{mode}: app available {cmd('ui.viewport')}", flush=True)
    time.sleep(4)
    if not cmd("ui.elements", name="bayer-cr3.CR3", role="option", limit=1):
        cmd("dialog.answer", path=str(raws))
        click("Ordner hinzufügen…")
    wait(lambda: cmd("ui.elements", name="bayer-cr3.CR3", role="option", limit=1))
    click("bayer-cr3.CR3", role="option")
    click("Entwickeln (D)")
    wait(lambda: cmd("ui.elements", name="bayer-nef.NEF", role="button", limit=1))
    click("bayer-nef.NEF", role="button", modifiers=["control"])
    print(f"{mode}: second photo selected", flush=True)
    time.sleep(1)
    if len(cmd("ui.elements", selector=".studio-mv-cell")) < 2:
        click("Mehrfachansicht")
    wait(lambda: len(cmd("ui.elements", selector=".studio-mv-cell")) == 2)
    print(f"{mode}: two cells shown", flush=True)
    wait(lambda: cmd("ui.elements", name="Alle ausgewählten bearbeiten", limit=1))
    cmd("ui.click", name="Alle ausgewählten bearbeiten")
    wait(lambda: cmd("state.get", path="editor.selectedImage.isReady"), max_wait=90)
    cmd("ui.click", selector=".studio-viewer-overflow")
    click("Zoom", role="menuitem")
    click("100%")
    print(f"{mode}: requested 100 %", flush=True)
    wait(lambda: cmd("ui.elements", selector='[data-region="full-resolution"]'), max_wait=150)
    print(f"{mode}: 100 % region ready, load {os.getloadavg()[0]:.2f}", flush=True)
    time.sleep(4)

    gpu_stats = context.enter_context((run / "gpu.csv").open("x"))
    sampler = subprocess.Popen(
        ["nvidia-smi", "--query-gpu=timestamp,pstate,clocks.current.sm,clocks.current.memory,utilization.gpu",
         "--format=csv,noheader", "--loop-ms=100"],
        stdout=gpu_stats, stderr=out, env=env,
    )
    context.callback(stop, sampler)

    dwell = 0.75 if pace == "fast" else 3.5
    values = [0.3, -0.3] * (2 if transport == "verify" else 22)
    with (run / "edits.tsv").open("x", buffering=1) as marks:
        for index, value in enumerate(values):
            type_ev(value)
            print(index, value, time.time_ns() // 1_000_000, *os.getloadavg(), sep="\t", file=marks)
            enter()
            time.sleep(dwell)
    print(f"{mode}: done, load {os.getloadavg()[0]:.2f}", flush=True)
