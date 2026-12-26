# The Tide Clock · offline KOReader and BookOrbit experiment

**Real crengine page bookmarks and reverse lookups are available** in the
[engine capture](interop/crengine.tsv). The [passages](synthetic.tsv) remain
synthetic test inputs. The [file digests](upstream.tsv) are outputs of
KOReader's Lua function. Sinopia IDs, normalized bytes and containing pages
come from the production streaming reader. The full KOReader app, sidecar
persistence and live sync remain untested. No account or server is used.

## Run

From the repository root, use Python 3.10+ (standard library), the repository
Rust toolchain and cached Cargo dependencies. On a clean connected development
machine, `cargo fetch --locked --manifest-path tools/koreader/Cargo.toml`
can populate the cache first. The following commands run offline.

```sh
cd tools/koreader
python3 -m unittest -v
python3 -B interop/check.py
python3 compat.py --prepare
python3 compat.py --pointer '/body/DocFragment[2]/body/p[1]/em/text().0'
python3 compat.py --position 1 439
```

`--prepare` regenerates disposable copies in `target/books/` and prints
filename, binary digest and local BookId. Copy the files elsewhere before
using them in a client. The two conversion commands always use the bundled
original and show both predicted spellings and the text starting at that byte.
For example, `--position 0 641` exits with a review error.

## Independent crengine check

