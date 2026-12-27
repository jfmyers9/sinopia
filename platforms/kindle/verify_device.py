"""Exercise the staged launcher, fake FBInk CLI and ARM32 touch stream on the host."""
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from xml.etree import ElementTree

from device import verify_pw5
from verify import EPUB, PANELS, ROOT, desktop_page

HERE = Path(__file__).resolve().parent


def build():
    messages = subprocess.check_output([
        "cargo", "build", "--locked", "--offline", "--quiet", "-p", "sinopia-kindle",
        "--features", "filesystem", "--example", "kindle_device", "--message-format=json-render-diagnostics",
    ], cwd=ROOT, text=True)
    for message in map(json.loads, messages.splitlines()):
        if (message["reason"] == "compiler-artifact" and message["executable"]
                and message["target"]["name"] == "kindle_device"):
            return message["executable"]
    raise AssertionError("device example not compiled")


def event(kind, code, value, ms=0, stale=False):
    seconds = 1 if stale else int(time.time()) + 3600
    return struct.pack("<IIHHi", seconds, ms * 1000, kind, code, value)


def gesture(x, y, end=None, stale=False, multi=False):
    down = event(3, 57, 1, stale=stale) + event(3, 53, x) + event(3, 54, y) + event(0, 0, 0)
    if multi:
        down += event(3, 47, 1) + event(3, 57, 2) + event(0, 0, 0)
        down += event(3, 57, -1) + event(3, 47, 0)
    if end:
        down += event(3, 53, end[0]) + event(3, 54, end[1]) + event(0, 0, 0)
    return down + event(3, 57, -1) + event(0, 0, 0, 100)


def stage(root, binary, profile):
    # Validate the package without executing ARM code. The test runner
    # substitutes a fixture file for the event node before launching Rust.
    runner = root / "test runner"
    runner.write_text("""#!/bin/sh
set -eu
[ "$6" = /dev/input/event42 ]
exec "$1" "$2" "$3" "$4" "$5" "$PWD/events"
""")
    runner.chmod(0o755)
    fbink = root / "fake fbink"
    fbink.write_text("""#!/bin/sh
set -eu
if [ "$*" = '-e' ]; then
    echo "screenWidth=$W;screenHeight=$H;viewWidth=$W;viewHeight=$H;"
    exit 0
fi
[ "$*" = '-q -f -w -i -' ]
n=1
while [ -f "$frames/$n" ]; do n=$((n+1)); done
cat > "$frames/$n"
[ "$n" != "$fail" ]
""")
    fbink.chmod(0o755)
    arm = root / "header"
    arm.write_bytes(b"\x7fELF\x01\x01" + bytes(10) + b"\2\0\x28\0" + bytes(32))
    cmd = [sys.executable, HERE / "device/stage.py", arm, root / "out", profile,
           "--fbink", fbink, "--runner", runner, "--input", "/dev/input/event42"]
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)
    assert subprocess.run(cmd, capture_output=True).returncode != 0
    package = root / "out/extensions/sinopia"
    menu_path = ElementTree.parse(package / "config.xml").findtext("menus/menu")
    assert json.loads((package / menu_path).read_text())["items"][0]["action"] == "sh ./launch.sh"
    shutil.copyfile(binary, package / "kindle_device")
    shutil.copyfile(EPUB, package / "books/story.epub")
    return package


def verify(binary, profile, width, height, size):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        package = stage(root, binary, profile)
        state = package / "state"

        def run(case, events, *, ok=True, w=width, fail=0):
            frames = root / case
            frames.mkdir()
            (package / "events").write_bytes(events)
            result = subprocess.run(["sh", "./launch.sh"], cwd=package, timeout=30,
                                    capture_output=True, env={**os.environ, "W": str(w),
                                    "H": str(height), "frames": str(frames), "fail": str(fail)})
            assert (result.returncode == 0) == ok, (case, result.stderr)
            assert not (package / ".running").exists()
            assert not (state / "screen.pgm").exists()
            return [p.read_bytes() for p in sorted(frames.iterdir(), key=lambda p: int(p.name))]

        open_book = gesture(600, 250)
        turn = gesture(1100, 800)
        back = gesture(600, 30, (600, 700))
        assert run("wrong-screen", open_book, ok=False, w=height) == []
        assert not list(state.iterdir())
        assert len(run("lost-input", event(0, 3, 0), ok=False)) == 1
        assert len(run("short-input", b"bad", ok=False)) == 1
        rejected = run("rejected", open_book + turn, ok=False, fail=3)
        assert len(rejected) == 3 and not list(state.glob("*.position"))
        ignored = gesture(1100, 800, stale=True) + gesture(1100, 800, multi=True)
        frames = run("read", open_book + ignored + turn + back + back)
        assert len(frames) == 4
        for page in [1, 2]:
            expected = desktop_page(profile, "gray8", width * height, size, page)
            footer = width * 120
            assert frames[page][:-footer] == expected[:-footer]
            assert min(frames[page][-footer:]) == 0
        position, = state.glob("*.position")
        save = position.read_bytes()
        history = state / "statistics" / (position.stem + ".txt")
        assert int(history.read_text().split()[3], 16) == 1
        reopened = run("resume", open_book + back + back)
        assert len(reopened) == 3 and reopened[1] == frames[2]
        assert position.read_bytes() == save and int(history.read_text().split()[3], 16) == 1
        # At matching geometry, compare every pixel. A rejected change must
        # leave the default intact. A successful choice must survive restart.
        settings = gesture(1090, height - 70)
        toolbar = gesture(790, 755)
        assert len(run("failed-pref", settings + toolbar, ok=False, fail=3)) == 3
        assert not (state / "touch.txt").exists()
        plain = run("plain", settings + toolbar + back + open_book + back * 2)
        assert plain[4] == expected
        assert run("plain-resume", open_book + back * 2)[1] == expected
        assert len(run("reset-toolbar", settings + toolbar + back * 2)) == 4
        # The first word of the "tide table" link falls within the right
        # page-turn zone. Send its contact through the real evdev reader,
        # then use the top-edge gesture to dismiss, return and exit.
        shutil.copyfile(ROOT / "examples/northern-reach.epub",
                        package / "books/story.epub")
        marker = gesture(*{"pw5": (993, 205), "pw6": (1040, 216)}[profile])
        preview = run("note", open_book + marker + back * 3)
        assert len(preview) == 5 and preview[1] == preview[3] != preview[2]
        assert list(state.glob("*.position")) == [position]
        assert position.read_bytes() == save
        print(f"{profile} staged host: geometry, evdev, FBInk rejection, turn, exit, resume and note passed")


if __name__ == "__main__":
    reader = build()
    verify_pw5.verify(reader, desktop_page, gesture)
    for panel in PANELS:
        verify(reader, *panel)
