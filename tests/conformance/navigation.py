"""Switch between two EPUBs with identical shelf labels on disposable cards."""
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from zipfile import ZipFile

from simulator import BOOK, ID, PROFILES
from touch import replay, tap


def other_edition(target):
    # Same title and author. Change both the package identity and first page.
    with ZipFile(BOOK) as source, ZipFile(target, "w") as edition:
        for item in source.infolist():
            data = source.read(item)
            if item.filename.endswith(".opf"):
                data = data.replace(b"d9a1cc3e", b"e3a1cc3e")
            elif item.filename.endswith("part 1.xhtml"):
                data = data.replace(b"The Harbour Bell", b"The Other Edition")
            edition.writestr(item, data)


class Navigation(unittest.TestCase):
    def test_switch_after_rejected_open(self):
        for profile in PROFILES:
            with self.subTest(profile=profile), TemporaryDirectory() as root:
                self.switch(Path(root), profile)

    def switch(self, root, profile):
        card = root / "card"
        state = card / "Sinopia"
        width, height, _, chapter, offset, _ = PROFILES[profile]
        unit = min(width, height) // 20
        kindle = profile.startswith("pw")
        start = ["select"] if kindle else []

        def run(name, *events, fail=None):
            frames = replay(card, profile, [*start, *events], frames=root / name,
                            fail=fail + len(start) if fail else None)
            return [p.read_bytes() for p in frames[len(start):]]

        opening, turned = run("turn", "right")
        self.assertTrue(opening != turned)
        other = card / "Books" / "edition.epub"
        other_edition(other)
        reference = replay(root / "reference", profile, start, book=other,
                           frames=root / "edition")[-1].read_bytes()
        self.assertTrue(reference not in (opening, turned))
        # Kindle promotes the acknowledged book. SD preserves directory order.
        row = 1 if kindle else list(other.parent.iterdir()).index(other)
        choose = tap(width // 2, (4 + 3 * row) * unit)
        shelf = tap(width // 2, height - 10)

        def check_progress():
            self.assertEqual((state / f"{ID}.position").read_text(), f"2:{chapter}:{offset}")
            history = (state / "statistics" / f"{ID}.txt").read_text().split()
            self.assertEqual(int(history[3], 16), 1)
            self.assertEqual(list(state.glob("*.position")), [state / f"{ID}.position"])

        before, library = run("failed", shelf, choose, "right", fail=3)
        self.assertTrue(before == turned and library != turned)
        check_progress()
        resumed, _, changed, _, returned = run("retry", "back", choose, "back",
                                               tap(width // 2, (7 - 3 * row) * unit))
        self.assertTrue(resumed == returned == turned, "wrong passage after switching")
        self.assertTrue(changed == reference, "wrong edition")
        check_progress()
        restarted, = run("restart")
        self.assertTrue(restarted == turned)
        check_progress()


if __name__ == "__main__":
    unittest.main()
