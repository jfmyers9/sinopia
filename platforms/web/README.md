# Reading in the browser

## Find and manage saved books

Open a local EPUB or text file, choose **Library** (L), then **Add current
book** to keep an offline copy in this browser. Search accepts up to 64
characters. Each word can match part of the title, author or filename.
For example, `clock sinopia` finds *The Tide Clock* by Sinopia.

Filter by **Favourites**, **Finished** or **Unfinished**, and sort by
recent use, title or filename. Searching and sorting leave recent order
intact. Clear the search and choose **All books** to see every saved copy.
Tab moves through the controls. In the list, use Left and Right to choose
an action, Up and Down to move between books, and Enter or Space to act.

**Favourite** and **Finished** are independent. Press either again to undo
it. Neither changes your passage, settings or reading statistics. **Remove**
deletes the saved copy from this browser. Your original file stays in place.
Adding the same book again restores its marks, even after a rename.

The existing IndexedDB library holds up to 64 books and 256 MiB of file
data, subject to browser quota. Listing reads the catalog and one mark
record per saved identity. Each marked identity keeps a separate record
until both marks are cleared, including after removal. Search checks up to
five entries per task and stops between batches if you change the search
or close the library. These operations read only metadata.

## Check reading statistics

Press **S** or choose **Reading statistics**. Tab between views, press
Enter or Space to select one, and press Escape to resume reading.

- **This book** shows active time, page turns, session count, average
  session time and the last seven local days. It includes your current
  activity and keeps up to 64 sessions per book.
- **Session** shows time and turns since you opened this book. Changing
  the layout keeps the session. Switching books or reloading ends it.
- **All books** combines saved history in this browser, including books
  removed from the library and files you never added. Renaming a file
  keeps the same book identity. The average divides total active time by
  the number of sessions across those books.

Opening the dialog pauses reading and saves any activity as usual. Changing
views leaves your passage, page turns and saved data intact. Hidden time is
excluded and idle time counts for up to five minutes. The week uses the local
date when the dialog opened. Time without a date counts toward overall totals.

If saving fails, the book and session views still show activity in memory.
**All books** flags unsaved activity and counts only saved checkpoints. It
reports skipped damaged records and offers **Retry** if storage is unavailable.

The scan checks up to 16 local storage keys per task and decodes at most
one book's statistics (64 records of up to 4 KiB each). It keeps the running
totals and one ID per history to prevent double counting. It never reads book
files. Switching views or closing the dialog cancels the next batch. Another
tab can change saved values during a scan. Select **All books** again to
refresh the totals.

## Customize the page

Open **Reading settings** (Aa) to adjust EPUB or plain text. **Font**
offers Liberation Serif and Liberation Sans. Both ship with the reader
and work offline. **Margins** adds space inside all four edges of the
reading area. Narrow keeps the original layout, while Medium and Wide
add more space. The three insets are 1, 12 and 24 CSS pixels respectively.
You can also change text size, line spacing and page color.

Use Tab to move between controls and Escape to close settings. Each
choice applies immediately and keeps your place, even when the passage
moves partway down a page. Changing settings never counts as a page turn.

Changes normally apply to all books in this browser. Check **Use separate
settings for this book** before changing a single title. Choose **Use my
defaults** to remove that override. Older settings retain their previous
size, spacing and color with Serif and Narrow margins. If the browser
blocks storage, changes last for the current visit.

## Move an EPUB reading position to another reader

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
| [ESP32-S3 reader](../esp32/README.md) | `/Sinopia/` on the microSD card, with the board powered off | `/Books/` on the same card |

Start the reader and select the same EPUB. The file contains only the
chapter index and UTF-8 byte offset in normalized chapter text. The book ID
in the filename matches the EPUB even if you rename the book. Changing type
size or screen width can move the passage partway down the page.

Downloads are manual and local. Export leaves the browser's saved position
unchanged. Plain text files do not offer this action.
