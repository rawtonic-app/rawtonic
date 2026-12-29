#!/usr/bin/env python3
"""Tests of the release helpers: version bump, release notes, the GUI smoke's frame check,
the in-app update manifest, the website's release facts and publish checks, the docs check,
and the shell release runner's screenshot cache cleanup."""
import contextlib
import io
import json
import os
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bump  # noqa: E402
from test_candidate import Candidate  # noqa: E402,F401
import docs_check  # noqa: E402
import gui_smoke  # noqa: E402
import notes  # noqa: E402
import preview  # noqa: E402
import updater_manifest  # noqa: E402
import website  # noqa: E402

CHANGELOG = """# Changelog

## Unreleased

## 0.2.0-beta.2 — 2026-11-02

A small update. Faster things.

### Highlights

- **Faster.** Measured.

### Fixes

- **Fixed.** A bug.

### Changes to existing edits

- None of note.

## 0.2.0-beta.1 — 2026-10-01

Old.
"""

PREV_BODY = """**Rawtonic 0.2.0-beta.1**: the first beta.

> [!WARNING]
> This is an **early alpha**.

Old intro.

## Install

1. Download `Rawtonic_0.2.0-beta.1_aarch64.dmg` below.

## What's new since beta.0

- old

## Known limits

- old

## Source code of the camera libraries

Tarballs attached below (`libgphoto2-2.5.33.tar.bz2`, `libtool-2.6.2.tar.xz`).

## Feedback

Report problems.

## Feedback

Report problems.

---

SHA-256 (also in `SHA256SUMS.txt`):
- `Rawtonic_0.2.0-beta.1_aarch64.dmg`: `00`
"""

SUMS = """aa  Rawtonic_0.2.0-beta.2_aarch64.dmg
bb  Rawtonic_0.2.0-beta.2_x64-setup.exe
cc  SHA256SUMS-windows.txt
dd  libgphoto2-2.5.34.tar.bz2
ee  libtool-2.6.2.tar.xz
ff  Rawtonic_aarch64.app.tar.gz
"""


class Notes(unittest.TestCase):
    def test_notes_from_changelog_and_previous_notes(self):
        text = notes.notes("0.2.0-beta.2", "0.2.0-beta.1", CHANGELOG, PREV_BODY, SUMS)
        self.assertTrue(text.startswith("**Rawtonic 0.2.0-beta.2**"))
        self.assertIn("> [!WARNING]\n> This is an **early alpha**.", text)
        self.assertIn("A small update. Faster things.", text)
        self.assertIn("Updating from beta.1:", text)
        self.assertIn("edit settings stay as they are; whether saved edits render as before is listed under "
                      "Changes to existing edits below.", text)
        self.assertNotIn("render differently", text)
        self.assertIn("`Rawtonic_0.2.0-beta.2_aarch64.dmg` below", text)
        self.assertIn("## What's new since beta.1\n\n- **Faster.** Measured.", text)
        self.assertIn("## Fixes\n\n- **Fixed.** A bug.\n\n## Changes to existing edits\n\n- None of note.", text)
        self.assertIn("The known limits of beta.1 remain", text)
        self.assertIn("`libgphoto2-2.5.34.tar.bz2`", text)
        self.assertNotIn("Old intro", text)
        self.assertEqual(text.count("## Feedback"), 1)
        self.assertIn("- `Rawtonic_0.2.0-beta.2_x64-setup.exe`: `bb`", text)
        self.assertIn("- `SHA256SUMS-windows.txt`: `cc`", text)
        self.assertNotIn("libtool-2.6.2.tar.xz`: ", text)
        # The updater package is a .tar.gz too, but not a camera library's source.
        self.assertIn("`libtool-2.6.2.tar.xz`", text)

    def test_a_longer_version_is_not_the_previous_one(self):
        body = PREV_BODY.replace("0.2.0-beta.1", "0.2.0")
        text = notes.notes("0.2.0.1", "0.2.0", CHANGELOG.replace("0.2.0-beta.2", "0.2.0.1"), body,
                           SUMS.replace("0.2.0-beta.2", "0.2.0.1"))
        self.assertIn("`Rawtonic_0.2.0.1_aarch64.dmg` below", text)

    def test_windows_install_names_the_msi_and_the_zip(self):
        body = PREV_BODY.replace("## What's new since beta.0",
                                 "### Windows (experimental, unsigned)\n\n1. Download the old installer.\n\n"
                                 "## What's new since beta.0")
        sums = SUMS + "ff  Rawtonic_0.2.0-beta.2_x64.msi\n11  Rawtonic_0.2.0-beta.2_x64-portable.zip\n"
        text = notes.notes("0.2.0-beta.2", "0.2.0-beta.1", CHANGELOG, body, sums)
        self.assertIn("### Windows (unsigned)", text)
        self.assertNotIn("experimental", text)
        self.assertIn("- `Rawtonic_0.2.0-beta.2_x64.msi`: **the recommended download.**", text)
        self.assertIn("`Rawtonic_0.2.0-beta.2_x64-portable.zip`: portable", text)
        self.assertIn("start `Rawtonic\\rawtonic-app.exe`", text)
        self.assertNotIn("the old installer", text)
        self.assertIn("`Rawtonic_0.2.0-beta.2_aarch64.dmg` below", text)
        self.assertIn("- `Rawtonic_0.2.0-beta.2_x64.msi`: `ff`", text)
        self.assertIn("- `Rawtonic_0.2.0-beta.2_x64-portable.zip`: `11`", text)
        # Without the MSI the previous text stays.
        self.assertIn("the old installer", notes.notes("0.2.0-beta.2", "0.2.0-beta.1", CHANGELOG, body, SUMS))

    def test_missing_section_fails(self):
        with self.assertRaisesRegex(ValueError, "no '## 0.3.0"):
            notes.notes("0.3.0", "0.2.0-beta.1", CHANGELOG, PREV_BODY, SUMS)