The [C++ probe](interop/probe.cpp) loaded a fresh copy of
[`the-tide-clock.epub`](../../examples/the-tide-clock.epub) with
[KOReader crengine 3bf141c8](https://github.com/koreader/crengine/commit/3bf141c8f963338121cf5abb3698a3bf6d7181c8).
It follows [KOReader's Lua bindings](https://github.com/koreader/koreader-base/blob/master/cre.cpp)
for `getXPointer` and `gotoXPointer`. It first paginates the book and reads
`getBookmark().toString()` on every page, before consuming any predicted
paths. Then it calls `createXPointer`, reads the resolved node and suffix,
calls `goToBookmark` and `SetPos(xp.toPoint().y)`, and reads the bookmark
again. The [page algorithm](https://github.com/koreader/crengine/blob/3bf141c8f963338121cf5abb3698a3bf6d7181c8/crengine/src/lvdocview.cpp)
looks for a logical start on the page. The second bookmark can precede the
input word.

| Requested DOM | Font px | Pages including Contents | Reverse checks |
| --- | ---: | ---: | ---: |
| 20260812 | 24 | 7 | 3,702 |
| 20260812 | 32 | 10 | 3,702 |
| 20240114 | 24 | 7 | 3,702 |
| 20240114 | 32 | 10 | 3,702 |

Both DOM settings ran on the same engine. The older setting requests
compatibility mode. All 1,851 source character starts resolved with both
explicit and compact indices in every run. Each resolved pointer, text
suffix, containing page and post-jump bookmark matched. The comparison uses
`compat.py` for candidate paths and Sinopia's normalized text for bytes.
It exercises the fixture model independently of the production sync adapter.

- The non-linear Contents page occupied `DocFragment[1]` in every run.
  The three linear chapters were fragments 2, 3 and 4. The first page
  has no Sinopia chapter or byte. It should stay unmapped.
- At 32 px, chapter 0 byte 260 was a page start in the second direct text
  node after the emphasis. The current engine emitted
  `/body[1]/DocFragment[2]/body[1]/p[1]/text()[2].203`. Compatibility mode
  emitted `/body/DocFragment[2]/body/p[1]/text()[2].203`.
- At 24 px, chapter 1 byte 439 (`p[5]/text()[1].25`) resolved to “need the
  other key.” The jump landed on page 3 at “The Green Buoy”. Page 4
  began at byte 448 (`.34`), “other key.” Keep the requested passage
  distinct from a subsequently observed page bookmark.
- A separate disposable copy prepended U+1F30A, U+0065 and U+0301 to
  “sea” inside the emphasis. Offsets 0, 1, 2 and 3 selected UTF-8 bytes
  54, 58, 59 and 61 respectively. Both spellings passed all four checks
  in DOM 20260812 at 24 px. Offset 3 reached “sea” after three Unicode
  scalars, four UTF-16 units and seven bytes. This tests DOM resolution,
  without making a claim about glyph display.

### Capture format and reproduction

In [crengine.tsv](interop/crengine.tsv), `page` rows record all 34 engine
bookmarks. The 19 `goto` rows record the resolved pointer and destination
page for the [synthetic inputs](synthetic.tsv) keyed by chapter and byte
at 24 px in DOM 20260812. Look up the `page` row for that DOM, size and
page to see the bookmark after the jump. Pages, chapters, bytes and text
offsets start at zero. Sibling indices start at one. Excerpts are JSON
strings of up to 28 scalars, limited to the resolved text node. Chapter
and byte are Sinopia annotations. Only original-book results are stored.

`python3 -B interop/check.py` replays the saved rows offline and restores
the mapped page starts with Sinopia at 18 and 32 px. To repeat the engine
run, supply these two upstream inputs locally. The [builder](interop/build.py)
checks their SHA-256 digests before unpacking or compiling. The
[checker](interop/check.py) also pins the book and bundled font digests.

- [crengine source archive at 3bf141c8](https://codeload.github.com/koreader/crengine/tar.gz/3bf141c8f963338121cf5abb3698a3bf6d7181c8)
- [xxhash.h from xxHash v0.8.3](https://raw.githubusercontent.com/Cyan4973/xxHash/v0.8.3/xxhash.h)

From `tools/koreader`, with the inputs available under the indicated names,
run the following command. The build and book copies use a temporary
directory. No engine download or installation occurs.

```sh
python3 -B interop/check.py --engine /path/to/cre.tar.gz /path/to/xxhash.h
```

The recorded host was macOS arm64 with Apple Clang 21, C++17, tar,
pkg-config and zlib. The pkg-config versions were freetype2 26.6.20,
libpng 1.6.59, libjpeg 3.2.0, harfbuzz 14.5.1, fribidi 1.0.17,
libutf8proc 2.12.0 and libzstd 1.5.7. The probe uses one 340 × 420 page,
Liberation Serif Regular, no header or cover, simple block CSS and a page
break before each fragment. It omits libunibreak. Other libraries, fonts,
styles or KOReader settings may change page breaks. Investigate differences
before replacing any capture.

### Wrapped text and spine changes

Run the manual transfer regressions from `tools/koreader` with
`cargo test --offline --locked --manifest-path kosync/Cargo.toml --test protocol -- manual::wrapped`.
Python generates disposable EPUBs from the bundled book. These variants
are synthetic. The optional `--engine` command above adds 16 lookups on
two of them. Only the original has saved crengine observations.

The first variant replaces one space after “We’ll” with a line feed.
The second also nests the prose in a division and section and moves the
non-linear Contents, shifting the target from fragment 3 to 2. Both service
fixtures use the copy's own digest, restore byte 448 and publish byte 439
with read-back. The mapper counts an isolated line feed within prose only
if the reader emits exactly one space. It never targets that generated
space. Trailing indentation leaves earlier character offsets intact.

A third copy indents the next line. Its normalized chapter is identical,
but its file identity changes and its offsets can drift. Manual review
reports `WrongDocument` on a changed identity, `LocalUnmapped` when the
saved position cannot be encoded and `RemoteUnmapped` when the returned
pointer cannot be resolved uniquely. These cases produce no restore
candidate or PUT. The server percentage cannot override them.

## What passed

| File | Bytes | KOReader partial MD5 | Sinopia BookId |
| --- | ---: | --- | --- |
| the-tide-clock.epub | 3417 | cb7cb42d05988b4a87504f2163a6af36 | 9ad7e5a436520384 |
| renamed.epub | 3417 | cb7cb42d05988b4a87504f2163a6af36 | 9ad7e5a436520384 |
| repacked.epub | 4801 | 7440f7f5d3b305709a8720e6f4c824b4 | 9ad7e5a436520384 |

Repacking stores every ZIP member uncompressed with fixed metadata. The suite
compares every uncompressed entry. [KOReader util.partialMD5](https://github.com/koreader/koreader/blob/master/frontend/util.lua)
reads up to 1024 bytes at 0, 1024, 4096, 16384 and successive powers of four
through 1 GiB, stopping on an empty read. LuaJIT's initial negative shift yields
zero. Only the first 2048 bytes contribute for the original. Changing an
unsampled byte can preserve the digest. Keep the digest per file and preserve
the local [Publication key](../../crates/sinopia-core/src/epub/publication.rs).

[Stock KOSync](https://github.com/koreader/koreader/blob/master/plugins/kosync.koplugin/main.lua)
defaults to binary matching via the [cached checksum](https://github.com/koreader/koreader/blob/master/frontend/apps/reader/readerui.lua)
and also offers filename matching. [BookOrbit's progress plugin](https://github.com/bookorbit/bookorbit/blob/main/koreader-plugin/bookorbit.koplugin/bookorbit_progress_sync.lua)
uses binary matching, recomputes on first access and can repair stale metadata.
A [BookOrbit library match](https://github.com/bookorbit/bookorbit/blob/main/koreader-plugin/README.md)
is still unverified. A server must already know the relevant digest.

### Synthetic passage results

All 19 fixed rows passed in both directions. Each target also restored into
the matching Sinopia chapter and page text at 18 and 32 px on a 340 × 420
frame. Selected examples below use zero-based chapter and UTF-8 byte.
The fragment numbers include the non-linear nav document at fragment 1.

| Chapter, byte | Fragment | Expected passage or boundary |
| --- | --- | --- |
| 0, 54 and 55 | 2 | “sea went missing” and one character into the emphasis |
| 0, 58 | 2 | “went missing” in the second direct text node after emphasis |
| 0, 640 → 1, 0 | 2 → 3 | Final period of “coming on.” → “The Green Buoy” |
| 1, 58 | 3 | “How far out” at character 36 after curly quotes |
| 1, 124 and 161 | 3 | “the green buoy” in two different paragraphs |
| 1, 439 | 3 | “need the other key.” after “We’ll” |
| 1, 797 → 2, 0 | 3 → 4 | “street.” → “The Other Key” |
| 2, 439 and 469 | 4 | “we ought to wait for the post.” and its closing quote |

The exhaustive synthetic check maps 635 + 764 + 452 = 1,851 character
starts in both spellings. Of 1,920 normalized bytes, 29 are generated
newlines and 40 are UTF-8 continuation bytes. Neither has a source character
start. The converter also declines non-linear nav, missing or ambiguous nodes,
element offsets, end-of-node positions (even when crengine accepts them),
and normalization drift. For example, `em/text().3` is after “sea” and
cannot be distinguished from the start of the following text by a single
local byte. The prototype uses the following node for byte 57 and rejects
the end pointer. Byte 641 is the generated final newline of chapter 0.

### Basis and limits

- [crengine's EPUB loader](https://github.com/koreader/crengine/blob/master/crengine/src/epubfmt.cpp)
  builds a body with a DocFragment per spine item, including non-linear
  items. [The DOM writer and ldomXPointer::toStringV2](https://github.com/koreader/crengine/blob/master/crengine/src/lvtinydom.cpp)
  wrap each original body, count matching siblings from one and use offsets
  into 32-bit text. The model counts Unicode code points from zero within
  a text node. DOM versions from 20260812 include explicit first indices.
  Earlier normalized paths omit indices for singletons. Older unnormalized
  DOMs and mixed spellings are outside this experiment.
- The replay reads the container and OPF, resolves percent-encoded paths in
  spine order and parses one chapter. It caps each XML input at 64 KiB and
  stores one range per text node. Only the fixture's simple h1, p and em
  markup is modeled. The engine run confirms inline spaces and node splits
  on this sample. General CSS, alternate DOM repairs and whitespace
  collapsing remain unverified. Normalized bytes must match
  `Publication::open_chapter` exactly. The host probe loads the small archive
  in memory. This is a trusted fixture test, without a device memory claim.
- [ReaderRolling](https://github.com/koreader/koreader/blob/master/frontend/apps/reader/modules/readerrolling.lua)
  supplies the live XPointer and persists `last_xpointer`. A page anchor
  can land earlier than a selected word. Preserve the original
  [ReadingPosition](../../crates/sinopia-core/src/position.rs) across reflow.
  A future adapter should preview the passage before calling
  `TextReader::try_restore_position`. Keep ambiguous positions for review,
  skip automatic writes and never substitute chapter percentage for whole-book
  progress. Server fallback, conflicts and reading events are outside this test.

## Optional upstream Lua check

With LuaJIT 2.1 and trusted copies of these sources, put them under
`target/upstream/` using the names below. The recorded hashes in
[upstream.sha256](upstream.sha256) identify the exact inputs used here.
Branch links can move. Investigate changes before running different sources.

| Local file | Source |
| --- | --- |
| util.lua | [KOReader frontend](https://raw.githubusercontent.com/koreader/koreader/master/frontend/util.lua) |
| sha2.lua | [KOReader base](https://raw.githubusercontent.com/koreader/koreader-base/master/ffi/sha2.lua) |
| kosync.lua | [Stock sync plugin](https://raw.githubusercontent.com/koreader/koreader/master/plugins/kosync.koplugin/main.lua) |
| bookorbit_progress_sync.lua | [BookOrbit progress](https://raw.githubusercontent.com/bookorbit/bookorbit/main/koreader-plugin/bookorbit.koplugin/bookorbit_progress_sync.lua) |

```sh
python3 compat.py --prepare
shasum -a 256 -c upstream.sha256 && luajit upstream.lua
```

The harness runs the extracted functions with in-memory settings and an
event recorder. Both plugins passed the three identity checks, including
a stale checksum repaired by BookOrbit and then read by KOSync. Both
forwarded all 19 synthetic strings from a mock rolling reader and dispatched
`GotoXPointer` unchanged. This checks plugin wiring only. No DOM resolution
or server call occurs.

## Real-client validation still required

1. Use an offline KOReader test profile with no accounts or sync configured.
   Record the build, device, font, size, viewport and reading mode. Use fresh
   copies in separate empty directories with metadata stored beside the book.
   Open and close each file independently. Avoid inheriting a sidecar by hash
   by using clean profiles for each file if necessary.
2. Read each [sidecar](https://github.com/koreader/koreader/blob/master/frontend/docsettings.lua)
   as text, typically `<stem>.sdr/metadata.epub.lua`. Compare
   `partial_md5_checksum` with the table. Record `cre_dom_version`.
3. On the original, move to the last page of chapter one, then the next
   heading. Close fully at each stop and copy `last_xpointer` plus the
   visible sentence. Also highlight “sea”, “went missing” and “need the other
   key” separately. Record annotation start pointers (`pos0` when present)
   separately from page progress. Run each through `--pointer` and check the
   chapter, byte and passage. Keep rejected raw values and reason.
4. For the reverse direction, close KOReader, back up the disposable sidecar
   and replace only its `last_xpointer` string with the corresponding
   `--position` output for its DOM version. Reopen and verify the intended
   sentence is on screen. Close, record the saved pointer again and distinguish
   page snapping from an exact word match. Repeat at a second font size.
5. Save observations separately from `synthetic.tsv` with file digest, build,
   DOM version, layout, pointer kind, raw input and output, actual sentence,
   expected chapter/byte and verdict. Keep only fixture data. A rejected or
   approximate mapping remains unverified for automatic sync.
