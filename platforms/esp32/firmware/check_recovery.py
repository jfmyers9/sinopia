"""Offline comparison for two full X4 Pro reads and a local CrossPoint build.

Accept only the observed 16 MiB two-slot layout with a single initial app0
selector. A mismatch calls for individual review. Never open a device,
print private data, write images or infer that a restore has been tested.
"""
import argparse
import hashlib
from pathlib import Path
import struct
import zlib

FLASH = 16 << 20
APP = 0x10000
SLOT = 0x640000
TABLE = 0x8000
OTA = 0xe000
EXPECTED = (
    (1, 2, 0x9000, 0x5000),
    (1, 0, OTA, 0x2000),
    (0, 16, APP, SLOT),
    (0, 17, APP + SLOT, SLOT),
    (1, 130, 0xc90000, 0x360000),
    (1, 3, 0xff0000, 0x10000),
)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def read(path, limit):
    require(path.is_file(), "Expected a regular file")
    with path.open("rb") as source:
        data = source.read(limit + 1)
    require(len(data) <= limit, "Unexpected file size")
    return data


def image(path, limit):
    data = read(path, limit)
    require(len(data) >= 80 and data[0] == 0xe9 and data[12:14] == b'\x09\0'
            and data[23] == 1 and hashlib.sha256(data[:-32]).digest() == data[-32:],
            "Invalid ESP32-S3 image header or appended digest")
    return data


def rehearse(raw, app, candidate):
    """Model app-only, sector-erasing replacements on a private memory copy."""
    simulated = bytearray(raw[APP:APP + SLOT])
    for payload in (candidate, app):
        end = (len(payload) + 4095) & ~4095
        require(end <= SLOT, "App would exceed the active slot")
        simulated[:end] = payload.ljust(end, b'\xff')
    require(simulated == raw[APP:APP + SLOT],
            "App-only restore would leave changed bytes in the active slot")


def compare(first, second, build, candidate=None):
    require(not first.samefile(second), "Provide two separate reads")
    raw = read(first, FLASH)
    require(len(raw) == FLASH and raw == read(second, FLASH), "Full flash reads differ or are incomplete")
    table = read(build / "partitions.bin", 0xc00)
    require(len(table) == 0xc00 and table == raw[TABLE:TABLE + len(table)], "Partition table differs")
    for index, expected in enumerate(EXPECTED):
        magic, kind, sub, offset, size, flags = struct.unpack_from("<HBBII16xI", table, 32 * index)
        require(magic == 0x50aa and flags == 0 and (kind, sub, offset, size) == expected,
                "Unexpected partition layout")
    end = 32 * len(EXPECTED)
    require(table[end:end+16] == b'\xeb\xeb' + b'\xff' * 14
            and table[end+16:end+32] == hashlib.md5(table[:end], usedforsecurity=False).digest()
            and table[end+32:] == b'\xff' * (len(table) - end - 32), "Unexpected partition footer")
    # Reject ambiguous or updated OTA records. This tool only recognizes the
    # initial sequence 1, undefined state, and unused second selector.
    entry = raw[OTA:OTA+32]
    require(entry[:28] == b'\x01\0\0\0' + b'\xff' * 24
            and entry[28:] == struct.pack("<I", zlib.crc32(entry[:4], 0xffffffff))
            and raw[OTA+4096:OTA+4096+32] in (b'\xff' * 32, bytes(4) + b'\xff' * 28),
            "Unexpected OTA selector, review both slots")
    boot = image(build / "bootloader.bin", TABLE)
    app = image(build / "firmware.bin", SLOT)
    require(raw[:len(boot)] == boot, "Bootloader differs")
    require(raw[APP:APP + len(app)] == app, "CrossPoint application differs")
    if candidate is not None:
        rehearse(raw, app, image(candidate, len(app)))
    return len(app)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path)
    parser.add_argument("build", type=Path, help="CrossPoint .pio/build/x4pro directory")
    parser.add_argument("--candidate", type=Path,
                        help="simulate replacing app0 then restoring CrossPoint in memory")
    args = parser.parse_args()
    try:
        length = compare(args.first, args.second, args.build, args.candidate)
    except (OSError, ValueError) as exc:
        raise SystemExit(f"Review required. {exc}") from exc
    print(f"Matching reads, table, initial app0 selector, bootloader and {length}-byte application.")
    if args.candidate is not None:
        print("Simulated app-only replacement and restore reproduced the entire slot.")
    print("Offline comparison only. SD data and physical recovery remain separate.")