class Bump(unittest.TestCase):
    def tree(self, unreleased="Text.\n\n### Highlights\n\n- x\n"):
        root = Path(tempfile.mkdtemp())
        (root / "src-tauri/resources/licenses").mkdir(parents=True)
        (root / "package.json").write_text('{\n  "name": "rawtonic",\n  "version": "0.1.0",\n  "dependencies": {"a": "1"}\n}\n')
        (root / "package-lock.json").write_text(
            '{\n  "version": "0.1.0",\n  "packages": {\n    "": {\n      "version": "0.1.0"\n    },\n'
            '    "node_modules/x": {\n      "version": "0.1.0"\n    }\n  }\n}\n')
        (root / "src-tauri/tauri.conf.json").write_text('{\n  "version": "0.1.0"\n}\n')
        (root / "src-tauri/Cargo.toml").write_text(
            '[package]\nname = "rawtonic-app"\nversion = "0.1.0"\n\n[dependencies]\nx = { version = "0.1.0" }\n')
        for rel in ("THIRD_PARTY_NOTICES.md", "src-tauri/resources/licenses/THIRD_PARTY_NOTICES.md"):
            (root / rel).write_text("| rawtonic-app | 0.1.0 | AGPL-3.0-or-later |\n| rawtonic-cli | 0.1.0 | AGPL |\n")
        (root / "CHANGELOG.md").write_text(f"# Changelog\n\n## Unreleased\n\n{unreleased}\n## 0.1.0 — 2026-10-01\n\nOld.\n")
        return root

    def test_every_spot_and_the_changelog_heading(self):
        root = self.tree()
        edits = bump.bump(root, "0.2.0", "2026-11-02")["edits"]
        self.assertIn('"version": "0.2.0"', edits["package.json"])
        lock = edits["package-lock.json"]
        self.assertEqual(lock.count('"version": "0.2.0"'), 2)
        self.assertEqual(lock.count('"version": "0.1.0"'), 1)
        self.assertIn('version = "0.2.0"', edits["src-tauri/Cargo.toml"])
        self.assertIn('x = { version = "0.1.0" }', edits["src-tauri/Cargo.toml"])
        self.assertIn("| rawtonic-app | 0.2.0 |", edits["THIRD_PARTY_NOTICES.md"])
        self.assertIn("| rawtonic-cli | 0.1.0 |", edits["THIRD_PARTY_NOTICES.md"])
        self.assertTrue(edits["CHANGELOG.md"].startswith(
            "# Changelog\n\n## Unreleased\n\n## 0.2.0 — 2026-11-02\n\nText.\n\n### Highlights\n\n- x\n\n## 0.1.0 — "))

    def test_bump_collects_fragments_in_ticket_order_and_consumes_them(self):
        root = self.tree()
        folder = root / "changelog.d"
        folder.mkdir()
        (folder / "Z2.md").write_text("### Highlights\n\n- Later.\n")
        (folder / "A1.md").write_text("### Highlights\n\n- Earlier.\n")
        (folder / "B1.md").write_text("### Fixes\n\n- Fixed.\n")
        subprocess.run([sys.executable, bump.__file__, "0.2.0", "2026-11-02",
                        "--root", str(root)], check=True, capture_output=True, text=True)
        log = (root / "CHANGELOG.md").read_text()
        self.assertIn("Text.\n\n### Highlights\n\n- x\n\n- Earlier.\n\n- Later.\n\n### Fixes\n\n- Fixed.", log)
        self.assertEqual(list(folder.iterdir()), [])

    def test_joint_release_replays_committed_fragments_before_allowing_deletions(self):
        root = self.tree()
        folder = root / "changelog.d"
        folder.mkdir()
        paths = ["changelog.d/A.md", "changelog.d/B.md"]
        for path in paths:
            (root / path).write_text("### Fixes\n\n- Same text.\n")
        other = root / "unrelated"
        other.touch()

        def git(*args):
            subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
                            "-c", "commit.gpgsign=false", *args], cwd=root, check=True, capture_output=True)

        git("init")
        git("add", ".")
        git("commit", "-m", "base")
        git("update-ref", "refs/remotes/origin/main", "HEAD")
        intro = root / "intro file"
        intro.write_text("Prepared intro.\n")
        cmd = [sys.executable, bump.__file__, "0.2.0", "2026-11-02", "--root", str(root), "--intro", str(intro)]
        subprocess.run(cmd, check=True, capture_output=True)
        git("commit", "-am", "release")
        log = root / "CHANGELOG.md"
        self.assertIn("Prepared intro.\n\nText.", log.read_text())
        result = subprocess.run([*cmd, "--verify"], check=True, capture_output=True, text=True)
        self.assertEqual(result.stdout.splitlines(), paths)
        other.unlink()
        git("commit", "-am", "foreign deletion")
        with self.assertRaisesRegex(ValueError, "unrelated"):
            bump.verify(root, "0.2.0", "2026-11-02", "Prepared intro.")
        other.touch()
        git("add", "unrelated")
        log.write_text(log.read_text().replace("- Same text.", "", 1))
        git("commit", "-am", "one missing bullet")
        with self.assertRaisesRegex(ValueError, "CHANGELOG"):
            bump.verify(root, "0.2.0", "2026-11-02", "Prepared intro.")

    def test_intro_cannot_add_a_release_heading(self):
        with self.assertRaisesRegex(ValueError, "headings"):
            bump.bump(self.tree(), "0.2.0", "2026-11-02", "Hello\n## 9.0")

    def test_fragments_can_supply_the_whole_unreleased_section(self):
        root = self.tree(unreleased="")
        folder = root / "changelog.d"
        folder.mkdir()
        (folder / "A1.md").write_text("### Fixes\n\n- Fixed.\n")
        self.assertIn("- Fixed.", bump.bump(root, "0.2.0", "2026-11-02")["edits"]["CHANGELOG.md"])

    def test_empty_unreleased_fails(self):
        with self.assertRaisesRegex(ValueError, "empty"):
            bump.bump(self.tree(unreleased=""), "0.2.0", "2026-11-02")

    def test_same_version_fails(self):
        with self.assertRaisesRegex(ValueError, "already"):
            bump.bump(self.tree(), "0.1.0", "2026-11-02")


def png(width, height, pixel):
    raw = b"".join(b"\x00" + b"".join(bytes(pixel(x, y)) for x in range(width)) for y in range(height))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


class Frame(unittest.TestCase):
    def test_a_flat_viewer_is_blank(self):
        self.assertFalse(gui_smoke.viewer_stats(png(200, 120, lambda x, y: (40, 40, 40)))["ok"])

    def test_a_picture_is_not_blank(self):
        stats = gui_smoke.viewer_stats(png(200, 120, lambda x, y: ((x * 7) % 256, (y * 5) % 256, (x * y) % 256)))
        self.assertTrue(stats["ok"], stats)


