# X4 Pro USB transfers

Leave the microSD card in the reader. You need a USB data cable, a Mac
or Linux computer and the [full X4 Pro firmware](../platforms/esp32/README.md#physical-x4-pro)
from round 37 or later. The round 36 app cannot receive files. This flow
has installed Bookerly Regular and Literata Regular on a physical X4 Pro.
An intermittent loss of touch after transfer was reported on that build.
The automatic touch recovery fix awaits a physical retest.

## Install a sleep image

Use a build with **Device & USB → Sleep screen**. The installed interface
build at `95f636d` predates this feature. A Mac or Linux computer converts
a still PNG or JPEG to a centered, one-bit image before transfer. A portrait
image with a 3:5 aspect ratio fills the panel without cropping. The source
can be up to 4 MiB, 4096 pixels per side and 8,388,608 pixels in total.

1. Build the default desktop command with
   `cargo build --locked -p sinopia --bin sinopia`.
2. Close the serial monitor. Connect the USB data cable and open
   **Home → Settings → Device & USB → Sleep screen → USB transfer → Start transfer**.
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
   choose **Home → Settings → Device & USB → USB transfer → Start transfer**.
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
  the protocol has no account, directory listing or file download command.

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
