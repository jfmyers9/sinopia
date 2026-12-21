# Offline dictionaries for The Tide Clock

From the repository root, use Python 3.10 or newer. The generator needs
only the standard library.

```sh
python3 tools/dictionaries/sample.py target/tide-dictionaries
python3 -B -m unittest discover -s tools/dictionaries -v
```

Choose a fresh output directory. The command creates missing directories
and leaves unrelated files alone. It refuses a symlink as the output
directory and stops if any of the six target names already exists.
Use another directory to generate a second copy.

Each set consists of three uncompressed StarDict 3.0.0 files with the same
stem (`.ifo`, `.idx`, `.dict`). Keep the three files together. Definitions are
plain UTF-8 text with 32-bit offsets and `sametypesequence=m`.

| Stem | Name | Entries | Lookup for “tide” |
| --- | --- | ---: | --- |
| `dictionary` | Tide Clock Words | 12 | The regular rise and fall of the sea. |
| `dictionary2` | Harbour Notes | 9 | The change in sea level that Nell asks her father about. |

Try **The**, **Harbour** and **Bell** from the first heading in
[The Tide Clock](../../examples/the-tide-clock.epub). Switch sets to see
different definitions. Only the second set contains **ladder**. The first
stores `école` and `reader's` exactly, so probes for `ÉCOLE` and `Reader’s`
exercise the reader's spelling fallback.

Sinopia contributors wrote these definitions for this project. They are
included under the [repository's MIT license](../../LICENSE).