# A throwaway test key's public half and its signature (`tauri signer sign
# --app-version 0.2.0`) of PACKAGE; the private half was never kept.
TEST_PUBLIC = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEQwRUEwNzIxNzI2NzQ5MzYKUldRMlNXZHlJUWZxMEtSUUNjSHlyR1FaK0NRekVoYytlZXFucjdNTmVxR1BxOEZrUlZaSjhXeFcK"
PACKAGE = b"Rawtonic update package test bytes\n"
PACKAGE_SIG = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRMlNXZHlJUWZxMEUrOEUrb3UreTNiYVBKR1loNnpuSHQ2K0VvdzhyUFZ5UEttZHB6UHppUFdGN0tqQ0xKRXA4YzRBVVpRMXROZXVFK3R0aDR3dEo4M3k0Z210R1lROXc0PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk1MDM2ODM1CWZpbGU6cGtnLmJpbgl2ZXJzaW9uOjAuMi4wCjA1cmU1MnhqWTVBaHZYaS9kY3pJSzQ3WEZjcTVRdFhJRUx5QXpNRlMrcGU3Ung3bXNka0VSR1RjblVKTU5qTTNURjJXalRtczl2cXlPb0t4SG9NN0JBPT0K"
BASE = "https://github.com/rawtonic-app/rawtonic/releases/download/v0.2.0/"


class UpdaterManifest(unittest.TestCase):
    def test_rfc8032_vector(self):
        public = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
        signature = bytes.fromhex(
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b"
        )
        self.assertTrue(updater_manifest.ed25519_verify(public, b"", signature))
        self.assertFalse(updater_manifest.ed25519_verify(public, b"x", signature))

    def test_tauri_signature_checks(self):
        check = updater_manifest.check_signature
        self.assertIsNone(check(PACKAGE, PACKAGE_SIG, TEST_PUBLIC, "0.2.0"))
        self.assertIn("does not match", check(PACKAGE + b"x", PACKAGE_SIG, TEST_PUBLIC, "0.2.0"))
        self.assertIn("version", check(PACKAGE, PACKAGE_SIG, TEST_PUBLIC, "0.2.1"))
        other = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE0MzNCOEI1RjE5MkExRTAKUldUZ29aTHh0Ymd6cExLbEdCU2thUmJzQkRtSEhNeEZTdFlPNVRuZ291YkdXSnFWaHQ4OFoya3cK"
        self.assertIn("another key", check(PACKAGE, PACKAGE_SIG, other, "0.2.0"))

    def run_tool(self, *argv):
        old = sys.argv
        sys.argv = ["updater_manifest.py", *argv]
        try:
            updater_manifest.main()
        finally:
            sys.argv = old

    def test_make_then_verify_against_the_release_files(self):
        with tempfile.TemporaryDirectory() as d:
            Path(d, "pkg.bin").write_bytes(PACKAGE)
            Path(d, "pkg.bin.sig").write_text(PACKAGE_SIG)
            manifest = str(Path(d, "latest.json"))
            self.run_tool("make", "--version", "0.2.0", "--base-url", BASE, "--pub-date", "2026-11-18T00:00:00Z",
                          "--notes", "n", "--sig-dir", d, "--out", manifest, "linux-x86_64-appimage=pkg.bin")
            verify = ["verify", "--manifest", manifest, "--pubkey", TEST_PUBLIC, "--version", "0.2.0",
                      "--base-url", BASE, "--dir", d]
            self.run_tool(*verify, "--expect", "linux-x86_64-appimage")
            Path(d, "names.txt").write_text("pkg.bin\nlatest.json\n")
            self.run_tool(*verify, "--names", str(Path(d, "names.txt")))
            for extra in (["--expect", "windows-x86_64-nsis"], ["--names", str(Path(d, "pkg.bin.sig"))]):
                with self.assertRaises(SystemExit):
                    self.run_tool(*verify, *extra)
            with self.assertRaises(SystemExit):
                self.run_tool(*verify[:-2], "--base-url", BASE.replace("v0.2.0", "v0.1.0"), "--dir", d)

