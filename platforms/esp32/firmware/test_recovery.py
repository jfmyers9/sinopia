"""Synthetic inputs only. No USB, physical media or actual firmware required."""
import hashlib
from pathlib import Path
import struct
import tempfile
import unittest
import zlib

from check_recovery import APP, EXPECTED, FLASH, OTA, TABLE, compare


def fixture():
    data = bytearray(b'\xff') * FLASH
    for i, (kind, subtype, offset, size) in enumerate(EXPECTED):
        struct.pack_into('<HBBII16xI', data, TABLE + i * 32, 0x50aa, kind, subtype, offset, size, 0)
    end = TABLE + 32 * len(EXPECTED)
    data[end:end+2] = b'\xeb\xeb'
    data[end+16:end+32] = hashlib.md5(data[TABLE:end], usedforsecurity=False).digest()
    struct.pack_into('<I', data, OTA, 1)
    struct.pack_into('<I', data, OTA+28, zlib.crc32(data[OTA:OTA+4], 0xffffffff))
    for i, offset in enumerate((0, APP)):
        header = bytearray(64)
        header[0], header[12], header[23], header[32] = 0xe9, 9, 1, i
        data[offset:offset+96] = header + hashlib.sha256(header).digest()
    return data


class Recovery(unittest.TestCase):
    def test_exact_match_and_refusals(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            a, b = root / 'first', root / 'second'
            data = fixture()
            a.write_bytes(data)
            b.write_bytes(data)
            (root / 'partitions.bin').write_bytes(data[TABLE:TABLE+0xc00])
            (root / 'bootloader.bin').write_bytes(data[:96])
            (root / 'firmware.bin').write_bytes(data[APP:APP+96])
            self.assertEqual(compare(a, b, root), 96)
            candidate = root / 'candidate.bin'
            candidate.write_bytes(data[APP:APP+48] + hashlib.sha256(data[APP:APP+48]).digest())
            self.assertEqual(compare(a, b, root, candidate), 96)
            candidate.write_bytes(candidate.read_bytes() + bytes(17))
            with self.assertRaisesRegex(ValueError, "size"):
                compare(a, b, root, candidate)
            candidate.write_bytes(bytes(96))
            with self.assertRaisesRegex(ValueError, "digest"):
                compare(a, b, root, candidate)
            # An app-only restore erases the final partial sector. A matching
            # app prefix alone cannot establish that the tail is recoverable.
            candidate.write_bytes(data[APP:APP+96])
            for path in (a, b):
                with path.open('r+b') as stream:
                    stream.seek(APP + 4095)
                    stream.write(b'\x00')
            with self.assertRaisesRegex(ValueError, "changed bytes"):
                compare(a, b, root, candidate)
            a.write_bytes(data)
            b.write_bytes(data)
            with self.assertRaisesRegex(ValueError, "separate"):
                compare(a, a, root)
            b.write_bytes(data[:-1])
            with self.assertRaisesRegex(ValueError, "incomplete"):
                compare(a, b, root)
            b.write_bytes(data)
            for offset, reason in [(0, 'Bootloader'), (TABLE, 'table'), (OTA+28, 'selector'),
                                   (OTA+4096, 'selector'), (APP+60, 'application')]:
                with self.subTest(offset=offset):
                    for path in (a, b):
                        with path.open('r+b') as stream:
                            stream.seek(offset)
                            stream.write(bytes([data[offset] ^ 1]))
                    with self.assertRaisesRegex(ValueError, reason):
                        compare(a, b, root)
                    for path in (a, b):
                        with path.open('r+b') as stream:
                            stream.seek(offset)
                            stream.write(data[offset:offset+1])


if __name__ == '__main__':
    unittest.main()
