# Move an EPUB reading position to another reader

1. [Open the web reader](../../README.md#read-in-the-browser) and choose
   the EPUB. Wait for your passage to appear.
2. In **Reading settings** (Aa), choose **Download reading position**.
   Keep the filename, including all 16 hexadecimal digits and the
   `.position` extension. Remove any duplicate-download suffix such as
   ` (1)` before copying.
3. Stop the destination reader. Back up its existing position file if
   you want to keep that place. Copy the download to the directory below,
   replacing the same-named file only if you want to resume at the web position.

| Destination | Where to put the position file | Where to put the matching EPUB |
| --- | --- | --- |
| [Kindle filesystem simulator](../kindle/README.md#try-the-directory-library) | Directly in the state directory passed to `kindle_library` (`$state`) | The simulator's EPUB directory |
| [Waveshare](../esp32/README.md) | `/Sinopia/` on the microSD card, with the board powered off | `/Books/` on the same card |

Start the reader and select the same EPUB. The file contains only the
chapter index and UTF-8 byte offset in normalized chapter text. The book ID
in the filename matches the EPUB even if you rename the book. Changing type
size or screen width can move the passage partway down the page.

Downloads are manual and local. Export leaves the browser's saved position
unchanged. Plain text files do not offer this action.
