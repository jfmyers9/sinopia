"""Exercise both KMC entries with simulated Upstart, powerd and a padded display."""
from pathlib import Path
import os
import time
import shlex
import shutil
import subprocess
import tempfile
from zipfile import ZipFile

from .build_pw5 import pack


def executable(path, text):
    path.write_text("#!/bin/sh\nset -eu\n" + text)
    path.chmod(0o755)


def verify(binary, desktop_page, gesture):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        arm = root / "header"
        arm.write_bytes(b"\x7fELF\x01\x01" + bytes(10) + b"\2\0\x28\0" + bytes(32))
        archive = root / "Sinopia-PW5.zip"
        pack(arm, archive)
        with ZipFile(archive) as package:
            assert package.testzip() is None
            assert all(n.startswith(("extensions/sinopia/", "documents/")) or n == "extensions/"
                       for n in package.namelist())
            for name in ("documents/Sinopia Check.sh", "documents/Sinopia No Framework.sh",
                         "extensions/sinopia/kindle_device"):
                assert package.getinfo(name).external_attr >> 16 & 0o111
            package.extractall(root)
        app = root / "extensions/sinopia"
        shutil.copyfile(binary, app / "kindle_device")
        (app / "kindle_device").chmod(0o755)
        # No access to real service commands, even on a Linux host.
        tools = root / "tools"
        tools.mkdir()
        for name in ("sh", "mkdir", "rmdir", "cp"):
            (tools / name).symlink_to(shutil.which(name))
        # Some multicall coreutils check argv[0]. Preserve the utility name
        # and bypass the no-delay sleep stub in the fixture PATH.
        sleep_bin = shlex.quote(shutil.which("sleep"))
        executable(tools / "wait-fixture", f'exec {sleep_bin} "$@"')
        for name in ("start", "stop", "status", "lipc-set-prop", "lipc-wait-event", "sleep"):
            executable(tools / name, r'''
case "${0##*/}" in
    status) read -r state < "$root/gui"; echo "lab126_gui $state" ;;
    start) echo start >> "$root/trace"; echo start/running > "$root/gui" ;;
    stop)
        [ "$1" = lab126_gui ]
        echo stop >> "$root/trace"
        echo stop/waiting > "$root/gui"
        # The system may send TERM to the launcher during GUI teardown.
        kill -HUP "$PPID"
        kill -TERM "$PPID"
        [ "$case_name" != partial-stop ] || exit 2
        ;;
    lipc-wait-event)
        [ "$*" = "-m com.lab126.powerd goingToScreenSaver,readyToSuspend,outOfScreenSaver" ]
        echo "$$" > "$frames/listener"
        exec wait-fixture 30 ;;
    lipc-set-prop)
        [ "$*" = "-i com.lab126.powerd touchScreenSaverTimeout 1" ]
        echo timer >> "$root/trace"
        [ "$case_name" != power-error ] || exit 1
        ;;
    sleep) exit 0 ;;
esac
''')
        (root / "koreader").mkdir()
        executable(root / "koreader/fbink", r'''
if [ "$*" = "-e" ]; then
    echo probe >> "$root/trace"
    echo "screenWidth=1236;screenHeight=1648;viewWidth=1236;viewHeight=1648;"
    echo "deviceName='PaperWhite 5';BPP=$bpp;invertedGrayscale=0;lineLength=1248;"
    exit 0
fi
[ "$*" = "-q -f -w -s" ]
echo refresh >> "$root/trace"
if [ "$case_name" = terminated ]; then
    # Terminate the fixture reader without Rust destructors.
    [ -f "$frames/listener" ] || wait-fixture 1
    kill -TERM "$PPID"
    exit 0
fi
n=1
while [ -f "$frames/$n" ]; do n=$((n+1)); done
cp "$root/fb0" "$frames/$n"
[ "$n" != "$fail" ]
''')
        blank = b"\x55" * (1248 * 1648)
        (root / "fb0").write_bytes(blank)
        trace = root / "trace"
        gui = root / "gui"

        def launch(name, events=b"", *, check=False, active=True, bpp=8, fail=0, ok=True):
            frames = root / name
            frames.mkdir()
            trace.write_text("")
            gui.write_text("start/running\n" if active else "stop/waiting\n")
            (root / "events").write_bytes(events)
            entry = "Sinopia Check.sh" if check else "Sinopia No Framework.sh"
            script = (root / "documents" / entry).read_text()
            assert "# DontUseFBInk" in script and "cd /mnt/us/extensions/sinopia" in script
            script = script.replace("/mnt/us", shlex.quote(str(root)))
            result = subprocess.run(["sh", "-c", script], cwd=root, timeout=15, capture_output=True,
                                    env={"PATH": str(tools), "root": str(root), "frames": str(frames),
                                         "case_name": name, "SINOPIA_PW5_FIXTURES": str(root),
                                         "bpp": str(bpp), "fail": str(fail)})
            log = (app / "last-run.txt").read_text()
            assert (result.returncode == 0) == ok, (name, result.stderr, log)
            assert not (app / ".running").exists()
            assert gui.read_text().strip() == ("start/running" if active else "stop/waiting")
            return trace.read_text().splitlines()

        assert launch("check", check=True) == ["probe"]
        assert "PW5 check passed" in (app / "last-run.txt").read_text()
        (app / ".running").mkdir()
        result = subprocess.run(["sh", "./no-framework.sh", "read"], cwd=app,
                                env={"PATH": str(tools)}, capture_output=True, timeout=5)
        assert result.returncode and (app / ".running").is_dir()
        assert "PW5 check passed" in (app / "last-run.txt").read_text()
        (app / ".running").rmdir()
        assert launch("other-reader", active=False, ok=False) == []
        assert launch("unsupported", bpp=32, ok=False) == ["probe"]
        assert launch("partial-stop", ok=False) == ["probe", "stop", "start"]
        assert (root / "fb0").read_bytes() == blank and not list((app / "state").iterdir())
        first, turn, back = gesture(600, 250), gesture(1100, 800), gesture(600, 30, (600, 700))
        start = ["probe", "stop", "probe", "timer"]
        assert launch("power-error", ok=False) == start + ["start"]
        assert launch("terminated", first, ok=False) == start + ["refresh", "start"]
        listener = int((root / "terminated/listener").read_text())
        for _ in range(100):
            try:
                os.kill(listener, 0)
            except ProcessLookupError:
                break
            time.sleep(0.02)
        else:
            raise AssertionError("powerd listener survived a terminated reader")
        assert launch("rejected", first + turn, fail=3, ok=False) == start + ["refresh"] * 3 + ["start"]
        assert not list((app / "state").glob("*.position"))
        assert launch("read", first + turn + back * 2) == start + ["refresh"] * 4 + ["start"]
        position, = (app / "state").glob("*.position")
        save = position.read_bytes()
        assert launch("resume", first + back * 2) == start + ["refresh"] * 3 + ["start"]
        assert position.read_bytes() == save
        assert (root / "read/3").read_bytes() == (root / "resume/2").read_bytes()
        expected = desktop_page("pw5", "gray8", 1236 * 1648, 42, 2)
        pixels = memoryview((root / "read/3").read_bytes())
        rows = [pixels[i:i + 1248] for i in range(0, len(blank), 1248)]
        assert all(row[1236:] == b"\x55" * 12 for row in rows)
        actual = b"P5\n1236 1648\n255\n" + b"".join(row[:1236] for row in rows)
        footer = 120 * 1236
        assert actual[:-footer] == expected[:-footer] and min(actual[-footer:]) == 0
        sleep, wake = (bytes(8) + b"\x16" + bytes(3) + bytes([v, 0, 0, 0]) for v in (0, 1))
        assert launch("standby", first + sleep * 2 + turn + wake * 2 + back * 2) == (
            start + ["refresh"] * 3 + ["timer", "refresh", "refresh", "start"])
        before, asleep, after = [(root / f"standby/{n}").read_bytes() for n in (2, 3, 4)]
        assert before == after != asleep and position.read_bytes() == save
        assert all(asleep[i+1236:i+1248] == b"\x55" * 12 for i in range(0, len(blank), 1248))
        # Account setup, reading tools and standby use the real portrait UI.
        orbit, accounts, field = gesture(632, 80), gesture(600, 750), gesture(650, 345)
        assert launch("accounts", orbit + accounts + field + back * 4) == start + ["refresh"] * 7 + ["start"]
        toolbar, review = gesture(1190, 1590), gesture(600, 1010)
        assert launch("paused", first + toolbar + review + sleep + turn + wake + back * 3) == (
            start + ["refresh"] * 5 + ["timer"] + ["refresh"] * 3 + ["start"])
        assert (root / "paused/4").read_bytes() == (root / "paused/6").read_bytes()
        assert (root / "paused/4").read_bytes() != (root / "paused/5").read_bytes()
        assert position.read_bytes() == save
        # Exercise the actual toolbar through the no-framework launcher.
        panels = [gesture(x, 1590) + back for x in (110, 288, 850, 1020, 1190)]
        assert launch("toolbar", first + b"".join(panels) + back * 2) == start + ["refresh"] * 13 + ["start"]
        for n in range(3, 13):
            shown = (root / f"toolbar/{n}").read_bytes()
            assert (shown == pixels) == (n % 2 == 0)

        # Visit all four Activity tabs and both retained months. Browsing
        # statistics must preserve the passage and all saved history.
        activity = gesture(750, 1580)
        week, month, books, totals = (gesture(x, 243) for x in (195, 470, 750, 1060))
        previous, following = gesture(140, 378), gesture(1080, 378)
        def history():
            return {f: f.read_bytes() for folder in ("statistics", "days")
                    for f in (app / "state" / folder).glob("*") if f.is_file()}
        original = history()
        tour = activity + totals + month + previous + following + books + totals + week + back * 2
        assert launch("calendar", tour) == start + ["refresh"] * 10 + ["start"]
        frames = [(root / f"calendar/{n}").read_bytes() for n in range(1, 11)]
        assert frames[0] == frames[9] and frames[1] == frames[8]
        assert frames[2] == frames[7] and frames[3] == frames[5] != frames[4]
        assert len(set(frames[:5] + [frames[6]])) == 6
        assert position.read_bytes() == save and original and history() == original
        print("PW5 KMC: check, refusal, UI recovery, refresh failure, padded turn, BookOrbit, standby and resume passed")
