# The Tide Clock · offline KOReader and BookOrbit experiment

**No real KOReader position captures yet.** KOReader and crengine were unavailable
on the test host. The [passages](synthetic.tsv) use **synthetic** XPointers
based on upstream source. The [file digests](upstream.tsv) are actual outputs
of KOReader's Lua function. Sinopia IDs, normalized bytes and containing pages
come from the production streaming reader. No account, server or sync is used.

## Run

From the repository root, use Python 3.10+ (standard library), the repository
Rust toolchain and cached Cargo dependencies. On a clean connected development
machine, `cargo fetch --locked --manifest-path tools/koreader/Cargo.toml`
can populate the cache first. The following commands run offline.

```sh
cd tools/koreader
python3 -m unittest -v
python3 compat.py --prepare
python3 compat.py --pointer '/body/DocFragment[2]/body/p[1]/em/text().0'
python3 compat.py --position 1 439
```

`--prepare` regenerates disposable copies in `target/books/` and prints
filename, binary digest and local BookId. Copy the files elsewhere before
using them in a client. The two conversion commands always use the bundled
original and show both predicted spellings and the text starting at that byte.
For example, `--position 0 641` exits with a review error.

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

### Passage results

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
  markup is modeled. It assumes crengine retains the inline spaces and node
  splits. CSS, alternate DOM repairs, collapsed whitespace, astral characters
  and combining marks lack client evidence. Normalized bytes must match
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
