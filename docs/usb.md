# X4 Pro USB transfers

## USB Drive

On the full X4 Pro build, connect a **trusted computer** with a USB data
cable. Close any serial monitor. Choose **Home → Settings → Device & USB
→ USB transfer → USB Drive**. Plugging in the cable alone never shares files.

Sinopia saves your place, closes the filesystem and switches the USB port
from serial to mass storage. Look under **Locations** in Finder for the
card's existing volume name. The computer has read and write access to
the **entire microSD**, including reading history, saved passwords and files
from other firmware. Internal flash stays private. Keep a backup. Decline
any request to initialize, erase or format the card.

| Copy to | Files |
| --- | --- |
| `/Books/` | DRM-free EPUBs |
| `/Sinopia/Fonts/` | Standalone TrueType fonts |
| `/Sinopia/` | [Compatible StarDict files](dictionaries.md#install-on-a-device) named `dictionary.dict`, `dictionary.idx` and `dictionary.ifo`. Use an empty slot and copy the `.ifo` last. |

Wait for the copy to finish and **eject the volume in Finder** before
unplugging. Sinopia restarts after the computer sends the eject command.
The serial port is unavailable while sharing. Power and touch do not
interrupt the computer's access. With no host configuration, the reader
restarts after one minute. Once connected it waits for eject indefinitely.
If the computer has ejected the disk but the reader remains on USB Drive,
unplug and press Reset. Never reset during a transfer.

## Serial transfer

Use **Serial transfer** (called **Start transfer** on earlier builds) for
the guided font and sleep image installers. You need a USB data cable, a Mac
or Linux computer and the [full X4 Pro firmware](../platforms/esp32/README.md#physical-x4-pro)
from round 37 or later. The round 36 app cannot receive files. This flow
has installed Bookerly Regular and Literata Regular on a physical X4 Pro.
An intermittent loss of touch after transfer was reported on that build.
The automatic touch recovery fix awaits a physical retest.

## Export diagnostics

Round 43 and later can keep a small local history for troubleshooting.
Recording starts **off**. It does not start Wi-Fi, change reading statistics
or send anything automatically. On the X4 Pro, open **Home → Settings →
Device & USB → Diagnostics**. Turn recording on and use the reader normally.
For a battery comparison, sleep and wake once after enabling, then keep USB
unplugged until after the next wake.

1. On macOS or Linux, build with `cargo build --locked -p sinopia --bin sinopia`.
   Close any serial monitor and connect a trusted computer.
2. Choose **Export via USB** in Diagnostics. At **Waiting for computer**,
   run the following with a new filename on a local filesystem that supports
   hard links. Use `--port DEVICE` to select a specific port if necessary.

   ```sh
   target/debug/sinopia export-diagnostics "$HOME/x4-diagnostics.csv"
   ```

3. Wait for **Diagnostics saved** on the computer. The command checks the
   schema and transfer checksum before publishing an owner-only file. It
   refuses to overwrite an existing destination. Cancel on the reader to
   close the port. Export leaves the history intact.
4. Turn recording off to stop collecting samples. **Clear history** asks for
   confirmation and removes the saved and buffered history. It leaves the
   recording preference unchanged. Keep the CSV private and outside Git.

The latest 256 events include numeric measurements and fixed event names.
The files are unencrypted. Times can reveal reading habits. There are no
titles, page positions, text, device identifiers, account details, input
coordinates or raw console lines. An empty history exports only the header.
An unexpected reset can lose the current batch of up to 31 pending samples.
A failed history write can drop a batch. The reader still tries to save the
book and sleep. Export soon after a problem to avoid rolling it out.

### Reading the CSV

`elapsed_ms` counts from the start of the current reader instance and
restarts on a cold wake or remount. Rows are in recording order. UTC
values are Unix seconds, with 0 for unavailable time. Unused fields are 0.

| Event | a | b | c | d |
| --- | --- | --- | --- | --- |
| Recording | 1 on, 0 off | | | |
| Boot | ESP-IDF reset reason | Wake cause | UTC | |
| Battery | 0 startup, 1 saved for sleep | Percent or 255 unknown | 1 charging | UTC |
| Turn | Whole step ms | Display ms | 1 partial, 0 full | |
| Memory | Free internal bytes | Largest free internal block | Free PSRAM bytes | Minimum free task stack bytes |
| Touch | 0 unavailable or retry, 1 recovered | 0 unavailable at start, 1 first retry, or retries before recovery (max 255) | | |
| SaveFailed | 1 position, 2 typography, 3 checkpoint, 4 light, 5 bookmark or highlight | | | |
| Cover | 1 Home, 2 sleep, 3 Library | Failure code | | |

A Boot row after a completed startup distinguishes power-on (1), panic (4),
watchdog (5–7), deep sleep (8) and brownout (9). Wake cause 3 means EXT1.
A pre-sleep battery sample alone cannot prove the board entered sleep.
Compare it with the next deep-sleep boot and startup reading. Discard
intervals with USB, charging or unknown levels. Turn timing excludes the
wait for physical input and subsequent diagnostic writes. Memory samples
come from startup and every eighth accepted page turn.

Cover codes distinguish absent art or no current book (1), memory pressure
(2), EPUB source limits including the encoded size (3), decoder limits
including dimensions (4), unsupported encoding (5), metadata or wrapper
problems (6), read failure (7) and invalid or other artwork (8). A shelf
update groups failures of the same kind.

## Install a sleep image

Use **Device & USB → Sleep screen** on a build with sleep image support.
A Mac or Linux computer converts
a still PNG or JPEG to a centered, one-bit image before transfer. A portrait
image with a 3:5 aspect ratio fills the panel without cropping. The source
can be up to 4 MiB, 4096 pixels per side and 8,388,608 pixels in total.

1. Build the default desktop command with
   `cargo build --locked -p sinopia --bin sinopia`.
2. Close the serial monitor. Connect the USB data cable and open
   **Home → Settings → Device & USB → Sleep screen → USB transfer → Serial transfer**.
3. At **Waiting for file**, run the following with your actual image path.

   ```sh
   target/debug/sinopia install-sleep-image ~/Pictures/sleep.png
   ```

4. Choose **Use for sleep** to switch to Custom image or **Done** to keep
   the current mode. The upload replaces the one custom picture. If Custom
   image is already selected, the new picture appears at the next sleep.

Return to **Sleep screen** to choose **Book cover** (default), **Custom
image** or **Minimal**. The reader uses Minimal when the selected artwork
is unavailable. Neither the source photo nor its metadata is sent.

## Install a font

1. Build the desktop command from the repository root before opening the
   transfer screen. Run `cargo build --locked -p sinopia --bin sinopia`.
2. Close any serial monitor, connect the reader to a trusted computer and
   choose **Home → Settings → Device & USB → USB transfer → Serial transfer**.
   **Reading defaults → Install via USB** also works from round 37.
3. When **Waiting for file** or **Waiting for font** appears, run the following within two minutes.
   Use the actual path to a standalone TrueType font you have permission to use.

   ```sh
   target/debug/sinopia install-font ~/Downloads/Literata-Regular.ttf
   ```

4. Wait for **Font installed** and check the sample. Choose **Use as default**
   or **Done**. You can also preview the face later under **Installed fonts**.
   If only **Sleep to load font** appears, sleep and wake with Power before
   choosing the font in **Reading defaults**.
5. To add another face, start a new transfer and run the command again.
   A book with its own override keeps it until you choose **Text & layout
   → Use reading defaults** in that book.

The command looks for a single `/dev/cu.usbmodem*` or `/dev/ttyACM*`.
If several ports match, append `--port /dev/cu.usbmodem101` or
`--port /dev/ttyACM0` using the reader's actual port. Stop other tools
first. The port lock is advisory. The command shows transfer progress on
an interactive terminal. The reader redraws at the start, halfway point and result.

## Limits and interruptions

- Use a short filename like `Bookerly-Regular.ttf`. The reader accepts
  four custom faces, at most 1.5 MiB each and 2 MiB combined. Existing
  candidate files count toward these limits even if damaged. The installer
  refuses duplicate content and name collisions. It cannot remove fonts.
- **Cancel**, Home or Power can stop a partial upload. The default desktop
  build also handles Ctrl-C. Once the final save starts, allow it to finish.
  If the connection drops at that point, check the reader for **Font installed**
  or check the font list after sleep and wake. The command never retries.
- The reader accepts one file per visit and closes the session on completion,
  cancellation, error or timeout. An idle session expires after 30 seconds
  once the handshake completes. The reader caps a session at ten minutes.
  Use only trusted files and computers. The cable carries plain data and
  the protocol has no account, directory listing or arbitrary file access.

## Reproduce the host check

Run `cargo test --locked -p sinopia --test usb_font`. The test connects the
desktop binary to the X4 daily reader through a private pseudo-terminal.
Set `SINOPIA_TEST_TTF` to a local TTF path to exercise a different font.
The test uses a temporary card, a fresh boot catalog and no physical ports.

## Serial protocol v1

Use the USB serial port in raw mode at 115200 8N1. Each request and
reply is one ASCII line terminated by LF (accept CRLF). Stop and wait
for each matching response. Ignore unrelated diagnostic lines. Never
echo untrusted lines or include a path. Only send file data after READY
and ACK. A fresh 16-character lowercase hex client ID distinguishes
replies from stale console output. It is not authentication.

| Host | Reader |
| --- | --- |
| `SNP1 id HELLO` | `SNP1 id READY` |
| `SNP1 id BEGIN size crc name` | `SNP1 id ACK 0` |
| `SNP1 id DATA offset hex` | `SNP1 id ACK next` |
| `SNP1 id END` | `SNP1 id OK` |
| `SNP1 id CANCEL` | `SNP1 id ERR CANCELLED` |

Use unsigned decimal byte counts and offsets. Encode CRC-32 (IEEE, as
in crc32fast) over the whole file in eight lowercase hex digits. Encode
1–512 data bytes per packet using lowercase hex. For a font, send a filename
with a .ttf extension (case insensitive), 1–60 ASCII stem characters
from letters, digits, hyphen and underscore. Start with a letter or
digit. Exclude Windows device names. File length is 12–1572864 bytes.
Existing fonts cannot be overwritten. Device & USB also accepts the reserved
name `sleep.mono` with exactly 48,000 bytes, 480 × 800 packed top to bottom,
MSB first, white bit 1. It has a single fixed destination. The font-only
editor rejects this name. One upload per session. Maximum line length is 1100 bytes
including terminator. A short read may split a line anywhere.

Terminal failures use `SNP1 id ERR code`. Codes are NAME, SIZE, INVALID,
FULL, EXISTS, STORAGE, MEMORY, PROTOCOL, CHECKSUM, TIMEOUT, CANCELLED.
No automatic resends. After losing the final acknowledgement the host
must report an uncertain result. Check the reader before retrying.

### Diagnostic transfer

Only the dedicated export screen accepts `EXPORT`. It snapshots the
validated history before opening the port. It rejects uploads. Ordinary
upload sessions cannot export diagnostics. Each line uses the same
`SNP1 id` prefix and LF terminator as uploads.

| Host | Reader |
| --- | --- |
| `EXPORT` | `CSV size crc` |
| `READ offset` | `D offset hex` |
| `END crc` | `OK` |
| `CANCEL` | `ERR CANCELLED` |

Request each next offset in order, starting at zero. Data replies carry
16 bytes except for the last chunk. Each reply fits in 64 bytes. The
host checks the entire snapshot before acknowledging its CRC. A reader
receipt only confirms transmission. The computer must still save the file.
