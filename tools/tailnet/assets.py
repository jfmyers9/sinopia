"""Snapshot the trusted Web build for the private shelf."""

import os
from pathlib import Path
import stat


# Keep this list explicit even for public/ files. Build directories can contain
# stale output, debugging files and private reader data.
_REQUIRED = (
    "index.html",
    "mark.svg",
    "coast.svg",
    "reader.css",
    "reader.js",
    "books.mjs",
    "cache.mjs",
    "dictionary.css",
    "dictionary.mjs",
    "library.css",
    "library.mjs",
    "notes.mjs",
    "position.mjs",
    "preferences.mjs",
    "statistics.css",
    "statistics.mjs",
    "sync.mjs",
    "sinopia_web.js",
    "sinopia_web_bg.wasm",
    "font-license.txt",
    "the-tide-clock.epub",
    "the-tide-clock.txt",
)
_SHELF = ("shelf.mjs", "shelf.css")
_WORKER = "offline.js"
_REFERENCED = _SHELF + (_WORKER,)
_OVERLAP = max(map(len, _REFERENCED)) - 1
_CHUNK = 64 * 1024


def _open_input(path, flags):
    # Keep a replacement symlink or FIFO from redirecting or blocking the copy.
    return os.open(path, flags | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))


def _check_snapshot(fd: int, info: os.stat_result, name: str) -> None:
    current = os.fstat(fd)
    if (
        not os.path.samestat(current, info)
        or current.st_nlink != 1
        or current.st_size != info.st_size
        or current.st_mtime_ns != info.st_mtime_ns
    ):
        raise ValueError(f"Web asset changed during staging {name}")


def _copy(source: Path, info: os.stat_result, target: Path) -> set[str]:
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or not info.st_size:
        raise ValueError(f"Expected a nonempty regular file with one link for {source.name}")

    references = set()
    scan = source.suffix in (".html", ".css", ".js", ".mjs")
    with open(source, "rb", opener=_open_input) as src:
        _check_snapshot(src.fileno(), info, source.name)
        with target.open("xb") as dst:
            remaining = info.st_size
            tail = b""
            while remaining:
                block = src.read(min(remaining, _CHUNK))
                if not block:
                    raise ValueError(f"Truncated Web asset {source.name}")
                dst.write(block)
                remaining -= len(block)
                if scan:
                    # Look for literal references even across block boundaries.
                    window = tail + block
                    for name in _REFERENCED:
                        if name.encode() in window:
                            references.add(name)
                    tail = window[-_OVERLAP:]

        _check_snapshot(src.fileno(), info, source.name)
    return references


def stage(web: Path, dest: Path) -> dict[str, Path]:
    """Copy only reader assets. The caller owns the private directory and cleanup."""
    if not stat.S_ISDIR(web.lstat().st_mode) or not stat.S_ISDIR(dest.lstat().st_mode):
        raise ValueError("Expected Web and staging directories without symlinks")
    dest = dest.resolve(strict=True)
    files = {}
    references = set()
    for name in _REQUIRED + _REFERENCED:
        # Never publish a stale service worker alongside an older reader.
        if name == _WORKER and name not in references:
            continue
        source = web / name
        try:
            info = source.lstat()
        except FileNotFoundError:
            if name in _SHELF:
                continue
            raise
        target = dest / name
        references.update(_copy(source, info, target))
        files["/" + name] = target

    for name in references:
        if "/" + name not in files:
            raise ValueError(f"Web build references missing {name}")
    files["/"] = files["/index.html"]
    return files
