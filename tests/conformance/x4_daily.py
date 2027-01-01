"""Drive the same mounted daily reader as the board. Use a disposable card."""
import os
import struct
import zipfile
import zlib
from itertools import groupby
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from paragraphs import paragraph_book
from simulator import BOOK, ID
from touch import dictionaries, replay, tap


LIBRARY = tap(128, 646)
HOME = tap(56, 32)
CONTINUE = tap(240, 438)
SETTINGS = tap(352, 646)
CLOSE = tap(350, 740)
OPEN = tap(120, 180)
MENU = tap(240, 400)
TYPE = tap(388, 475)
LIGHT = tap(92, 595)
SLEEP = tap(240, 726)


class Daily(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.card = self.root / "card"
        self.state = self.card / "Sinopia"

    def capture(self, name, keys):
        return [path.read_bytes() for path in replay(
            self.card, "x4-daily", keys, frames=self.root / name)]

    def test_hold_home_uses_saved_sync_and_returns_to_the_exact_page(self):
        def fields(*values):
            keyboard = "1234567890qwertyuiopasdfghjkl@zxcvbnm.-_"
            for i, value in enumerate(values):
                yield tap(190, 138 + 90 * i)
                for char in value:
                    key = keyboard.index(char)
                    yield tap(32 + 46 * (key % 10), 326 + 60 * (key // 10))
                yield tap(384, 640)

        save = tap(360, 708)
        # The fixture answers only progress checks. It never contacts a server.
        setup = ["hold-home", SETTINGS, tap(240, 506), tap(240, 736),
                 *fields("desk", "desk-pass"), save, "back", tap(240, 576),
                 *fields("books.test", "reader", "test-pass"), save, "back",
                 LIBRARY, "hold-home", OPEN]
        page, checking, matched, returned = replay(
            self.card, "x4-daily", [*setup, "hold-home"], book=BOOK,
            frames=self.root / "shortcut", mock_sync=True)[-4:]
        self.assertEqual(page.read_bytes(), returned.read_bytes())
        self.assertEqual(len({f.read_bytes() for f in [page, checking, matched]}), 3)
        # A cold start must use the same saved setup and skip the reading menu.
        again = replay(self.card, "x4-daily", ["hold-home"],
                       frames=self.root / "again", mock_sync=True)
        self.assertEqual([f.read_bytes() for f in again],
                         [f.read_bytes() for f in [page, checking, matched, returned]])

    def test_idle_turns_match_immediate_turns_across_menu_and_wake(self):
        book = self.root / "preview.epub"
        with zipfile.ZipFile(BOOK) as src, zipfile.ZipFile(book, "w") as dst:
            for entry in src.infolist():
                data = src.read(entry)
                if entry.filename.endswith("part 1.xhtml"):
                    paragraphs = "".join(
                        f"<p>Section {n}. The <em>tide</em> rose against the harbour wall. "
                        "A light moved slowly across the bay.</p>" for n in range(95))
                    data = data[:data.index(b"<p>")] + paragraphs.encode() + b"</body></html>"
                dst.writestr(entry, data)

        def run(name, ticks):
            folder = self.root / name
            keys = [LIBRARY, OPEN]
            for action in [tap(415, 360), "right", "left", MENU, "back", "right", "power"]:
                keys.extend(["idle"] * ticks)
                keys.append(action)
            keys.append("wake")
            frames = replay(folder / "card", "x4-daily", keys, book=book,
                            frames=folder / "frames")
            save, = (folder / "card" / "Sinopia").glob("*.position")
            return [frame.read_bytes() for frame in frames], save.read_bytes()

        frames, saved = run("foreground", 0)
        self.assertNotEqual(frames[-4], frames[-3])
        self.assertEqual(frames[-3], frames[-1])
        for ticks in [2, 16]:
            other, position = run(str(ticks), ticks)
            self.assertEqual(position, saved)
            self.assertEqual(len(other), len(frames))
            for i, (actual, expected) in enumerate(zip(other, frames)):
                self.assertTrue(actual == expected, f"{ticks} idle ticks, frame {i}")

    def test_justified_body_and_natural_endings_survive_wake(self):
        book = self.root / "crossing.epub"
        sample = b"""<body><h1>The crossing</h1>
<p>From the observation deck, Clara watched the last passengers hurry down the platform. In the station restaurant a waiter was carefully arranging the silverware for breakfast.</p>
<p>The old railway timetable promised an uninterrupted journey through the mountains. In reality, the train stopped at every village, sometimes for half an hour.</p>
<p>By the time they reached the lighthouse the fog had lifted. She could see the narrow channel and, beyond it, the unmistakable silhouette of the island.</p></body></html>"""
        with zipfile.ZipFile(BOOK) as src, zipfile.ZipFile(book, "w") as dst:
            for entry in src.infolist():
                data = src.read(entry)
                if entry.filename.endswith("part 1.xhtml"):
                    data = data[:data.index(b"<body>")] + sample
                dst.writestr(entry, data)

        for hyphens in (False, True):
            folder = self.root / str(hyphens)
            # Keep the factory alignment. Only the opt-out run changes Hyphens.
            keys = [LIBRARY, OPEN, MENU, TYPE, *([tap(422, 222)] * 4)]
            if not hyphens:
                keys.extend([tap(240, 608), tap(240, 576), tap(354, 744)])
            keys.extend([tap(354, 744), "power", "wake"])
            page, _, restored = replay(folder / "card", "x4-daily", keys, book=book,
                                       frames=folder / "frames")[-3:]
            self.assertEqual(page.read_bytes(), restored.read_bytes())
            pixels = page.read_bytes().split(b"\n", 3)[3]
            rights = [pixels[y * 480:(y + 1) * 480].rfind(b"\0") for y in range(740)]
            ends = [max(rows) for ink, rows in groupby(rights, lambda x: x >= 0) if ink]
            # One heading and three paragraphs. A hyphenated break saves a line.
            endings = (5, 10, 15) if hyphens else (6, 11, 16)
            self.assertEqual(len(ends), endings[-1] + 1)
            self.assertLess(ends[0], 240)
            self.assertLess(ends[-1], 300)
            for index, right in enumerate(ends[1:], 1):
                if index not in endings:
                    self.assertTrue(442 <= right <= 444, (index, right))

    def test_publisher_and_structural_spacing_survive_alignment_and_wake(self):
        # The same ink gives exact relative x/y coordinates across paragraphs.
        book = self.root / "publisher.epub"
        paragraph_book(book)

        def lines(frame):
            pixels = frame.read_bytes().split(b"\n", 3)[3]
            left = [pixels[y * 480:(y + 1) * 480].find(b"\0") for y in range(740)]
            runs = [list(rows) for ink, rows in groupby(enumerate(left), lambda p: p[1] >= 0) if ink]
            self.assertEqual(len(runs), 10)
            return [(min(x for y, x in run), run[0][0]) for run in runs[1:]]

        apply = tap(350, 740)
        for name, options in [
            ("justified", []), ("left", [tap(230, 480), apply]),
            ("ignore", [tap(230, 608), tap(230, 640), apply, apply]),
            ("zero", [tap(230, 608), tap(424, 448), apply, apply]),
        ]:
            folder = self.root / name
            keys = [LIBRARY, OPEN] + ([MENU, TYPE] + options if options else []) + ["power", "wake"]
            page, _, awake = replay(folder / "card", "x4-daily", keys, book=book,
                                    frames=folder / "frames")[-3:]
            self.assertEqual(awake.read_bytes(), page.read_bytes())
            positions = lines(page)
            left, start = positions[0]
            step = positions[1][1] - start
            offsets = [x - left for x, _ in positions]
            gaps = [b[1] - a[1] - step for a, b in zip(positions, positions[1:])]
            em = gaps[-1]
            self.assertGreater(em, 10)
            self.assertEqual(gaps, [0, 0, 0, 0, 0 if name == "ignore" else 2 * em, em, em, em])
            expected = [0, 0, em, (3 * em + 1) // 2, 0, 0, 0, 0, 0]
            if name == "ignore":
                expected = [0, 0, em, em, em, em, 0, 0, 0]
            if name == "zero":
                expected = [0] * 9
            self.assertEqual(offsets, expected)

    def test_paragraph_gap_in_book_and_footnote(self):
        # Identical ink makes the baseline deltas directly measurable. Only
        # the second break is a paragraph break, the first is a single br.
        sample = b"<p>Tide<br/>Tide</p><p>Tide</p>"
        book = self.root / "spacing.epub"
        with zipfile.ZipFile(BOOK.with_name("northern-reach.epub")) as src, zipfile.ZipFile(book, "w") as dst:
            for entry in src.infolist():
                data = src.read(entry)
                if entry.filename.endswith("/coast.xhtml"):
                    data = (data[:data.index(b"<h1")] + sample +
                            b'<p><a epub:type="noteref" href="notes.xhtml#tide">Open note</a></p></body></html>')
                elif entry.filename.endswith("/notes.xhtml"):
                    data = data[:data.index(b"<p>")] + sample + data[data.index(b"</aside>"):]
                dst.writestr(entry, data)

        def spacing(frame, start):
            pixels = frame.read_bytes().split(b"\n", 3)[3]
            rows = [y for y in range(start, start + 120)
                    if 0 in pixels[y * 480 + 25:y * 480 + 100]]
            tops = [y for i, y in enumerate(rows) if not i or y > rows[i - 1] + 1]
            a, b, c = tops[:3]
            return b - a, c - b

        for gap in (0, 8):
            keys = [LIBRARY, OPEN]
            if gap:
                keys.extend([MENU, TYPE, tap(240, 608), *([tap(424, 384)] * gap),
                             tap(354, 744), tap(354, 744)])
            keys.extend([tap(60, 142 + gap * 2), tap(30, 30)])
            folder = self.root / str(gap)
            page, note, closed = replay(folder / "card", "x4-daily", keys, book=book,
                                        frames=folder / "frames")[-3:]
            self.assertEqual(page.read_bytes(), closed.read_bytes())
            normal, paragraph = spacing(page, 30)
            self.assertGreater(normal, 20)
            self.assertEqual(paragraph, normal + gap)
            self.assertEqual(spacing(note, 660), (normal, paragraph))

    def test_adaptive_notes_page_and_close_at_the_same_passage(self):
        sample = BOOK.with_name("northern-reach.epub")
        marker = tap(190, 152)

        def note_frames(book, keys):
            return [path.read_bytes() for path in replay(
                self.root / (book.stem + "-card"), "x4-daily",
                [LIBRARY, OPEN, marker, *keys], book=book, frames=self.root / book.stem)]

        short = note_frames(sample, [tap(363, 765), tap(30, 30)])
        # Short notes keep the source text visible above the sheet.
        self.assertEqual(short[2][:480 * 200], short[3][:480 * 200])
        # The former A+ area is blank and cannot resize the note.
        self.assertEqual(short[3], short[4])
        self.assertEqual(short[2], short[5])

        long = self.root / "long.epub"
        with zipfile.ZipFile(sample) as src, zipfile.ZipFile(long, "w") as dst:
            for entry in src.infolist():
                data = src.read(entry)
                if entry.filename.endswith("/notes.xhtml"):
                    text = b"".join(f"Entry {i}. Rising water at the steps. ".encode()
                                    for i in range(60))
                    data = data.replace(b"High water", text)
                dst.writestr(entry, data)
        pages = note_frames(long, ["right", tap(55, 765), tap(425, 765),
                                   tap(42, 35)])
        self.assertTrue(pages[2][:480 * 200] != pages[3][:480 * 200])
        self.assertTrue(pages[3] != pages[4])
        self.assertEqual(pages[3], pages[5])
        self.assertEqual(pages[4], pages[6])
        self.assertEqual(pages[2], pages[7])

    def test_sleep_cover_cache_and_minimal_preserve_the_book(self):
        self.capture("initial", ["home"])
        book = next((self.card / "Books").glob("*.epub"))
        covers = Path(__file__).resolve().parents[2] / "platforms/esp32/src/x4/daily/cover"
        book.write_bytes((covers / "transparent.epub").read_bytes())
        self.state.mkdir(exist_ok=True)
        # An existing device with no sleep preference defaults to Book cover.
        prefs = self.state / "x4device.txt"
        prefs.write_text("v1 30 12 true\n")
        frames = self.capture("cover", [LIBRARY, OPEN, "power", "wake", MENU, SLEEP, "wake"])
        self.assertEqual(frames[2], frames[4])
        self.assertEqual(frames[4], frames[-1])
        self.assertEqual(frames[3], frames[-2])
        cover = frames[3]
        # 600x800 artwork fitted to 480x640 with clean white margins.
        pixels = cover.split(b"\n", 3)[3]
        self.assertEqual(pixels[:80 * 480], b"\xff" * (80 * 480))
        self.assertEqual(pixels[80 * 480:240 * 480], b"\0" * (160 * 480))
        self.assertEqual(pixels[-80 * 480:], b"\xff" * (80 * 480))
        cache = self.state / "jacket.bin"
        saved = cache.read_bytes()
        self.assertEqual(len(saved), 48012)
        os.utime(cache, (100000, 100000))
        self.assertEqual(self.capture("reuse", ["sleep"])[-1], cover)
        self.assertEqual(cache.stat().st_mtime, 100000)
        cache.write_bytes(saved[:-1])
        self.assertEqual(self.capture("repair", ["sleep"])[-1], cover)
        self.assertEqual(cache.read_bytes(), saved)
        frames = self.capture("minimal", [
            "home", SETTINGS, tap(240, 424), tap(240, 360), tap(240, 317), "power", "wake",
        ])
        minimal = frames[-2]
        self.assertNotEqual(minimal, cover)
        self.assertEqual(frames[-1], frames[0])
        self.assertEqual(prefs.read_text(), "v2 30 12 true minimal\n")
        self.assertEqual(self.capture("again", ["sleep"])[-1], minimal)
        # Return to Book cover, then replace the same EPUB with another jacket.
        self.capture("reset", ["home", SETTINGS, tap(240, 424), tap(240, 360), tap(240, 143)])
        book.write_bytes((covers / "progressive.epub").read_bytes())
        jpeg = self.capture("jpeg", ["sleep"])[-1]
        # Both fixtures depict the same bands. Their compressed source keys
        # must differ even if dithering yields identical monochrome pixels.
        self.assertTrue(jpeg != minimal)
        self.assertNotEqual(cache.read_bytes()[4:8], saved[4:8])
        book.write_bytes(BOOK.read_bytes())
        self.assertTrue(self.capture("missing", ["sleep"])[-1] == minimal)

    def test_custom_sleep_recovery_and_no_book_fallback(self):
        minimal = self.capture("empty", ["sleep"])[-1]
        sleep = self.state / "sleep.bin"
        raw = b"\0" * 24000 + b"\xff" * 24000
        record = struct.pack("<4sII", b"X4S1", 0, zlib.crc32(raw)) + raw
        sleep.write_bytes(record)
        frames = self.capture("custom", [
            SETTINGS, tap(240, 424), tap(240, 360), tap(240, 230), "sleep", "wake",
        ])
        image = frames[-2]
        self.assertEqual(image.split(b"\n", 3)[3], b"\0" * 192000 + b"\xff" * 192000)
        self.assertEqual(frames[-1], frames[0])
        sleep.rename(sleep.with_suffix(".bak"))
        sleep.with_suffix(".new").write_bytes(b"partial")
        self.assertEqual(self.capture("recovery", ["power"])[-1], image)
        sleep.write_bytes(record[:-1] + b"\0")
        sleep.with_suffix(".bak").unlink()
        self.assertEqual(self.capture("corrupt", ["power"])[-1], minimal)
        sleep.unlink()
        self.assertEqual(self.capture("absent", ["sleep"])[-1], minimal)

    def test_touch_menu_and_cold_wake(self):
        frames = self.capture("touch", [
            LIBRARY, OPEN, "swipe:left", MENU, TYPE, tap(420, 224), tap(340, 748),
            MENU, LIGHT, tap(240, 510), tap(360, 646), tap(350, 740),
            MENU, SLEEP, "right", OPEN, "wake",
        ])
        # Each transition exactly once. No intermediate reader repaint
        # when going straight from the reading menu to another overlay.
        self.assertEqual(len(frames), 16)
        frames = frames[1:]
        self.assertTrue(frames[7] == frames[12])
        self.assertTrue(frames[6] == frames[11] == frames[14])
        self.assertTrue(frames[6] != frames[2] and frames[13] != frames[6])
        self.assertEqual((self.state / "last.id").read_text(), ID)
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")
        prefs = (self.state / f"appearance/{ID}.txt").read_text().split()
        self.assertEqual(prefs[:2], ["2", ID])
        # The compact v2 record puts the size byte after the 16-digit face ID.
        self.assertEqual(int(prefs[2][16:18], 16), 25)
        self.assertEqual((self.state / "frontlight.txt").read_text(), "v1 50 100\n")
        self.assertTrue(self.capture("restart", [])[0] == frames[-1])
        counts = (self.state / f"statistics/{ID}.txt").read_text().split()
        self.assertEqual(counts[3], "1")

    def test_buttons_match_touch_and_failed_turn_keeps_position(self):
        keys = self.capture("buttons", [
            "select", "select", "right", "select", *(["right"] * 6), "select", "back", "select",
        ])
        touch = self.capture("taps", [MENU, tap(92, 726), OPEN])
        self.assertEqual(len(keys), 14)
        self.assertEqual(len(touch), 4)
        self.assertTrue([keys[3], keys[4], keys[11], keys[13]] == touch)
        self.assertTrue(keys[3] == keys[-1])
        replay(self.card, "x4-daily", ["right"], fail=2)
        self.assertTrue(self.capture("after-rejection", [])[0] == keys[-1])

    def test_contents_jumps_resume_and_do_not_count_as_page_turns(self):
        # Two real turns create a statistics record even with zero elapsed time.
        frames = self.capture("chapters", [
            LIBRARY, OPEN, "right", "left", MENU, tap(92, 475), tap(240, 210),
        ])
        self.assertEqual(len(frames), 8)
        self.assertEqual(frames[4], frames[2])
        position = self.state / f"{ID}.position"
        self.assertEqual(position.read_text(), "2:1:0")
        keys = self.capture("chapter-keys", [
            "select", "select", "back",
            "select", "select", "left", "select",
        ])
        self.assertEqual(len(keys), 8)
        self.assertTrue(keys[0] == keys[3] == frames[-1])
        self.assertTrue(keys[-1] == frames[2])
        self.assertEqual(position.read_text(), "2:0:0")
        self.assertTrue(self.capture("restart", [])[0] == frames[2])
        counts = (self.state / f"statistics/{ID}.txt").read_text().split()
        self.assertEqual(counts[3], "2")

    def test_home_shelf_and_settings_do_not_open_a_book(self):
        home, settings, closed, shelf, back = self.capture("empty", [
            SETTINGS, tap(65, 44), LIBRARY, HOME,
        ])
        self.assertEqual(home, closed)
        self.assertEqual(home, back)
        self.assertNotEqual(settings, shelf)
        self.assertNotEqual(home, shelf)
        self.assertFalse((self.state / "last.id").exists())
        self.assertFalse((self.state / "statistics").exists())

    def test_dictionary_touch_controls_preserve_the_page(self):
        # Start with saved turns so the count does not depend on elapsed time.
        page = self.capture("read", [LIBRARY, OPEN, "right", "left"])[-1]
        dictionaries(self.card)
        # Harbour → Change word → Next word → Look up Bell → Back to book.
        touch = self.capture("words", [
            "hold:115,50", tap(75, 120), tap(240, 400), tap(110, 750), tap(350, 395),
            tap(350, 450), tap(350, 750), tap(350, 750),
        ])
        keys = self.capture("word-keys", [
            "hold:115,50", tap(75, 120), "select", "select", "right", "select", "right", "back",
        ])
        self.assertEqual(len(touch), 9)
        # Select presents the cancellable index check before the result.
        # A tap resolves this small fixture in the same input cycle.
        self.assertEqual(len(keys), 10)
        self.assertTrue(keys[:3] + keys[4:] == touch)
        self.assertTrue(page == touch[0] == touch[-1])
        self.assertTrue(touch[3] != touch[6] and touch[4] != touch[5])
        counts = (self.state / f"statistics/{ID}.txt").read_text().split()
        self.assertEqual(counts[3], "2")

    def test_shelf_page_number_is_inert_and_hold_opens_actions_directly(self):
        frames = self.capture("actions", [
            LIBRARY, tap(240, 764), "hold:120,180", tap(72, 40),
            "hold:120,180", "back", OPEN,
        ])
        self.assertEqual(len(frames), 7)
        self.assertTrue(frames[1] == frames[3] == frames[5])
        self.assertEqual(frames[2], frames[4])
        self.assertNotEqual(frames[1], frames[2])
        self.assertEqual((self.state / "last.id").read_text(), ID)
        self.assertFalse((self.state / "recent.ids").exists())

    def test_grid_order_and_exact_copy_after_sleep(self):
        self.capture("one", [LIBRARY, OPEN])
        for n in range(1, 13):
            (self.card / "Books" / f"Volume {n:02}.epub").write_bytes(BOOK.read_bytes())
        frames = self.capture("copies", [
            MENU, tap(92, 726), tap(350, 100), tap(240, 400),  # File A–Z
            tap(430, 32), tap(240, 400), tap(405, 764),      # covers, page 2
            tap(80, 168), "right", "power", "wake", MENU, tap(92, 726),
        ])
        self.assertEqual(len(frames), 14)
        # The status lines change after opening and turning a page. Compare
        # the complete covers (including focus and filenames), controls and
        # page indicator, without masking any of those for identical EPUBs.
        def grid(frame):
            pixels = frame.split(b"\n", 3)[3]
            self.assertEqual(len(pixels), 480 * 800)
            return b"".join(pixels[start*480:end*480] for start, end in
                            ((0, 370), (412, 650), (692, 800)))

        self.assertTrue(grid(frames[7]) == grid(frames[-1]), "wake lost grid, order or focused file")
        self.assertTrue(frames[7] != frames[-1], "grid did not update reading status")
        self.assertTrue(frames[9] == frames[11], "wake lost the reading passage")
        self.assertEqual((self.state / "last.txt").read_text(), "Volume 04.epub")
        self.assertEqual((self.state / "x4view.txt").read_text(), "v1 grid az\n")
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")
        self.assertEqual((self.state / f"statistics/{ID}.txt").read_text().split()[3], "1")

    def test_home_returns_to_the_current_book_from_reader_or_shelf(self):
        frames = self.capture("home", [
            LIBRARY, OPEN, "right", MENU, "home",
            SETTINGS, tap(65, 44), CONTINUE, MENU, "home",
            LIBRARY, HOME, tap(240, 240),
        ])
        self.assertEqual(len(frames), 14)
        self.assertEqual(frames[3], frames[8])
        self.assertEqual(frames[3], frames[-1])
        self.assertEqual(frames[5], frames[7])
        self.assertNotEqual(frames[5], frames[0])
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")
        self.assertEqual((self.state / f"statistics/{ID}.txt").read_text().split()[3], "1")

    def test_light_shortcut_matches_reading_menu(self):
        frames = self.capture("light", [LIBRARY, OPEN, MENU, LIGHT, CLOSE, MENU, "menu", CLOSE])
        self.assertEqual(len(frames), 9)
        self.assertEqual(frames[4], frames[7])
        self.assertTrue(frames[2] == frames[5] == frames[8])

    def test_restart_without_sleep_uses_last_saved_page(self):
        # A fresh process checks startup from the card without an orderly
        # sleep request. This cannot simulate a reset during an SD write.
        frames = self.capture("before", [LIBRARY, OPEN, "right", MENU, TYPE, tap(420, 224)])
        self.assertEqual(self.capture("restart", []), [frames[3]])
        self.assertFalse((self.state / f"appearance/{ID}.txt").exists())

    def test_home_pad_and_power_are_global(self):
        frames = self.capture("controls", [
            "home", LIBRARY, OPEN, "right", MENU, "home", "home",
            CONTINUE, MENU, LIGHT, tap(240, 510), "home", CONTINUE,
            "power", "home", "right", MENU, "power",
        ])
        # Home on Home is inert. Only Power can leave sleep.
        self.assertEqual(len(frames), 14)
        self.assertTrue(frames[3] == frames[6] == frames[11] == frames[13])
        self.assertEqual(frames[5], frames[10])
        self.assertNotEqual(frames[12], frames[13])
        self.assertEqual((self.state / "frontlight.txt").read_text().split()[1], "50")
        self.assertEqual((self.state / f"statistics/{ID}.txt").read_text().split()[3], "1")

    def test_home_exits_modals_without_intermediate_refresh_or_apply(self):
        frames = self.capture("modals", [
            LIBRARY, OPEN, MENU, TYPE, tap(420, 224), "home", CONTINUE,
            MENU, TYPE, "home", LIBRARY, "hold:120,180", "home", CONTINUE,
            tap(240, 40), "home", LIBRARY, "hold:120,180", "home", LIBRARY,
        ])
        self.assertEqual(len(frames), 21)
        self.assertTrue(frames[2] == frames[7] == frames[14])
        self.assertTrue(frames[11] == frames[17] == frames[20])
        self.assertFalse((self.state / f"appearance/{ID}.txt").exists())

    def test_fifty_consecutive_turns_and_ten_cold_wakes(self):
        # Use only two known pages. Compare every acknowledged frame to an
        # independent reference pair, so a dropped or doubled input is visible.
        actions = [LIBRARY, OPEN]
        for i in range(50):
            actions.append("right" if i % 2 == 0 else "left")
            if i % 5 == 4:
                actions.extend(["sleep", "right", "wake"])
        frames = self.capture("cycles", actions)
        self.assertEqual(len(frames), 3 + 50 + 20)
        pages = frames[2:4]
        self.assertNotEqual(*pages)
        cursor = 3
        for i in range(50):
            page = pages[(i + 1) % 2]
            self.assertEqual(frames[cursor], page, f"turn {i + 1}")
            cursor += 1
            if i % 5 == 4:
                self.assertNotEqual(frames[cursor], page)
                self.assertEqual(frames[cursor + 1], page, f"wake after {i + 1}")
                cursor += 2
        counts = (self.state / f"statistics/{ID}.txt").read_text().split()
        self.assertEqual(int(counts[3], 16), 50)
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:0:0")

    def test_diagnostics_on_and_off_keep_page_and_sleep_frames_identical(self):
        page, moon, resumed = self.capture(
            "before-log", [LIBRARY, OPEN, "right", "sleep", "wake"]
        )[-3:]
        self.assertEqual(page, resumed)
        self.assertFalse(list(self.state.glob("x4log*")))
        controls = ["home", SETTINGS, tap(240, 424), tap(240, 758)]
        toggle = tap(240, 143)
        cycle = ["home", CONTINUE, "sleep", "wake"]
        recorded = self.capture("record", [*controls, toggle, *cycle])
        self.assertEqual(recorded[-3:], [page, moon, resumed])
        history = self.state / "x4log0.bin"
        self.assertTrue(history.stat().st_size > 0)
        stopped = self.capture("stop", [*controls, toggle, *cycle])
        self.assertEqual(stopped[-3:], [page, moon, resumed])
        saved = history.read_bytes()
        self.assertEqual(self.capture("off", cycle)[-3:], [page, moon, resumed])
        self.assertEqual(history.read_bytes(), saved)
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")
        self.assertEqual((self.state / f"statistics/{ID}.txt").read_text().split()[3], "1")

    def test_sleep_after_rejected_light_save_keeps_reader_available(self):
        visible = self.capture("reader", [LIBRARY, OPEN])[-1]
        blocked = self.state / "frontlight.new"
        blocked.mkdir()
        frames = self.capture("save-error", [MENU, LIGHT, tap(240, 510), "sleep", OPEN])
        self.assertEqual(len(frames), 6)
        self.assertTrue(frames[-1] == visible)
        self.assertFalse((self.state / "frontlight.txt").exists())

    @unittest.skipUnless(os.environ.get("SINOPIA_TEST_WINDOW") == "1", "native display required")
    def test_window(self):
        replay(self.card, "x4-daily", [LIBRARY, OPEN, "right", MENU, SLEEP, "right", "wake"], window=True)
        self.assertEqual((self.state / f"{ID}.position").read_text(), "2:1:0")


if __name__ == "__main__":
    unittest.main()
