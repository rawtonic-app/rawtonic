"""One launch of a speed-gate build: opens the session, drives the sliders through the QA control channel and hands
back what was done; logic.py reads the times from the app log. macOS only.

Every drag is `ui.drag` pinned to the slider: one value per pointer move, as a hand does it. `ui.range_sequence`
sends the slider centre before every value, so the blur caches evict each other on every frame (SLIDECOST1,
2026-12-22): it must not be used for a time."""
import json
import os
import plistlib
import shlex
import socket
import subprocess
import sys
import time
from pathlib import Path

import logic

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from qa_control import QaControl  # noqa: E402

USER_IDENTIFIER = "cc.rawtonic.editor"
ADJUST, DETAIL, GEOMETRY = "Adjustments", "Detail", "Crop, geometry & lens"
# id: tab, accessible name, slider range, travel of the drag from where the edit left it, index among equal names
SLIDERS = {
    "Exposure": (ADJUST, "Exposure", (-5, 5), 1.0),
    "Contrast": (ADJUST, "Contrast", (-100, 100), 40),
    "Highlights": (ADJUST, "Highlights", (-100, 100), -40),
    "Shadows": (ADJUST, "Shadows", (-100, 100), 40),
    "Whites": (ADJUST, "Whites", (-100, 100), 30),
    "Clarity": (ADJUST, "Clarity", (-100, 100), 40),
    "Sharpening": (DETAIL, "Amount", (0, 100), 40),
    "Luminance NR": (DETAIL, "Luminance", (0, 100), 40),
    "Colour NR": (DETAIL, "Color", (0, 100), 40),
    "Vertical": (GEOMETRY, "Vertical", (-100, 100), 20),
    "Rotation": (GEOMETRY, "Rotation", (-45, 45), 6),
    "Offset X": (GEOMETRY, "Offset X", (-100, 100), 20),
    "Offset Y": (GEOMETRY, "Offset Y", (-100, 100), 20),
    "Profile vignetting": (GEOMETRY, "Vignetting", (0, 200), -40),
    "Lens vignetting": (GEOMETRY, "Lens vignetting", (-100, 100), 40),
}
# The edit every photo carries: a neutral photo would not measure its tones and hide a slower release.
BASE = {"exposure": 0.3, "contrast": 10, "highlights": -40, "shadows": 30, "whites": 15, "blacks": -10, "clarity": 10,
        "vibrance": 15}
PAIRS = [("Exposure", "Highlights"), ("Shadows", "Contrast")]
# The next slider while the saved thumbnail of the last release renders, about a second after it: tone and geometry.
LATE_PAIRS = [("Shadows", "Contrast"), ("Rotation", "Offset X")]
WINDOWS = {"large": (2126, 1560), "small": (1440, 900)}   # points, on a 2x display
IDLE_SECONDS = 60
# Pointer moves of a drag, varied so that releases meet every phase of a running frame.
MOVES = (54, 60, 56, 62, 58, 64)
# A geometry frame takes up to 200 ms: twice the moves for enough frames, and a pause until the saved thumbnail (about
# 1 s after the release) is through, or its luck decides the next first frame. logic.py reports it as "thumbnail".
PAUSE, GEOMETRY_PAUSE = 1.2, 2.5


class UserActive(Exception):
    """Someone uses this Mac: the run ends at once."""


def idle_seconds():
    """Since the last real key or pointer input; drags through the QA channel are page events and do not count."""
    out = subprocess.run(["ioreg", "-c", "IOHIDSystem", "-r", "-d", "1"], capture_output=True, text=True).stdout
    times = [int(line.split("=")[1]) for line in out.splitlines() if '"HIDIdleTime"' in line]
    if not times:
        raise logic.Invalid("the idle time of this Mac cannot be read")
    return min(times) / 1e9


