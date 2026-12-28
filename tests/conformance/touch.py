"""Drive the real adapters with panel coordinates and disposable accounts.

All taps use framebuffer pixels. "connect" is the clickable BookOrbit
application action on the window toolbar. No hardware key enters the flow.
"""
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import unittest

from bookorbit import CATALOG, trial
from simulator import ID, PROFILES, ROOT, SIM, passage


def tap(x, y):
    return f"tap:{x},{y}"


def field(value):
    # X4 Pro fixture only. Do not record touch traces for real passwords.
    rows = ["1234567890", "qwertyuiop", "asdfghjkl:", "zxcvbnm./-"]
    events = []
    for char in value:
        row = next(i for i, chars in enumerate(rows) if char in chars)
        events.append(tap(24 + 48 * rows[row].index(char), 266 + (2 * row + 1) * 534 // 12))
    return [*events, tap(440, 755)]  # Done


def configure(origin):
    return [
        "connect", tap(240, 185), *field(origin), tap(240, 205),  # Remember
        tap(240, 185), *field("books-only"), *field("catalog-password"),
        tap(240, 235), tap(240, 125),  # Test and sign in, Continue
        tap(240, 485), tap(240, 185),  # Done, Browse
        tap(240, 85), tap(240, 175),  # The Tide Clock, Download and open
    ]


def replay(card, device, events, *, frames=None, fail=None, book=None, window=False, mock_sync=False):
    args = [SIM, "--root", card, "--device", device]
    if mock_sync:
        args.extend(["--mock-sync", "same"])
    if book:
        args.extend(["--book", book])
    if frames:
        args.extend(["--frames", frames])
    if fail:
        args.extend(["--fail-frame", str(fail)])
    if window:
        args.extend(["--delay-ms", "0", "--demo"])
    else:
        args.append("--script")
    # Do not let a developer's account affect the fixture.
    env = {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}
    result = subprocess.run([*args, " ".join(events)], env=env, capture_output=True,
                            text=True, timeout=90)
    if fail:
        if result.returncode == 0 or f"Injected display failure at frame {fail}" not in result.stderr:
            raise AssertionError(result.stderr)
    elif result.returncode:
        raise AssertionError(result.stderr)
    if frames:
        return sorted(frames.glob("*.pgm"))


def dictionaries(card):
    subprocess.run([sys.executable, ROOT / "tools/dictionaries/sample.py", card / "Sinopia"],
                   capture_output=True, check=True, timeout=15)


class Touch(unittest.TestCase):
    def test_profiles(self):
        for device, (w, h, size, chapter, offset, text) in PROFILES.items():
            with self.subTest(device=device), TemporaryDirectory() as directory:
                folder = Path(directory)
                card = folder / "card"
                state = card / "Sinopia"
                position = state / f"{ID}.position"
                settings = state / f"sizes/{ID}.txt"
                history = state / f"statistics/{ID}.txt"
                unit = min(w, h) // 20
                shelf = tap(w // 2, 4 * unit)
                start = [shelf] if device.startswith("pw") else []
                center = tap(w // 2, h // 2)
                larger = tap(w // 2 + 4 * unit, h // 2 - 4 * unit)
                apply = tap(w // 2, h // 2 + 4 * unit)
                turn = tap(w - 12, h // 2)
                # An unacknowledged tap must never advance the save.
                replay(card, device, [*start, turn], fail=2 + len(start))
                self.assertFalse(position.exists())
                frames = replay(card, device, [
                    *start, turn, center, "swipe:left", tap(2, 2), larger, apply,
                    tap(w // 2, h - 10), shelf,
                ], frames=folder / "read")
                expected = f"2:{chapter}:{offset}"
                self.assertEqual(position.read_text(), expected)
                self.assertTrue(passage(expected).startswith(text))
                self.assertEqual(int(settings.read_text()), size + 1)
                self.assertEqual(int(history.read_text().split()[3], 16), 1)
                self.assertTrue(frames[-3].read_bytes() == frames[-1].read_bytes(), "Shelf return changed the page")
                restart = replay(card, device, start, frames=folder / "restart")
                self.assertTrue(restart[-1].read_bytes() == frames[-1].read_bytes(), "Restart changed the page")
                replay(card, device, [*start, "swipe:right"])
                self.assertNotEqual(position.read_text(), expected)
                self.assertEqual(int(history.read_text().split()[3], 16), 2)

    def test_held_word_and_dismissal(self):
        # The second word of the opening heading is Harbour. Verify the
        # definition against the existing button path, then dismiss it.
        for device, (w, h, *_) in PROFILES.items():
            with self.subTest(device=device), TemporaryDirectory() as directory:
                folder = Path(directory)
                card = folder / "card"
                kindle = device.startswith("pw")
                replay(card, device, [])
                dictionaries(card)
                buttons = "select up" if kindle else "menu"
                reference = replay(card, device, (buttons + " down select select down select").split(),
                                   frames=folder / "reference")
                actions = [tap(w // 2, 250)] if kindle else []
                hold = "hold:225,85" if kindle else "hold:135,50"
                images = replay(card, device, [*actions, hold, tap(w // 2, h // 2),
                                               tap(w // 2, h // 2)], frames=folder / "gesture")
                self.assertTrue(images[-2].read_bytes() == reference[-1].read_bytes(),
                                "Expected the Harbour definition")
                self.assertTrue(images[-1].read_bytes() == reference[int(kindle)].read_bytes(),
                                "Dismissal must restore the page")
                self.assertFalse((card / "Sinopia" / f"{ID}.position").exists())

    def test_setup_to_definition(self):
        with trial("x4-pro") as s:
            folder = s.card.parent
            replay(s.card, s.device, [], book=s.start)
            dictionaries(s.card)
            actions = configure(s.args[-1]) + [
                "swipe:left", tap(240, 400), tap(350, 304), tap(240, 496),
                "hold:210,50", tap(240, 400),  # Buoy, Dictionary 1
            ]
            frames = replay(s.card, s.device, actions, frames=folder / "flow")
            self.assertEqual(s.server.calls, [("GET", CATALOG), ("GET", CATALOG),
                                              ("GET", "/clock.epub")])
            self.assertFalse(s.server.bad_auth)
            self.assertEqual(s.save.read_text(), "2:1:0")
            self.assertEqual(s.turns(), 1)
            self.assertEqual((s.state / f"sizes/{ID}.txt").read_text(), "25")
            # A separate card reaches the third word with the established
            # button workflow. A fallback to the first word cannot pass.
            reference = folder / "reference"
            replay(reference, s.device, ["right", "select", "down", "select"])
            dictionaries(reference)
            checks = replay(reference, s.device,
                            "menu down select select down down select".split(),
                            frames=folder / "buttons")
            self.assertTrue(frames[-1].read_bytes() == checks[-1].read_bytes(),
                            "Held word did not open the expected Buoy definition")
            self.assertNotEqual(checks[0].read_bytes(), checks[-1].read_bytes())

    @unittest.skipUnless(os.environ.get("SINOPIA_TEST_WINDOW") == "1", "native display required")
    def test_window(self):
        with trial("x4-pro") as s:
            replay(s.card, s.device, configure(s.args[-1]) + ["swipe:left"],
                   book=s.start, window=True)
            self.assertFalse(s.server.bad_auth)
            self.assertEqual(s.save.read_text(), "2:1:0")
            self.assertEqual(s.turns(), 1)


    @unittest.skipUnless(sys.platform.startswith("linux") and os.environ.get("DISPLAY"), "X11 required")
    def test_x11(self):
        # Native events and replay have different entry points. Compare the
        # acknowledged panel after each click, including the keyboard layout.
        sys.path.insert(0, str(ROOT / "platforms/desktop/tests"))
        from native_resume import launch

        env = {**os.environ, "WINIT_X11_SCALE_FACTOR": "1", "SINOPIA_SIMULATOR_TRACE_INPUT": "1"}
        for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(name, None)
        with TemporaryDirectory() as directory:
            folder = Path(directory)
            origin = "https://books.example.org"
            steps = [tap(420, 400), tap(240, 400), tap(350, 304), tap(240, 496),
                     "connect", tap(240, 185), *field(origin), tap(240, 205)]
            frames = replay(folder / "script", "x4-pro", steps, frames=folder / "frames")
            self.assertEqual(len(frames), len(steps) + 1)
            card = folder / "card"
            log = folder / "window.log"
            with launch([SIM, "--root", card], env, log) as w:
                subprocess.run(["xdotool", "windowsize", w.id, "480", "856"], check=True, timeout=5)

                def capture():
                    image = subprocess.check_output(
                        ["import", "-window", w.id, "-depth", "8", "gray:-"], timeout=5)
                    return image[:480 * 800] if len(image) == 480 * 856 else b""

                def expect_frame(i):
                    expected = frames[i].read_bytes().split(b"\n", 3)[3]
                    w.wait(f"pointer frame {i}", capture, lambda pixels: pixels == expected)

                expect_frame(0)
                requests = 0
                for i, step in enumerate(steps, start=1):
                    # Presentation can finish before the worker is waiting for input.
                    requests = w.wait(f"input request before click {i}",
                                      lambda: log.read_bytes().splitlines().count(b"Simulator input ready"),
                                      lambda count: count > requests)
                    x, y = ("432", "830") if step == "connect" else step[4:].split(",")
                    subprocess.run(["xdotool", "mousemove", "--window", w.id, x, y,
                                    "click", "1"], check=True, timeout=5)
                    expect_frame(i)
                self.assertEqual((card / "Sinopia/bookorbit.origin").read_text().splitlines()[1], origin)
                w.key("q")
                self.assertEqual(w.process.wait(timeout=10), 0)


def play(device):
    with trial(device) as s:
        replay(s.card, device, [], book=s.start)
        dictionaries(s.card)
        print(f"Open BookOrbit and enter {s.args[-1]}", flush=True)
        print("Disposable OPDS login    books-only / catalog-password", flush=True)
        print("Disposable KOReader login    progress-only / sync-password", flush=True)
        print("Download The Tide Clock, turn one page and hold a word. Quit to discard the card.", flush=True)
        subprocess.run([SIM, "--root", s.card, "--device", device], check=True,
                       env={k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")})


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--play" and sys.argv[2] in PROFILES:
        play(sys.argv[2])
    else:
        unittest.main()
