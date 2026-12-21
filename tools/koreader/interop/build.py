"""Build a disposable host probe from two local, pinned inputs. No fetching."""

from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
from pathlib import Path
import re
import shlex
import subprocess


def checked(path, digest):
    data = path.read_bytes()
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"wrong SHA-256 for {path}")
    return data


def build(work, archive, xxhash):
    # Only unpack the exact reviewed upstream source archive.
    source = checked(archive, "3749b8f5e62b9f3333615a5cbd7c6b7dc1fc1533646178d985638ad6d1b35d4a")
    header = checked(xxhash, "17973c0dc49d9854ca26caa191f0e12f7a424b68858d9a78de3860d959d85e4b")
    subprocess.run(["tar", "-xzf", "-", "--strip-components=1"], cwd=work,
                   input=source, check=True)
    (work / "xxhash.h").write_bytes(header)
    engine = work / "crengine"
    template = (engine / "include/crsetup.h.cmake").read_text()
    enabled = {"ZLIB", "ZSTD", "FREETYPE", "HARFBUZZ", "FRIBIDI", "UTF8PROC",
               "OWN_MEM_MAN", "LIBPNG", "LIBJPEG", "GIF", "MATHML"}
    config = re.sub(r"^#cmakedefine.*$", "", template, flags=re.MULTILINE)
    config = re.sub(r"@USE_(\w+)@", lambda m: "1" if m[1] in enabled else "0", config)
    (work / "crsetup.h").write_text(config)

    def flags(option):
        packages = "freetype2 libpng libjpeg harfbuzz fribidi libutf8proc libzstd".split()
        return shlex.split(subprocess.check_output(
            ["pkg-config", option, *packages], text=True))

    # Single-threaded engine, no GUI, platform backends or Markdown.
    skip = {"crconcurrent", "crgui", "crskin", "crtest", "mdfmt", "w32utils", "s32utils", "xutils"}
    sources = [p for p in sorted((engine / "src").glob("*.cpp")) if p.stem not in skip]
    sources += [engine / "qimagescale/qimagescale.cpp", Path(__file__).resolve().with_name("probe.cpp")]
    compiler = ["clang++", "-std=c++17", "-O0", "-DXXH_INLINE_ALL", "-DCR_EMULATE_GETTEXT=1",
                "-I.", "-Icrengine/include", "-Icrengine/qimagescale", *flags("--cflags")]

    def compile_one(path):
        obj = path.stem + ".o"
        subprocess.run([*compiler, "-c", path, "-o", obj], cwd=work, check=True)
        return obj

    with ThreadPoolExecutor(max_workers=4) as pool:
        objects = list(pool.map(compile_one, sources))
    subprocess.run(["clang++", *objects, *flags("--libs"), "-lz", "-o", "probe"],
                   cwd=work, check=True)
