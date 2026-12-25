# X4 Pro USB font installation

## Serial protocol v1

Use the USB serial port in raw mode at 115200 8N1. Each request and
reply is one ASCII line terminated by LF (accept CRLF). Stop and wait
for each matching response. Ignore unrelated diagnostic lines. Never
echo untrusted lines or include a path. Only send font data after READY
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
1–512 data bytes per packet using lowercase hex. Send a single filename
with a .ttf extension (case insensitive), 1–60 ASCII stem characters
from letters, digits, hyphen and underscore. Start with a letter or
digit. Exclude Windows device names. File length is 12–1572864 bytes.
No overwrite. One upload per session. Maximum line length is 1100 bytes
including terminator. A short read may split a line anywhere.

Terminal failures use `SNP1 id ERR code`. Codes are NAME, SIZE, INVALID,
FULL, EXISTS, STORAGE, MEMORY, PROTOCOL, CHECKSUM, TIMEOUT, CANCELLED.
No automatic resends. After losing the final acknowledgement the host
must report an uncertain result. Check the reader before retrying.
