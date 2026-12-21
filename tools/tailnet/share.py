"""Build a disposable Sinopia shelf for a local Tailscale Serve proxy."""

import argparse
from contextlib import contextmanager
from pathlib import Path
import re
import sys
import tempfile

import assets
import catalog
import server


def hostname(value: str) -> str:
    """Accept only the Serve machine FQDN, without a scheme, path or port."""
    label = r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?"
    if not value.isascii() or not re.fullmatch(rf"{label}\.{label}\.ts\.net", value.lower()):
        raise argparse.ArgumentTypeError("expected machine.tailnet.ts.net")
    return value.lower()


@contextmanager
def snapshot(web: Path, books: list[Path]):
    """Keep the published bytes independent of edits to the source library."""
    with tempfile.TemporaryDirectory(prefix="sinopia-shelf-") as tmp:
        dest = Path(tmp).resolve()
        files = assets.stage(web, dest)
        selected = catalog.stage(books, dest)
        if files.keys() & selected.keys():
            raise ValueError("overlapping shelf routes")
        files.update(selected)
        for path in files.values():
            if not path.is_file() or not path.is_relative_to(dest) or path.resolve() != path:
                raise ValueError("expected a staged file")
        yield files


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Serve selected EPUBs on loopback. Configure Tailscale Serve separately."
    )
    parser.add_argument("--host", required=True, type=hostname, help="machine.tailnet.ts.net")
    parser.add_argument("--web", type=Path, default=Path("target/web"), help="trusted Web build")
    parser.add_argument("--port", type=int, default=8787, help="local TCP port (default 8787)")
    parser.add_argument("books", nargs="+", type=Path, metavar="EPUB")
    args = parser.parse_args()
    if not 1 <= args.port <= 65535:
        parser.error("port must be between 1 and 65535")
    if len(args.books) > 64:
        parser.error("select at most 64 EPUBs")
    try:
        with snapshot(args.web, args.books) as files:
            with server.make_server(files, args.host, args.port) as httpd:
                print(f"Serving {len(args.books)} selected book(s) at http://127.0.0.1:{args.port}/",
                      flush=True)
                print("Use /opds.xml for OPDS. Stop with Ctrl-C. Tailscale settings are unchanged.",
                      flush=True)
                httpd.serve_forever()
    except KeyboardInterrupt:
        return 0
    except (ValueError, OSError):
        print("Cannot start the shelf. Check the Web build, selected EPUBs, disk space and port.",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