class Session:
    def __init__(self, build, home, library, port, ask=""):
        """build: folder of a speed build; home: its own HOME; library: the session folder it opens."""
        self.build, self.home, self.library = Path(build), Path(home), Path(library)
        self.port, self.ask = port, ask
        self.app = next(self.build.glob("*.app"))
        info = plistlib.loads((self.app / "Contents/Info.plist").read_bytes())
        self.identifier = info["CFBundleIdentifier"]
        if self.identifier == USER_IDENTIFIER:
            raise SystemExit("speed-gate: refusing the user's app identifier")
        self.binary = self.app / "Contents/MacOS" / info["CFBundleExecutable"]
        self.log = self.home / "Library/Logs" / self.identifier / "app.log"
        self.support = self.home / "Library/Application Support" / self.identifier
        self.proc, self.qa, self.events = None, None, []

    # --- life cycle ----------------------------------------------------------
    def guard(self):
        if idle_seconds() < IDLE_SECONDS:
            raise UserActive("someone is using this Mac")

    def start(self, window):
        self.guard()
        with socket.socket() as probe:
            if probe.connect_ex(("127.0.0.1", self.port)) == 0:
                raise logic.Invalid(f"port {self.port} is taken (another QA app runs)")
        self.support.mkdir(parents=True, exist_ok=True)
        (self.support / "last-library.json").write_text(json.dumps(str(self.library)))
        # No update check: the gate needs no network, and its hint would sit over the photo of an older build.
        settings = self.support / "settings.json"
        known = json.loads(settings.read_text()) if settings.is_file() else {}
        settings.write_text(json.dumps({**known, "checkForUpdates": False}))
        width, height = WINDOWS[window]
        (self.support / "window_state.json").write_text(json.dumps(
            {"width": 2 * width, "height": 2 * height, "x": 80, "y": 80, "maximized": False, "scale_factor": 2.0,
             "fullscreen": False}))
        self.log.unlink(missing_ok=True)
        # App Nap would slow a window that is not in front.
        subprocess.run(["defaults", "write", self.identifier, "NSAppSleepDisabled", "-bool", "YES"], check=True)
        self.permission()
        env = {**os.environ, "HOME": str(self.home), "RAWTONIC_QA_PORT": str(self.port), "RAWTONIC_SPEED_PROBE": "1"}
        with open(self.home / "app.stdout.log", "wb") as out:
            self.proc = subprocess.Popen([str(self.binary), "-AppleLanguages", "(en)"], env=env, stdin=subprocess.DEVNULL,
                                         stdout=out, stderr=subprocess.STDOUT)
        self.until("the QA channel", lambda: QaControl(self.port, timeout=5).call("ui.viewport"))
        self.qa = QaControl(self.port, timeout=120)
        self.permission()
        self.qa.bring_to_front()
        self.until("the library", lambda: self.qa.call("state.get", {"path": "process.thumbnails"}), 120)
        self.window = window
        self.check_window()

    def permission(self):
        """Taking the focus is using the machine: a host may put a command in front that says no."""
        if self.ask and subprocess.run(shlex.split(self.ask), capture_output=True).returncode:
            raise UserActive("the host refused taking the focus (RAWTONIC_SPEED_ASK)")

    def check_window(self):
        info = self.qa.call("window.info")
        want = (*WINDOWS[self.window], 2.0)
        if tuple(round(info[k], 1) for k in ("width", "height", "scale")) != want:
            raise logic.Invalid(f"the {self.window} window is {info['width']} x {info['height']} @{info['scale']}x, "
                                f"not {want[0]} x {want[1]} @2x (display too small or not a 2x display?)")
        if not info["focused"]:
            raise logic.Invalid("the window is not in front")

    def until(self, what, test, seconds=90):
        deadline, last = time.monotonic() + seconds, None
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                raise logic.Invalid(f"the app ended (exit {self.proc.returncode}) waiting for {what}")
            try:
                got = test()
                if got:
                    return got
            except (OSError, RuntimeError) as error:
                last = error
            time.sleep(0.25)
        raise logic.Invalid(f"timeout waiting for {what}" + (f": {last}" if last else ""))

    def stop(self):
        if self.qa:
            self.qa.sock.close()
            self.qa = None
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()

    def finish(self):
        """Ends the app and returns the samples of this launch."""
        self.check_window()
        time.sleep(1.5)
        self.stop()
        with open(self.log, errors="replace") as lines:
            return logic.measure(self.events, logic.Log(lines))

    # --- the photograph ------------------------------------------------------
    def tile(self, photo):
        stem = photo.rsplit(".", 1)[0]
        return next((e["name"] for e in self.qa.call("ui.elements", {"limit": 900})
                     if e.get("role") == "option" and stem in (e.get("name") or "")), None)

    def path(self):
        return self.qa.call("state.get", {"path": "editor.selectedImage.path"}) or ""

    def ready(self):
        """The photo is up and no shader is being compiled ("Preparing graphics for this computer")."""
        return (not self.qa.call("ui.elements", {"selector": ".studio-graphics-preparing"})
                and self.qa.call("state.get", {"path": "editor.selectedImage.isReady"})
                and self.qa.call("state.get", {"path": "editor.histogram", "max_array": 1}))

    def open(self, photo):
        """Opens a photo in Develop and waits until it is settled there."""
        self.guard()
        if not self.path():
            self.until("the tiles", lambda: self.tile(photo))
            self.qa.call("ui.click", {"name": "Develop (D)", "exact": True})   # opens the first photo
            self.until("Develop", self.ready)
        if photo not in self.path():
            self.qa.call("ui.click", {"name": self.tile(photo), "exact": True, "index": 1})   # in the filmstrip
        self.until(f"{photo} in Develop", lambda: photo in self.path() and self.ready())
        time.sleep(3)

    def zoom(self, level):
        """level: "fit" or "1" (100 %). By key: a narrow window moves the zoom menu out of the bar."""
        self.qa.call("ui.key", {"key": ",", "code": "Comma"} if level == "fit" else {"key": ".", "code": "Period"})
        time.sleep(2)
        shown = self.qa.call("ui.elements", {"selector": ".studio-graphics-preparing"})
        if shown:
            self.until("the shaders", self.ready, 300)
        if (self.qa.call("state.get", {"path": "editor.zoom"}) > 1) != (level != "fit"):
            raise logic.Invalid(f"the viewer did not go to zoom {level}")

    def edit(self):
        """The base edit, made by the build itself (its own tone version)."""
        self.tab(ADJUST)
        for key, value in BASE.items():
            self.qa.call("ui.type", {"name": key.capitalize(), "exact": True, "selector": "input[type=range]",
                                     "text": str(value)})
            time.sleep(0.9)
        time.sleep(1)
        self.check_edit()

    def check_edit(self):
        now = self.qa.call("state.get", {"path": "editor.adjustments"}) or {}
        wrong = {k: now.get(k) for k, v in BASE.items() if now.get(k) != v}
        if wrong:
            raise logic.Invalid(f"the base edit is not on the photo: {wrong}")
        return now.get("toneVersion")

    # --- the sliders ---------------------------------------------------------
    def tab(self, name):
        if getattr(self, "shown_tab", None) != name:
            self.qa.call("ui.click", {"name": name, "exact": True})
            time.sleep(0.8)
            self.shown_tab = name

    def slider(self, sid):
        _, name, _, _ = SLIDERS[sid]
        found = [e for e in self.qa.call("ui.elements", {"name": name, "exact": True, "limit": 50,
                                                         "selector": "input[type=range]"})]
        if not found:
            raise logic.Invalid(f"no slider {name!r} ({sid})")
        return found[0]

    def plan(self, sid, back, turn):
        """A drag from where the knob is; there and `back` alternate, so the edit stays what it was. `turn`: the how
        many-th of its cell, which sets its length: every launch makes the same drags."""
        _, name, (low, high), travel = SLIDERS[sid]
        e = self.slider(sid)
        value = float(e["value"])
        to = min(max(value - travel if back else value + travel, low), high)

        def x(v):
            return e["x"] + 6 + (v - low) / (high - low) * (e["width"] - 12)
        moves = MOVES[turn % len(MOVES)] * (2 if SLIDERS[sid][0] == GEOMETRY else 1)
        y = e["y"] + e["height"] / 2
        return sid, value, {"name": name, "exact": True, "selector": "input[type=range]", "interval_ms": 1000 / 60,
                            "points": [[x(value + (to - value) * k / moves), y] for k in range(moves + 1)]}

    def done(self, kind, cell, measured, count, pause=1.0):
        self.events.append({"kind": kind, "cell": cell, "measured": measured, "count": count})
        time.sleep(pause)

    def drag(self, cell, sid, repeats, warm=1):
        self.guard()
        self.tab(SLIDERS[sid][0])
        pause = GEOMETRY_PAUSE if SLIDERS[sid][0] == GEOMETRY else PAUSE
        for i in range(-warm, repeats):
            _, before, params = self.plan(sid, (i + warm) % 2 == 1, i + warm)
            self.qa.call("ui.drag", params)
            self.done("drag", f"{cell} {sid}", i >= 0, 1, pause)
            if float(self.slider(sid)["value"]) == before:
                raise logic.Invalid(f"{sid}: the drag did not move the slider")
        if (repeats + warm) % 2:
            self.qa.call("ui.drag", self.plan(sid, True, 0)[2])
            self.done("drag", f"{cell} {sid}", False, 1, pause)

    def saving(self, since):
        """Returns when the saved thumbnail has begun to render: its first record in the app log after `since`."""
        deadline = time.monotonic() + 30   # a cold build compiles a shader first (warm-up)
        with open(self.log, "rb") as log:
            log.seek(since)
            rest = b""
            while time.monotonic() < deadline:
                rest += log.read()
                if b'"saved-thumbnail"' in rest:
                    return
                time.sleep(0.002)
        raise logic.Invalid("no saved thumbnail was rendered after the release")

    def pair(self, cell, first, second, repeats, warm=1, late=False):
        """The second slider pressed right after the first one's release, or (`late`) as its saved thumbnail starts."""
        self.guard()
        self.tab(SLIDERS[first][0])
        total = repeats + warm
        for i in range(total + total % 2):
            plans = [self.plan(s, i % 2 == 1, i)[2] for s in (first, second)]
            self.qa.call("ui.drag", plans[0])
            if late:
                self.saving(self.log.stat().st_size)
            self.qa.call("ui.drag", plans[1])
            self.done("late" if late else "next", f"{cell} {first} > {second}" + " (saving)" * late,
                      warm <= i < total, 2, GEOMETRY_PAUSE if late else PAUSE)

    def switch(self, cells, photo, other, repeats, warm=1):
        """Highlights released, the neighbouring photo clicked about 50 ms later, as a quick hand does; clicked at once
        (10 ms), the wait scatters by 80 ms. `cells`: the names of the way there and the way back."""
        self.tab(ADJUST)
        tiles = {p: self.tile(p) for p in (photo, other)}
        here = photo
        total = repeats + warm
        for i in range(2 * (total + total % 2)):   # even: each photo's Highlights end where they began
            self.guard()
            to = other if here == photo else photo
            params = self.plan("Highlights", i // 2 % 2 == 1, i // 2)[2]
            self.qa.call("ui.drag", params)
            time.sleep(0.04)   # the call itself takes about 10 ms
            self.qa.call("ui.click", {"name": tiles[to], "exact": True, "index": 1})
            self.done("switch", cells[here != photo], warm <= i // 2 < total, 1, 2.2)
            if to not in self.path():
                raise logic.Invalid(f"the switch to {to} did not happen")
            here = to