# alpha.18 as published: its SHA256SUMS.txt, the asset sizes GitHub reports,
# and the release.json facts the website carried (filled by hand then).
A18 = "0.1.0-alpha.18"
A18_SUMS = """db69717018fcacc5bb5cf02de8ab14faaf31771d06f531c54296d62c3ba4d6d6  Rawtonic_0.1.0-alpha.18_aarch64.app.tar.gz
110f66e25c43a41567a27fd9961724468a8ba72c41e1e3415b4f7703c7163656  Rawtonic_0.1.0-alpha.18_aarch64.dmg
094cd6c16504d49289c625d9bff4ec4b026e4df2ecf33de782343b4328866633  Rawtonic_0.1.0-alpha.18_amd64.AppImage
7bc62e26fbbf881a6c436a5ce8412176992e014077b3ad3563a7b9ac19b31602  Rawtonic_0.1.0-alpha.18_amd64.AppImage.zsync
8e64dee150cd5ce4a05c1373661ed16ea188fee831b0ca0a07fddf23eece5243  Rawtonic_0.1.0-alpha.18_x64-portable.zip
a9ff4c8a1363dad2edef99429b9606aafc2d339e3e82b61a3c6353fb11eea5f5  Rawtonic_0.1.0-alpha.18_x64-setup.exe
5b713f3d9ca3cb7185853e169b1675ece1d3d094259d6a3eef02735cece7c8be  Rawtonic_0.1.0-alpha.18_x64.msi
ff051c1723ce13ddea2176a4fbafb13ef79008b07cb77be2961bdcdb2b9213a9  Rawtonic_0.1.0-alpha.18_x86_64.app.tar.gz
6a9c091b5e63792d96368cbd77be8a7a14dfac300a739b0eb16093a8a445fd68  Rawtonic_0.1.0-alpha.18_x86_64.dmg
70fdf38898af831c69b25220d6031ba4780832c5b97f382f40c223184272dddc  SHA256SUMS-windows.txt
31a07c75cdeb7ddddf4efdd8570cf040e7a20fcd84ceede25d28a388e4721661  latest.json
5df9e774eb4ab6087a193afff84dcafe9f666e3443fe29e73e6779f659ff7f28  libgphoto2-2.5.34.tar.bz2
2ef1067c16c97db930fd740cc9bc3d3ba9a583804ae5ac42cc3e8719e49e191e  libtool-2.6.2.tar.xz
fea36f34f9156400209595e300840767ab1a385ede1dc7ee893015aea9c6dbaf  libusb-1.0.30.tar.bz2
"""
A18_SIZES = {
    "latest.json": 2819,
    "libgphoto2-2.5.34.tar.bz2": 8802205,
    "libtool-2.6.2.tar.xz": 1093564,
    "libusb-1.0.30.tar.bz2": 656112,
    "Rawtonic_0.1.0-alpha.18_aarch64.app.tar.gz": 43818716,
    "Rawtonic_0.1.0-alpha.18_aarch64.dmg": 43838391,
    "Rawtonic_0.1.0-alpha.18_amd64.AppImage": 139860472,
    "Rawtonic_0.1.0-alpha.18_amd64.AppImage.zsync": 239270,
    "Rawtonic_0.1.0-alpha.18_x64-portable.zip": 60111169,
    "Rawtonic_0.1.0-alpha.18_x64-setup.exe": 40931322,
    "Rawtonic_0.1.0-alpha.18_x64.msi": 58628773,
    "Rawtonic_0.1.0-alpha.18_x86_64.app.tar.gz": 50978829,
    "Rawtonic_0.1.0-alpha.18_x86_64.dmg": 50891141,
    "SHA256SUMS-windows.txt": 309,
}
A18_SITE = {
    "mac": ("Rawtonic_0.1.0-alpha.18_aarch64.dmg", "42 MiB", "110f66e25c43a41567a27fd9961724468a8ba72c41e1e3415b4f7703c7163656"),
    "macIntel": ("Rawtonic_0.1.0-alpha.18_x86_64.dmg", "49 MiB", "6a9c091b5e63792d96368cbd77be8a7a14dfac300a739b0eb16093a8a445fd68"),
    "linux": ("Rawtonic_0.1.0-alpha.18_amd64.AppImage", "133 MiB", "094cd6c16504d49289c625d9bff4ec4b026e4df2ecf33de782343b4328866633"),
    "windows": ("Rawtonic_0.1.0-alpha.18_x64.msi", "56 MiB", "5b713f3d9ca3cb7185853e169b1675ece1d3d094259d6a3eef02735cece7c8be"),
}
A18_OTHER = {
    "libgphoto2-2.5.34.tar.bz2": "8 MiB", "libtool-2.6.2.tar.xz": "1 MiB", "libusb-1.0.30.tar.bz2": "1 MiB",
    "Rawtonic_0.1.0-alpha.18_amd64.AppImage.zsync": "0 MiB", "Rawtonic_0.1.0-alpha.18_x64-portable.zip": "57 MiB",
    "Rawtonic_0.1.0-alpha.18_x64-setup.exe": "39 MiB", "Rawtonic_0.1.0-alpha.18_aarch64.app.tar.gz": "42 MiB",
    "Rawtonic_0.1.0-alpha.18_x86_64.app.tar.gz": "49 MiB", "latest.json": "0 MiB", "SHA256SUMS-windows.txt": "0 MiB",
    "SHA256SUMS.txt": "0 MiB",
}
A18_CHANGELOG = "# Changelog\n\n## Unreleased\n\n## 0.1.0-alpha.18 — 2026-11-19\n\nText.\n\n## 0.1.0-alpha.17 — 2026-11-17\n"


def a18_assets(d):
    """The alpha.18 assets as sparse files of their real sizes, with the real sums file."""
    for name, size in A18_SIZES.items():
        with open(Path(d, name), "wb") as f:
            f.truncate(size)
    Path(d, "SHA256SUMS.txt").write_text(A18_SUMS)


