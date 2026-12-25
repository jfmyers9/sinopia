from io import BytesIO
import unittest

from verify_x4_sync import windows


def job(n):
    sample = (b"MEM stage=sync-%s pool=%s free=150000 min_free=12345 "
              b"largest=98304 stack_min_free=1234\r\n")
    return (sample % (b"before", b"internal") + sample % (b"before", b"psram")
            + b"X4 sync station-ready\nX4 sync clock-ready\nX4 tailnet started\n"
            + b"X4 sync tls-start\nX4 tunnel tls-ready\nX4 tunnel request-sent\n"
              b"X4 sync tls-released\nX4 tunnel response status=200\n" * n
            + b"X4 tailnet released\nX4 sync station-released\n"
            + sample % (b"released", b"internal") + sample % (b"released", b"psram")
            + b"X4 sync-window ms=250 measured=true\n")


class SyncTrace(unittest.TestCase):
    def test_distinct_windows(self):
        report = list(windows(BytesIO((b"private\n" + job(1) + job(3)) * 2)))
        self.assertEqual(len(report), 4)
        self.assertIn("tls=3 ms=250 internal=150000 low=12345", report[-1])
        self.assertNotIn("private", str(report))

    def test_reject_missing_or_extra_cycles_and_unmeasured_windows(self):
        pair = job(1) + job(3)
        for trace in (b"", job(1), job(1) * 4, pair + job(3), pair[:-10],
                      pair.replace(b"true", b"false"), pair.replace(b"200", b"500"),
                      pair.replace(b"X4 tailnet released", b""),
                      pair.replace(b"X4 sync tls-start", b"X4 sync tls-start\nX4 sync tls-start")):
            with self.assertRaises(ValueError):
                list(windows(BytesIO(trace)))
