"""First launch and account isolation with disposable cards and loopback only."""
import os
from pathlib import Path
import subprocess
import sys
import unittest

from bookorbit import AUTH, BASIC, CATALOG, KEY, PULL, PUSH, REVIEW, SIM, trial

START = "connect select input select "
REMEMBER = START + "down select "
LOGIN = "select input select input select down select select "
SETTINGS = "connect down down select "
ACCOUNTS = ["books-only", "catalog-password", "progress-only", "sync-password"]


def clean():
    return {k: v for k, v in os.environ.items() if not k.startswith("SINOPIA_")}


class Setup(unittest.TestCase):
    def replay(self, s, keys, fields=(), *, native=False, ambient=False):
        args = [SIM, "--root", s.card, "--device", s.device]
        if not s.card.exists():
            args += ["--book", s.start]
        args += ["--delay-ms", "0", "--demo", keys] if native else ["--script", keys]
        s.server.calls.clear()
        s.server.credentials.clear()
        result = subprocess.run(args, env=s.env if ambient else clean(), timeout=90,
                                capture_output=True, input="".join(f"{v}\n" for v in fields), text=True)
        for secret in [*ACCOUNTS, KEY, BASIC]:
            self.assertNotIn(secret, result.stdout + result.stderr)
            for path in s.card.rglob("*"):
                self.assertNotIn(secret, path.name)
                if path.is_file() and secret.encode() in path.read_bytes():
                    self.fail("Account value persisted on the card")
        self.assertEqual(result.returncode, 0, result.stderr)
        return list(s.server.calls)

    def connected(self, native):
        with trial("x4-pro") as s:
            origin = s.args[-1]
            flow = REMEMBER + LOGIN + "down " + LOGIN + "back select select down select right "
            calls = self.replay(s, flow + REVIEW + " select select", [origin, *ACCOUNTS], native=native)
            self.assertEqual(calls, [("GET", p) for p in
                                     (CATALOG, AUTH, CATALOG, "/clock.epub", AUTH, PULL)])
            self.assertFalse(s.server.bad_auth)
            pref = s.state / "bookorbit.origin"
            self.assertEqual(pref.read_text(), f"Sinopia BookOrbit v1\n{origin}\n")
            self.assertEqual(s.save.read_text(), "2:1:0")
            self.assertEqual(s.turns(), 1)
            self.assertEqual(self.replay(s, "connect back", ambient=True), [])
            self.assertEqual(self.replay(s, "connect select back", ambient=True), [("GET", CATALOG)])
            self.assertEqual(s.server.credentials, [False])
            self.assertEqual(self.replay(s, SETTINGS + "down " * 5 + "select down select"), [])
            self.assertFalse(pref.exists())
            self.assertEqual(s.save.read_text(), "2:1:0")
            self.assertEqual(s.turns(), 1)

    def test_first_launch(self):
        self.connected(False)

    def test_download_then_read_with_sync_using_the_two_in_app_logins(self):
        with trial("x4-pro") as s:
            # crengine's 24 px page 4 starts at "other key." in the second
            # chapter. The percentage points elsewhere so a guess cannot pass.
            s.server.remote.update(
                progress="/body[1]/DocFragment[3]/body[1]/p[5]/text()[1].34",
                percentage=0.01,
            )
            login = REMEMBER + LOGIN + "down " + LOGIN
            download = "back select select down select "
            read = "connect down down down select select select "
            calls = self.replay(s, login + download + read + "back select",
                                [s.args[-1], *ACCOUNTS])
            self.assertEqual(calls, [("GET", p) for p in
                                     (CATALOG, AUTH, CATALOG, "/clock.epub", AUTH, PULL, PULL)])
            self.assertEqual(s.save.read_text(), "2:1:448")
            self.assertFalse(s.server.bad_auth)
            # A fresh process has no in-memory credentials. Use only the
            # progress login for this reading and upload on clean exit.
            keys = SETTINGS + "down " + LOGIN + "back " + read.removeprefix("connect ") + "right"
            calls = self.replay(s, keys, ACCOUNTS[2:])
            self.assertEqual(calls[-3:], [("GET", PULL), ("PUT", PUSH), ("GET", PULL)])
            self.assertEqual(calls.count(("PUT", PUSH)), 1)
            self.assertEqual(s.turns(), 1)
            self.assertNotEqual(s.save.read_text(), "2:1:448")
            self.assertFalse(s.server.bad_auth)

    @unittest.skipUnless(os.environ.get("SINOPIA_TEST_WINDOW") == "1", "native display required")
    def test_window(self):
        self.connected(True)

    def test_sign_in_after_challenge(self):
        with trial("pw6") as s:
            keys = START + "select back select " + LOGIN + "down select input select back"
            calls = self.replay(s, keys, [s.args[-1], *ACCOUNTS[:2], "clock"])
            self.assertEqual(calls, [("GET", CATALOG)] * 3 + [("GET", "/search?q=clock")])
            self.assertEqual(s.server.credentials, [False, True, True, True])

    def test_change_server(self):
        with trial("waveshare") as s, trial("waveshare") as other:
            keys = START + "select " + LOGIN + "down " + LOGIN
            keys += "down down down select input select select down down select select"
            calls = self.replay(s, keys, [s.args[-1], *ACCOUNTS, other.args[-1]], ambient=True)
            self.assertEqual(calls, [("GET", CATALOG), ("GET", AUTH)])
            self.assertFalse(s.server.bad_auth)
            self.assertEqual(other.server.calls, [("GET", CATALOG)])
            self.assertEqual(other.server.credentials, [False])
            self.assertFalse((s.state / "bookorbit.origin").exists())

    def test_temporary_server_preserves_saved_address_until_explicit_replace(self):
        with trial("x4-pro") as s, trial("x4-pro") as other:
            pref = s.state / "bookorbit.origin"
            self.assertEqual(self.replay(s, REMEMBER, [s.args[-1]]), [])
            change = SETTINGS + "down " * 3 + "select input select select "
            self.assertEqual(self.replay(s, change, [other.args[-1]]), [])
            self.assertEqual(pref.read_text().splitlines()[1], s.args[-1])
            save = "down " * 6 + "select down select"
            self.assertEqual(self.replay(s, change + save, [other.args[-1]]), [])
            self.assertEqual(pref.read_text().splitlines()[1], other.args[-1])
            self.assertEqual(other.server.calls, [])

    def test_cancel_and_sign_out(self):
        with trial("pw5") as s:
            self.assertEqual(self.replay(s, START + "select back", ["https://example.org/path"]), [])
            self.assertFalse((s.state / "bookorbit.origin").exists())
            fields = [s.args[-1], *ACCOUNTS[:2]]
            self.assertEqual(self.replay(s, REMEMBER + "select input select input select back", fields), [])
            keys = SETTINGS + LOGIN + "down " * 4 + "select down select down down select select"
            self.assertEqual(self.replay(s, keys, ACCOUNTS[:2]), [("GET", CATALOG)] * 2)
            self.assertEqual(s.server.credentials, [True, False])
            self.assertTrue((s.state / "bookorbit.origin").exists())

    @unittest.skipUnless(sys.platform.startswith("linux") and os.environ.get("DISPLAY"), "X11 required")
    def test_keyboard(self):
        # Compare each transition to the scripted panel, including the C/M/Q
        # shortcuts while editing and Backspace before the address is submitted.
        sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "platforms/desktop/tests"))
        from native_resume import launch
        with trial("x4-pro") as s:
            folder = s.card.parent
            frames = folder / "reference"
            origin = "https://cmq.example.org"
            subprocess.run([SIM, "--root", folder / "reference-card", "--script", REMEMBER,
                            "--frames", frames], check=True, input=origin + "\n", text=True, timeout=30)
            expected = [p.read_bytes().split(b"\n", 3)[3] for p in sorted(frames.glob("*.pgm"))]
            env = {**clean(), "WINIT_X11_SCALE_FACTOR": "1"}
            for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
                env.pop(name, None)
            with launch([SIM, "--root", s.card], env, folder / "input.log") as w:
                subprocess.run(["xdotool", "windowsize", w.id, "480", "856"], check=True, timeout=5)

                def check(index):
                    def capture():
                        pixels = subprocess.check_output(
                            ["import", "-window", w.id, "-depth", "8", "gray:-"], timeout=5)
                        return pixels[:480 * 800] if len(pixels) == 480 * 856 else b""
                    w.wait(f"setup frame {index}", capture, lambda value: value == expected[index])

                check(0)
                w.key("c")
                check(1)
                w.key("Return")
                check(2)
                subprocess.run(["xdotool", "type", "--delay", "90", origin + "x"], check=True, timeout=10)
                w.key("BackSpace")
                check(-4)
                for index, key in enumerate(["Return", "Down", "Return"], -3):
                    w.key(key)
                    check(index)
                self.assertEqual((s.state / "bookorbit.origin").read_text(), f"Sinopia BookOrbit v1\n{origin}\n")
                w.key("q")
                self.assertEqual(w.process.wait(timeout=10), 0)


if __name__ == "__main__":
    unittest.main()