class Website(unittest.TestCase):
    def test_facts_match_what_the_site_carried_for_alpha_18(self):
        with tempfile.TemporaryDirectory() as d:
            a18_assets(d)
            f = website.facts(A18, A18_CHANGELOG, d)
        self.assertEqual((f["version"], f["date"], f["dateText"], f["tag"]),
                         (A18, "2026-11-19", "19 November 2026", "v0.1.0-alpha.18"))
        for key, (name, size, sha) in A18_SITE.items():
            self.assertEqual(f[key], {"file": name, "size": size, "sha256": sha}, key)
        self.assertEqual({o["file"]: o["size"] for o in f["otherAssets"]}, A18_OTHER)
        self.assertEqual(f["otherAssets"][-1], {"file": "SHA256SUMS.txt", "size": "0 MiB",
                         "sha256": "4f0ac247e2fca9f3c54c2b44fa6590f1737aef3cda5d9ef8a1580771bc58320c"})
        sums = dict(line.split("  ")[::-1] for line in A18_SUMS.splitlines())
        for o in f["otherAssets"][:-1]:
            self.assertEqual(o["sha256"], sums[o["file"]])

    def test_mib_rounds_half_up(self):
        mib = 1024 * 1024
        self.assertEqual([website.mib(n) for n in (0, mib // 2 - 1, mib // 2, 43838391, 139860472)],
                         ["0 MiB", "0 MiB", "1 MiB", "42 MiB", "133 MiB"])

    def test_write_keeps_whats_new_and_drops_the_old_name(self):
        with tempfile.TemporaryDirectory() as d:
            a18_assets(d)
            Path(d, "CHANGELOG.md").write_text(A18_CHANGELOG)
            rj = Path(d, "release.json")
            whats_new = {"version": A18, "en": {"summary": "s"}, "de": {"summary": "z"}}
            rj.write_text(json.dumps({"_comment": "c", "version": "0.1.0-alpha.17", "name": "Old title",
                                      "date": "2026-11-17", "whatsNew": whats_new}))
            argv = ["write", "--version", A18, "--changelog", str(Path(d, "CHANGELOG.md")), "--assets", d,
                    "--release-json", str(rj)]
            self.assertEqual(website.main(argv), 0)
            out = json.loads(rj.read_text())
            self.assertEqual(list(out)[:3], ["_comment", "version", "date"])
            self.assertNotIn("name", out)
            self.assertEqual(out["whatsNew"], whats_new)
            self.assertEqual(out["windows"]["file"], "Rawtonic_0.1.0-alpha.18_x64.msi")
            # A What's new of the previous release: the facts are written, the stage fails.
            out["whatsNew"]["version"] = "0.1.0-alpha.17"
            rj.write_text(json.dumps(out))
            self.assertEqual(website.main(argv), 1)
            self.assertEqual(json.loads(rj.read_text())["version"], A18)
            del out["whatsNew"]["de"]
            out["whatsNew"]["version"] = A18
            rj.write_text(json.dumps(out))
            self.assertEqual(website.main(argv), 1)

    def test_facts_refuse_a_missing_download_or_heading(self):
        with tempfile.TemporaryDirectory() as d:
            a18_assets(d)
            with self.assertRaisesRegex(ValueError, "no '## 0.1.0-alpha.18 — YYYY-MM-DD'"):
                website.facts(A18, "## 0.1.0-alpha.18 — soon\n", d)
            Path(d, "Rawtonic_0.1.0-alpha.18_x64.msi").unlink()
            with self.assertRaisesRegex(ValueError, "x64.msi, which is not in"):
                website.facts(A18, A18_CHANGELOG, d)
            Path(d, "SHA256SUMS.txt").write_text("".join(l + "\n" for l in A18_SUMS.splitlines() if "x64.msi" not in l))
            with self.assertRaisesRegex(ValueError, "has no Rawtonic_0.1.0-alpha.18_x64.msi"):
                website.facts(A18, A18_CHANGELOG, d)

    def page(self, version, heading):
        links = "".join(f'<a href="https://github.com/rawtonic-app/rawtonic/releases/download/v{version}/{n}">'
                        for n in website.main_files(version).values())
        return (f'<p>Rawtonic {version} · …</p><h2 class="head" id="new-title">{heading}</h2>{links}')

    def test_page_shows_the_version_in_facts_and_heading(self):
        self.assertEqual(website.page_problems(self.page(A18, "New in alpha.18."), A18, "en"), [])
        self.assertEqual(website.page_problems(self.page(A18, "Neu in alpha.18."), A18, "de"), [])
        # The live page still said "New in alpha.17.1." after alpha.18 was deployed (2026-11-19).
        stale = website.page_problems(self.page(A18, "New in alpha.17.1."), A18, "en")
        self.assertEqual(len(stale), 1)
        self.assertIn("'New in alpha.17.1.'", stale[0])
        # alpha.18 is not alpha.1 (no prefix match), and old download links are found.
        old = website.page_problems(self.page("0.1.0-alpha.17", "New in alpha.18."), A18, "en")
        self.assertEqual(sum("/download/v0.1.0-alpha.17/" in p for p in old), 4, old)
        self.assertEqual(sum("no download link" in p for p in old), 4, old)
        self.assertTrue(website.page_problems(self.page(A18, "New in alpha.18."), "0.1.0-alpha.1", "en"))
        self.assertIn("no What's new heading", website.page_problems("<p>Rawtonic</p>", A18, "en")[0])

    def test_page_links_must_all_lead_to_this_release(self):
        page = self.page(A18, "New in alpha.18.")
        # A visible button left at the previous release fails, even with V's links elsewhere.
        old = '<a class="btn" href="https://github.com/rawtonic-app/rawtonic/releases/download/v0.1.0-alpha.17/Rawtonic_0.1.0-alpha.17_aarch64.dmg">'
        problems = website.page_problems(page + old, A18, "en")
        self.assertEqual(len(problems), 1, problems)
        self.assertIn("leads to https://github.com/rawtonic-app/rawtonic/releases/download/v0.1.0-alpha.17/", problems[0])
        # The clickable href counts, not a data-href beside it; another repository's file is not this release's.
        url = f"https://github.com/rawtonic-app/rawtonic/releases/download/v{A18}/Rawtonic_{A18}_aarch64.dmg"
        stale_href = page + f'<a href="{old[old.index("https"):-2]}" data-href="{url}">'
        self.assertEqual(len(website.page_problems(stale_href, A18, "en")), 1)
        fork = page.replace("github.com/rawtonic-app/rawtonic/", "github.com/someone/rawtonic/", 1)
        self.assertEqual(len(website.page_problems(fork, A18, "en")), 2)
        # V's links only in a comment or a script do not count.
        hidden = website.page_problems(f"<!-- {page} -->", A18, "en") + website.page_problems(f"<script>{page}</script>", A18, "en")
        self.assertEqual(sum("no download link" in p for p in hidden), 8)

    def test_whats_new_check_for_another_version(self):
        rel = {"version": "0.1.0-alpha.17", "whatsNew": {"version": A18, "en": {}, "de": {}}}
        self.assertEqual(website.whats_new_problems(rel, A18), [])
        self.assertTrue(website.whats_new_problems(rel))
        self.assertTrue(website.whats_new_problems({"version": A18}, A18))

    def test_draft_files_must_be_the_tested_ones(self):
        with tempfile.TemporaryDirectory() as d:
            a18_assets(d)
            sums = website.sums_of(d)
        listing = [{"name": n, "digest": f"sha256:{h}"} for n, h in sums.items()]
        self.assertEqual(website.assets_problems(listing, sums), [])
        # An installer replaced during review, a file added, a file missing.
        changed = [dict(a, digest="sha256:" + "0" * 64) if a["name"].endswith("x64.msi") else a for a in listing]
        self.assertIn("x64.msi on GitHub is sha256:000", website.assets_problems(changed, sums)[0])
        self.assertIn("not tested", website.assets_problems(listing + [{"name": "extra.zip", "digest": "sha256:1"}], sums)[0])
        self.assertIn("lacks latest.json", website.assets_problems([a for a in listing if a["name"] != "latest.json"], sums)[0])
        self.assertIn("without a digest", website.assets_problems([dict(a, digest=None) for a in listing], sums)[0])

    def test_manifest(self):
        self.assertEqual(website.manifest_problems(json.dumps({"version": A18, "platforms": {"x": {}}}), A18), [])
        self.assertTrue(website.manifest_problems(json.dumps({"version": "0.1.0-alpha.17", "platforms": {"x": {}}}), A18))
        self.assertTrue(website.manifest_problems("<html>Not Found</html>", A18))


DEVELOP_TSX = """export function Develop() {
  return (
    <>
      <ToolGroup
        key="exposure"
        title="Exposure"
        label={t('x')}
      >
        <Slider name="exposure" />
      </ToolGroup>
      <ToolGroup title="Lens correction" label={t('y')}>
        <ToolGroup key="inner" title="Inner">
          <Slider name="distortion" />
        </ToolGroup>
        <Slider name="vignetting" />
      </ToolGroup>
      <ToolGroup key="grain" title="Grain">
        <Slider name="grain" />
      </ToolGroup>
    </>
  );
}
"""


def page(tool, lang, text="Text."):
    return (f'<!--page {{"path": "/{"de/" if lang == "de" else ""}docs/p/", "title": "P", "description": "D", '
            f'"docs": {{"section": "basics", "order": 1, "tool": "{tool}", "nav": "P"}}}} -->\n<p>{text}</p>\n')


class DocsCheck(unittest.TestCase):
    def test_tool_groups_nested_and_by_title(self):
        groups = docs_check.tool_groups(DEVELOP_TSX)
        self.assertEqual({g[2] for g in groups}, {"exposure", "lensCorrection", "inner", "grain"})
        at = lambda n: max((g for g in groups if g[0] <= n <= g[1]), key=lambda g: g[0])[2]  # noqa: E731
        lines = DEVELOP_TSX.split("\n")
        self.assertEqual(at(lines.index('        <Slider name="exposure" />') + 1), "exposure")
        self.assertEqual(at(lines.index('          <Slider name="distortion" />') + 1), "inner")
        self.assertEqual(at(lines.index('        <Slider name="vignetting" />') + 1), "lensCorrection")

    def test_changed_lines_and_terms(self):
        diff = "--- a/a.tsx\n+++ b/a.tsx\n@@ -3,0 +4,2 @@\n+x\n+y\n@@ -9 +10 @@\n-z\n+w\n@@ -20,2 +21,0 @@\n-gone\n-gone\n"
        self.assertEqual(docs_check.changed_lines(diff), {"a.tsx": ([9, 20, 21], [4, 5, 10])})
        self.assertEqual(docs_check.changed_lines("--- a/b.tsx\n+++ /dev/null\n@@ -1,2 +0,0 @@\n"), {"b.tsx": ([1, 2], [])})
        section = "\n- **Exports** are faster.\n- The Export dialog\n  remembers.\n- AI Denoise is quicker.\n- Highly shadowed.\n"
        self.assertEqual(len(docs_check.term_hits(section, ["Export"])), 1)
        self.assertEqual(docs_check.term_hits(section, ["AI Denoise"]), ["- AI Denoise is quicker."])
        self.assertEqual(docs_check.term_hits(section, ["Shadows"]), [])
        log = "# Changelog\n\n## Unreleased\n\n- new\n\n## 1.1.0 — 2026-01-02\n\n- this\n\n## 1.0.0 — 2026-01-01\n\n- old\n"
        self.assertEqual(docs_check.bullets(docs_check.changelog_section(log, "1.1.0")), ["- this"])
        self.assertEqual(docs_check.bullets(docs_check.changelog_section(log, "1.2.0")), ["- new"])

    def test_front_matter_also_keys(self):
        fm = docs_check.front_matter('<!--page {"docs": {"tool": "color", "also": ["whiteBalance"]}} -->')
        self.assertEqual(fm["docs"]["also"], ["whiteBalance"])
        self.assertTrue(docs_check.covers("whiteBalance", "whiteBalance"))

    def repos(self, d):
        """An app repo (tag v1.0.0, then a change in the exposure group and a CHANGELOG
        bullet naming AI Denoise) and a website repo (pages for exposure and
        noiseReduction.aiDenoise before the 1.0.0 release, a docs branch after it)."""
        env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid",
                   GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.invalid")

        def run(repo, *args):
            subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, env=env)

        def write(repo, files, msg):
            for name, text in files.items():
                Path(repo, name).parent.mkdir(parents=True, exist_ok=True)
                Path(repo, name).write_text(text)
            run(repo, "add", "-A")
            run(repo, "commit", "-q", "-m", msg)

        app, site = Path(d, "app"), Path(d, "site")
        for r in (app, site):
            r.mkdir()
            run(r, "init", "-q", "-b", "main")
        write(app, {"src/components/studio/StudioDevelop.tsx": DEVELOP_TSX, "CHANGELOG.md": "## 1.0.0 — 2026-01-01\n\n- old\n"}, "one")
        run(app, "tag", "v1.0.0")
        write(app, {"src/components/studio/StudioDevelop.tsx": DEVELOP_TSX.replace('name="exposure"', 'name="exposure2"'),
                    "CHANGELOG.md": "## 1.1.0 — 2026-01-02\n\n- AI Denoise is faster.\n\n## 1.0.0 — 2026-01-01\n\n- old\n"}, "two")
        write(site, {"pages/docs/basic-tone.html": page("exposure", "en"), "pages/de/docs/basic-tone.html": page("exposure", "de"),
                     "pages/docs/ai-denoise.html": page("noiseReduction.aiDenoise", "en"),
                     "pages/de/docs/ai-denoise.html": page("noiseReduction.aiDenoise", "de")}, "pages")
        write(site, {"release.json": "{}"}, "Merge release-1.0.0: 1.0.0")
        run(site, "switch", "-q", "-c", "docs-2")
        return app, site, run, write

    def check(self, app, site, *extra):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = docs_check.main(["--app", str(app), "--prev-tag", "v1.0.0", "--head", "HEAD", "--version", "1.1.0",
                                  "--website", str(site), "--site-ref", "docs-2", "--site-ref", "main", *extra])
        return rc, out.getvalue()

    def test_preview_reads_only_committed_fragments_and_keeps_unpublished_sections(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            run(site, "update-ref", "refs/remotes/origin/main", "main")
            log = "## Unreleased\n\nIntroduction.\n\n" + (app / "CHANGELOG.md").read_text()
            write(app, {"CHANGELOG.md": log, "changelog.d/Z.md": "### Fixes\n\n- Last.",
                        "changelog.d/A.md": "### Fixes\n\n- Shadows and Whites."}, "next")
            (app / "changelog.d/Z.md").write_text("uncommitted")
            write(site, {"pages/docs/basic-tone.html": page("exposure", "en", "New.")}, "English only")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                preview.preview(app, "HEAD", "v1.0.0", site)
            report = out.getvalue()
            self.assertIn("Pending changelog (2 fragments)", report)
            self.assertLess(report.index("    - Shadows"), report.index("    - Last."))
            self.assertIn("CHANGELOG: Shadows and Whites.", report)
            self.assertIn("exposure: NOT updated: de pages/de/docs/basic-tone.html", report)
            self.assertIn("Included docs-2", report)
            self.assertIn("CHANGELOG: AI Denoise is faster.", report)
            self.assertNotIn("- old", report)
            self.assertEqual((app / "CHANGELOG.md").read_text(), log)
            self.assertEqual((app / "changelog.d/Z.md").read_text(), "uncommitted")

    def test_preview_empty_and_invalid_fragments(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            run(site, "update-ref", "refs/remotes/origin/main", "main")
            write(app, {"CHANGELOG.md": "## Unreleased\n\n## 1.0.0 — 2026-01-01\n"}, "empty")
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                preview.preview(app, "HEAD", "v1.0.0", site)
            self.assertIn("No pending entries.", out.getvalue())
            write(app, {"changelog.d/B.md": "bad"}, "invalid fragment")
            with self.assertRaisesRegex(ValueError, "changelog.d/B.md"):
                preview.preview(app, "HEAD", "v1.0.0", site)

    def test_changed_tools_need_their_pages_updated_in_both_languages(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            rc, out = self.check(app, site)
            self.assertEqual(rc, 1, out)
            self.assertIn("exposure: NOT updated: en pages/docs/basic-tone.html, de pages/de/docs/basic-tone.html", out)
            self.assertIn("noiseReduction.aiDenoise: NOT updated", out)
            self.assertIn("CHANGELOG: AI Denoise is faster.", out)
            self.assertNotIn("grain", out)
            write(site, {"pages/docs/basic-tone.html": page("exposure", "en", "New."),
                         "pages/docs/ai-denoise.html": page("noiseReduction.aiDenoise", "en", "New."),
                         "pages/de/docs/ai-denoise.html": page("noiseReduction.aiDenoise", "de", "Neu.")}, "docs")
            rc, out = self.check(app, site)
            self.assertEqual(rc, 1, out)
            self.assertIn("exposure: NOT updated: de pages/de/docs/basic-tone.html", out)
            self.assertIn("noiseReduction.aiDenoise: updated", out)
            rc, out = self.check(app, site, "--reviewed", "only a wording change")
            self.assertEqual(rc, 0, out)
            self.assertIn("reviewed: only a wording change", out)
            write(site, {"pages/de/docs/basic-tone.html": page("exposure", "de", "Neu.")}, "de")
            rc, out = self.check(app, site)
            self.assertEqual(rc, 0, out)
            self.assertIn("every changed tool with a page has its page updated", out)

    def test_a_removed_group_and_a_reverted_page_edit(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            write(site, {"pages/docs/basic-tone.html": page("exposure", "en", "New."),
                         "pages/de/docs/basic-tone.html": page("exposure", "de", "Neu.")}, "docs")
            write(site, {"pages/docs/basic-tone.html": page("exposure", "en"),
                         "pages/de/docs/basic-tone.html": page("exposure", "de")}, "revert")
            rc, out = self.check(app, site, "--reviewed", "r")
            self.assertIn("exposure: NOT updated: en", out)
            tsx = Path(app, "src/components/studio/StudioDevelop.tsx")
            text = tsx.read_text()
            start = text.index('      <ToolGroup key="grain"')
            end = text.index("</ToolGroup>", start) + len("</ToolGroup>\n")
            write(app, {tsx.relative_to(app).as_posix(): text[:start] + text[end:]}, "no grain")
            self.assertIn("grain", docs_check.groups_changed(app, "v1.0.0", "HEAD"))

    def test_docs_branches_local_or_origin(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            write(site, {"a.txt": "a"}, "docs work")
            local = subprocess.run(["git", "-C", str(site), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
            run(site, "switch", "-q", "main")
            run(site, "update-ref", "refs/remotes/origin/main", "main")
            run(site, "update-ref", "refs/remotes/origin/docs-2", "main")
            run(site, "update-ref", "refs/remotes/origin/docs-old", "main")
            # docs-2: local is newer than origin; docs-old is in origin/main.
            self.assertEqual(docs_check.docs_branches(site, []), [("docs-2", local)])
            self.assertEqual(docs_check.docs_branches(site, ["none"]), [])
            run(site, "switch", "-q", "-c", "docs-3")
            write(site, {"b.txt": "b"}, "other")
            run(site, "update-ref", "refs/remotes/origin/docs-3", local)
            with self.assertRaises(SystemExit) as e:
                docs_check.docs_branches(site, ["docs-3"])
            self.assertIn("differs locally and on origin", str(e.exception))
            with self.assertRaises(SystemExit):
                docs_check.docs_branches(site, ["docs-9"])

    def test_a_tool_without_a_page_is_listed_not_failed(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            tsx = Path(app, "src/components/studio/StudioDevelop.tsx")
            write(app, {tsx.relative_to(app).as_posix(): tsx.read_text().replace('name="grain"', 'name="grain2"')}, "grain")
            rc, out = self.check(app, site, "--reviewed", "r")
            self.assertEqual(rc, 0, out)
            self.assertIn("grain: no docs page", out)

    def test_without_the_previous_release_on_the_website_it_fails(self):
        with tempfile.TemporaryDirectory() as d:
            app, site, run, write = self.repos(d)
            with self.assertRaises(SystemExit) as e:
                docs_check.site_base(site, "1.0")
            self.assertIn("no website commit of the previous release 1.0", str(e.exception))


class DocsShotsCacheTests(unittest.TestCase):
    qa_id = "cc.rawtonic.qa.test"
    production_id = "cc.rawtonic.editor"
    cache_name = "com.apple.e5rt.e5bundlecache"

    def run_stage(self, folder, identifier, *, capture_fails=False, symlink=False, min_free="0"):
        release = Path(__file__).resolve().parents[1] / "release.sh"
        work = folder / "work" / "0.1.0-alpha.99"
        state = work / "state"
        state.mkdir(parents=True)
        for marker in ("qa-app.ok", "docs.ok", "docs-branches"):
            (state / marker).touch()
        website = folder / "website"
        (website / "scripts").mkdir(parents=True)
        (website / "scripts/build.mjs").touch()
        tools = folder / "bin"
        tools.mkdir()
        commands = {
            "defaults": f"echo {self.qa_id}\n",
            "git": "case \"$3\" in grep) echo '{{shot \"example\"';; esac\n",
            "python3": f"""if [[ "$1" == */docs-shots/capture.py ]]; then
    [ "$CAPTURE_FAILS" = 0 ] || exit 1
    printf '%s\\n' '{{"shots":[]}}' > "$TEST_WORK/docs-shots/result.json"
else
    exec "{sys.executable}" "$@"
fi
""",
        }
        for name, body in commands.items():
            command = tools / name
            command.write_text("#!/bin/bash\n" + body)
            command.chmod(0o755)
        caches = folder / "Library/Caches"
        for name in (self.production_id, "cc.rawtonic.qa.other", self.qa_id):
            if symlink and name == self.qa_id:
                (caches / name).symlink_to(caches / self.production_id, target_is_directory=True)
                continue
            cache = caches / name / self.cache_name
            cache.mkdir(parents=True)
            (cache / "compiled").touch()
            (cache.parent / "other-cache").touch()
        result = subprocess.run(
            ["bash", str(release), "--only", "docs-shots", work.name],
            env={**os.environ, "HOME": str(folder), "PATH": f"{tools}:{os.environ['PATH']}",
                 "RAWTONIC_RELEASE_ENV": str(folder / "unset.env"), "RAWTONIC_MIN_FREE_GB": min_free,
                 "RAWTONIC_RELEASE_WORK": str(work.parent), "RAWTONIC_WEBSITE_DIR": str(website),
                 "RAWTONIC_DOCS_DEMO": str(folder / "demo"), "RAWTONIC_QA_IDENTIFIER": identifier,
                 "CAPTURE_FAILS": str(int(capture_fails)), "TEST_WORK": str(work)},
            capture_output=True, text=True, check=False,
        )
        for name in (self.production_id, "cc.rawtonic.qa.other"):
            self.assertTrue((caches / name / self.cache_name / "compiled").is_file())
        self.assertTrue((caches / self.qa_id / "other-cache").is_file())
        return result, caches / self.qa_id / self.cache_name

    def test_cleanup_preserves_stage_result(self):
        for capture_fails in (False, True):
            with self.subTest(capture_fails=capture_fails), tempfile.TemporaryDirectory() as folder:
                result, cache = self.run_stage(Path(folder), self.qa_id, capture_fails=capture_fails)
                self.assertEqual(result.returncode, int(capture_fails), result.stdout + result.stderr)
                if capture_fails:
                    self.assertIn("QA app could not be run", result.stdout)
                self.assertFalse(cache.exists())

    def test_a_full_disk_stops_the_stage_before_it_starts(self):
        with tempfile.TemporaryDirectory() as folder:
            result, cache = self.run_stage(Path(folder), self.qa_id, min_free="999999")
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn("999999 GB needed", result.stdout)
            self.assertIn("not enough free disk space", result.stdout)
            self.assertTrue(cache.is_dir())

    def test_the_space_is_measured_with_the_lock_held(self):
        source = (Path(__file__).resolve().parents[1] / "release.sh").read_text()
        functions = source[source.index("space_guard() {"):source.index("# One command line on the Linux host")]
        with tempfile.TemporaryDirectory() as folder:
            lock = Path(folder, "lock")
            lock.write_text('#!/bin/bash\n[ "$2" = 0 ] || exit 9\nguard=$1; shift 2\nexec "$guard" "$LATER" "$@"\n')
            lock.chmod(0o755)
            for held, later, code in ((f"'{lock}'", "999999", 3), (f"'{lock}'", "0", 0), ("", "0", 0)):
                with self.subTest(held=held, later=later):
                    begun = Path(folder, "begun")
                    begun.unlink(missing_ok=True)
                    done = subprocess.run(
                        ["bash", "-c", f"set -u; LOCK=({held}); {functions}\nlocked touch \"$HOME/begun\""], capture_output=True, text=True,
                        env={**os.environ, "HOME": folder, "WORK": folder, "LATER": later, "RAWTONIC_MIN_FREE_GB": "0",
                             "REPO_ROOT": str(Path(__file__).resolve().parents[2])}, check=False)
                    self.assertEqual((done.returncode, begun.exists()), (code, code == 0), done.stderr)

    def test_refuses_unsafe_identifiers(self):
        for identifier in ("", self.production_id, "cc.rawtonic.qa/../cc.rawtonic.editor"):
            with self.subTest(identifier=identifier), tempfile.TemporaryDirectory() as folder:
                result, cache = self.run_stage(Path(folder), identifier)
                self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
                self.assertIn("RAWTONIC_QA_IDENTIFIER must be a QA identifier", result.stdout)
                self.assertTrue(cache.is_dir())

    def test_refuses_symlink_to_production_cache_parent(self):
        with tempfile.TemporaryDirectory() as folder:
            result, cache = self.run_stage(Path(folder), self.qa_id, symlink=True)
            self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
            self.assertIn("refusing to clear the Core ML cache through a symlink", result.stdout)
            self.assertTrue(cache.is_dir())


class GreenMain(unittest.TestCase):
    """release.sh asks for main's CI result before it turns the draft into a release."""

    def publish(self, ci_exit, speed_exit=0):
        text = (Path(__file__).resolve().parents[1] / "release.sh").read_text()
        functions = "".join(
            text[text.index(f"\n{name}() {{"):].split("\n}\n", 1)[0] + "\n}\n"
            for name in ("require_green_main", "st_publish"))
        with tempfile.TemporaryDirectory() as tmp:
            calls = Path(tmp, "calls")
            gate = Path(tmp, "scripts/speed-gate.sh")
            gate.parent.mkdir()
            gate.write_text(f'#!/bin/sh\necho "gate $*"\nexit {speed_exit}\n')
            gate.chmod(0o755)
            stubs = f'''
WORK={tmp}; TAG=v1; GH_REPO=o/r; SCRIPTS=s; ASSETS=a; REPO_ROOT={tmp}
need() {{ :; }}
sha() {{ echo abc; }}
fail() {{ echo "FAIL: $*"; exit 1; }}
remote_tag_commit() {{ grep -q PATCH {calls} && echo abc; return 0; }}
python3() {{ case $1 in */main_ci.py) echo "ci line"; return {ci_exit} ;; esac; }}
gh() {{
  echo "$*" >> {calls}
  case "$*" in
    *databaseId*) echo "7 true true abc" ;;
    *isDraft*) echo false ;;
  esac
}}
'''
            run = subprocess.run(["bash", "-c", stubs + functions + "st_publish"], capture_output=True, text=True)
            return run, calls.read_text()

    def test_red_or_unknown_main_publishes_nothing(self):
        for ci_exit in (1, 3):
            with self.subTest(ci_exit=ci_exit):
                run, calls = self.publish(ci_exit)
                self.assertEqual(run.returncode, 1, run.stdout + run.stderr)
                self.assertIn("ci line", run.stdout)
                self.assertNotIn("PATCH", calls)

    def test_a_draft_without_a_full_speed_pass_is_not_published(self):
        run, calls = self.publish(0, speed_exit=1)
        self.assertEqual(run.returncode, 1, run.stdout + run.stderr)
        self.assertIn("gate --full --passed abc", run.stdout)
        self.assertNotIn("PATCH", calls)

    def test_green_main_publishes(self):
        run, calls = self.publish(0)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        self.assertIn("PATCH", calls)


if __name__ == "__main__":
    unittest.main()
