"""Offline ABI state and synthetic heap trace checks. No ESP-IDF required."""
import contextlib
import io
from pathlib import Path
import subprocess
import tempfile
import unittest

from verify import reconnect_memory


class Reconnect(unittest.TestCase):
    def test_connection(self):
        source = Path(__file__).parent / "tests/reconnect.c"
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "reconnect"
            subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", source,
                            "-o", binary], check=True)
            subprocess.run([binary], check=True)

    def test_released_heap(self):
        trace = b"".join(
            f"PROBE reconnect={i} internal=60000 largest=48000 psram=500000\r\n".encode()
            for i in (1, 2, 3)
        )
        with contextlib.redirect_stdout(io.StringIO()):
            reconnect_memory(trace)
            for bad in (trace[:100], trace + trace, trace.replace(b"=2 ", b"=3 "),
                        trace.replace(b"60000", b"100000", 1),
                        trace.replace(b"48000", b"96000", 1),
                        trace.replace(b"500000", b"510000", 1)):
                with self.assertRaises(SystemExit):
                    reconnect_memory(bad)


if __name__ == "__main__":
    unittest.main()
