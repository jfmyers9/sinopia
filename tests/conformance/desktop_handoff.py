"""One BookOrbit peer, three independent saves, no mapping or file exchange.

cargo build --locked -p sinopia --bin sinopia --example simulator --example sync
python3 -B tests/conformance/desktop_handoff.py -v
"""
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest

from bookorbit import AUTH, DIGEST, KEY, PULL, PUSH, REVIEW, Trial, trial
from simulator import BOOK, ID, TARGET, passage

READS = [("GET", AUTH), ("GET", PULL), ("GET", PULL)]
WRITES = [*READS, ("PUT", PUSH)]
RECEIVE = REVIEW + " down select down select select select"
SEND = REVIEW + " down down select down select select"


class DesktopHandoff(unittest.TestCase):
    def review(self, session, root, action, *, stale=False):
        # The desktop review command uses the same EPUB and native position
        # format as the app. Only disposable sync credentials are needed.
        env = {k: v for k, v in session.env.items() if not k.startswith("SINOPIA_OPDS_")}
        env.update(SINOPIA_SYNC_DEVICE_ID="desktop", SINOPIA_SYNC_MODIFIED="400")
        peer = session.server
        peer.calls.clear()
        peer.stale = stale
        result = subprocess.run(
            [TARGET / "examples/sync", "bookorbit", session.args[-1], BOOK, root],
            input=action + "\n\n", capture_output=True, env=env, timeout=20, text=True,
        )
        for secret in ("progress-only", "sync-password", KEY):
            self.assertNotIn(secret, result.stdout + result.stderr)
        self.assertFalse(peer.bad_auth)
        self.assertEqual(peer.calls, WRITES if action == "push" and not stale else READS)
        self.assertEqual(result.returncode == 0, not stale, result)
        return result.stdout

    def test_desktop_x4_paperwhite_desktop(self):
        with trial("x4-pro") as x4, TemporaryDirectory() as folder:
            peer = x4.server
            pw = Trial(Path(folder), "pw6", peer)
            x4.env["SINOPIA_SYNC_DEVICE_ID"] = "x4-pro"
            pw.env["SINOPIA_SYNC_DEVICE_ID"] = "paperwhite"
            root = Path(folder) / "desktop"
            root.mkdir()
            save = root / f"{ID}.position"
            start = "2:0:18"
            self.assertTrue(passage(start).startswith("At half past six"))
            save.write_text(start)
            self.review(x4, root, "push")
            self.assertEqual(peer.sent["document"], DIGEST)
            self.assertEqual(peer.sent["device_id"], "desktop")

            # Deliberately inconsistent percentages rule out approximate
            # restoration. Local turns occur offline in fresh processes.
            peer.remote["percentage"] = 0.94
            self.assertEqual(x4.run("right"), [])
            self.assertNotEqual(x4.save.read_text(), start)
            self.assertEqual(x4.run(RECEIVE), READS)
            self.assertEqual(x4.save.read_text(), start)
            self.assertEqual(x4.run("right"), [])
            first = x4.save.read_text()
            self.assertEqual(first, "2:1:0")
            self.assertTrue(passage(first).startswith("The Green Buoy"))
            self.assertEqual(x4.run(SEND), WRITES)
            self.assertEqual(peer.sent["device_id"], "x4-pro")

            self.assertEqual(pw.run(""), [])
            sizes = pw.state / "sizes"
            sizes.mkdir(exist_ok=True)
            (sizes / f"{ID}.txt").write_text("60")
            self.assertEqual(pw.run("select right right"), [])
            self.assertNotEqual(pw.save.read_text(), first)
            peer.remote["percentage"] = 0.01
            self.assertEqual(pw.run(RECEIVE), READS)
            self.assertEqual(pw.save.read_text(), first)
            self.assertEqual(pw.run("select right"), [])
            last = pw.save.read_text()
            # Require an interior passage without baking the current font's
            # line wrapping into the cross-host sync contract.
            self.assertRegex(last, r"^2:1:[1-9][0-9]*$")
            excerpt = passage(last).splitlines()[0][:20]
            self.assertTrue(excerpt.strip())
            self.assertEqual(pw.run(SEND), WRITES)
            self.assertEqual(peer.sent["device_id"], "paperwhite")
            self.assertEqual((x4.turns(), pw.turns()), (2, 3))

            # The final GET observes a newer peer revision. The stale desktop
            # push must fail without changing either side, then allow a retry.
            pointer = peer.remote["progress"]
            before = peer.remote["timestamp"]
            self.review(x4, root, "push", stale=True)
            self.assertEqual(peer.remote["timestamp"], before + 1)
            self.assertEqual(peer.remote["progress"], pointer)
            self.assertEqual(save.read_text(), start)
            peer.remote["percentage"] = 0.99
            review = self.review(x4, root, "use")
            self.assertIn(excerpt, review)
            self.assertEqual(save.read_text(), last)
            self.assertEqual(x4.save.read_text(), first)
            self.assertEqual(pw.save.read_text(), last)


if __name__ == "__main__":
    unittest.main()
