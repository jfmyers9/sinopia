"""Catch missing or duplicated fonts in uncompressed X4 daily app images."""

import argparse
from pathlib import Path

from check_recovery import SLOT, image


FONTS = Path(__file__).resolve().parents[3] / "crates/sinopia-fonts/fonts"


def check(path):
    data = image(path, SLOT)
    for face in ("LiberationSerif-Regular.ttf", "LiberationSans-Regular.ttf"):
        copies = data.count((FONTS / face).read_bytes())
        if copies != 1:
            raise ValueError(f"Expected one copy of {face}, found {copies}")
    return len(data)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apps", nargs="+", type=Path)
    for app in parser.parse_args().apps:
        try:
            print(f"{app.name} ({check(app)} bytes) contains one copy of each font")
        except ValueError as error:
            parser.error(f"{app.name} — {error}")
