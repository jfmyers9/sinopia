//! Two cold boots of the same disposable QEMU flash image. No board pins,
//! media provisioning or formatting. See qemu_persistent.py for the fixture.
use crate::{Result, memory};
use esp_idf_sys as sys;
use sinopia_core::{Display, Frame, PixelFormat, touch::Gesture};
use sinopia_esp32::x4::{App, Event, SHELF_LABELS, panel_crc};
use std::{ffi::CStr, io, path::Path};

fn partition(
    label: &CStr,
    kind: sys::esp_partition_type_t,
    subtype: sys::esp_partition_subtype_t,
    offset: u32,
    size: u32,
) -> Result<&'static sys::esp_partition_t> {
    // SAFETY: The NUL-terminated label lives through the call. IDF owns
    // the descriptor for the application lifetime. Reject a missing slot.
    let slot = unsafe { sys::esp_partition_find_first(kind, subtype, label.as_ptr()).as_ref() };
    slot.filter(|p| p.address == offset && p.size == size)
        .ok_or_else(|| "expected the disposable X4 QEMU partition table".into())
}

pub(crate) fn run() -> Result<u32> {
    // With the 32 KiB main task, a cold saved-chapter open left only 96 B
    // free in QEMU. Use one dedicated reader task, joined before reporting.
    std::thread::Builder::new()
        .stack_size(48 * 1024)
        .spawn(|| mounted().map_err(|error| error.to_string()))?
        .join()
        .map_err(|_| "X4 reader task panicked")?
        .map_err(Into::into)
}

fn mounted() -> Result<u32> {
    let label = c"x4-qemu";
    let mount = c"/virtual";
    let root = Path::new(mount.to_str()?);
    partition(
        label,
        sys::esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
        sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_FAT,
        0x310000,
        1024 * 1024,
    )?;
    // Wear levelling can update metadata even before FAT is mounted. Check
    // a separate, read-only fixture stamp before enabling any such writes.
    let stamp = partition(c"x4-test-only", 0x40, 0, 0x410000, 4096)?;
    let mut marker = [0u8; 8];
    // SAFETY: The validated partition holds at least marker.len() bytes.
    // This synchronous read has exclusive access to the output array.
    unsafe {
        sys::esp!(sys::esp_partition_read(
            stamp,
            0,
            marker.as_mut_ptr().cast(),
            marker.len()
        ))?;
    }
    if marker != *b"x4-qemu\n" {
        return Err("missing virtual media marker".into());
    }
    let config = sys::esp_vfs_fat_mount_config_t {
        format_if_mount_failed: false,
        max_files: 6,
        ..Default::default()
    };
    let mut handle = -1;
    // SAFETY: Both C strings are static. Configuration and exclusive handle
    // output live for this synchronous call. Only this task mounts the VFS.
    unsafe {
        sys::esp!(sys::esp_vfs_fat_spiflash_mount_rw_wl(
            mount.as_ptr(),
            label.as_ptr(),
            &config,
            &mut handle
        ))?;
    }
    let result = replay(root);
    // SAFETY: The matching mount succeeded and replay dropped all file
    // handles and the session (including history) even on error.
    unsafe {
        sys::esp!(sys::esp_vfs_fat_spiflash_unmount_rw_wl(
            mount.as_ptr(),
            handle
        ))?;
    }
    result
}

#[derive(Default)]
struct Panel {
    crc: u32,
    frames: usize,
}

impl Display for Panel {
    type Error = io::Error;

    fn present(&mut self, frame: &Frame) -> io::Result<()> {
        self.crc = panel_crc(frame);
        self.frames += 1;
        Ok(())
    }
}

fn check_shelf(app: &App<'_>, focus: usize) -> Result<()> {
    let shelf = app.session().shelf().ok_or("shelf unavailable")?;
    let [first, second] = shelf.books() else {
        return Err("expected two card books".into());
    };
    if first.id.is_none()
        || second.id.is_none()
        || first.id == second.id
        || shelf.focus() != focus
        || (app.session().path().is_some() && second.id != Some(app.session().reader().book_id()))
    {
        return Err("unexpected shelf selection".into());
    }
    Ok(())
}

fn replay(root: &Path) -> Result<u32> {
    let fresh = !root.join("Sinopia/last.id").try_exists()?;
    if fresh {
        // Run the physical inspection path on the actual IDF FAT backend
        // before opening the writable reader. Keep the two frames disjoint.
        let count = sinopia_esp32::sdcard::inspect_books(root)?;
        if count != 2 || root.join("Sinopia").try_exists()? {
            return Err("inspection changed state or missed a book".into());
        }
        println!("INSPECT books={count} state=absent");
    }
    let frame = Frame::with_format(480, 800, PixelFormat::Mono1, 48_000)?;
    if !memory::in_psram(frame.pixels()) {
        return Err("framebuffer fell back to internal RAM".into());
    }
    let mut app = crate::offline::open(root, frame)?;
    memory::checkpoint("opened");
    exercise(&mut app, root, fresh)
}

/// Exercise the same debounced contacts used by the card build.
fn press(levels: (bool, bool, bool), samples: usize, sleeping: bool) -> Result<Event> {
    let mut controls = crate::offline::Controls::default();
    let released = [(true, true, true); 4];
    let mut events = released
        .into_iter()
        .chain(std::iter::repeat_n(levels, samples))
        .chain(released)
        .filter_map(|pins| controls.sample(pins, sleeping));
    let event = events.next().ok_or("missed X4 key")?;
    if events.next().is_some() {
        return Err("duplicate X4 key".into());
    }
    Ok(event)
}

// Keep the replay off the stack during EPUB discovery and chapter restore.
#[inline(never)]
fn exercise(app: &mut App<'_>, root: &Path, fresh: bool) -> Result<u32> {
    let mut panel = Panel::default();
    app.start(&mut panel)?;
    if panel.frames != 1 || app.session().library_open() != fresh {
        return Err("expected one initial shelf or reader frame".into());
    }
    let labels = &SHELF_LABELS;
    if fresh {
        check_shelf(app, 0)?;
        let session = app.session();
        let totals = session.tools().totals();
        if session.path().is_some()
            || session.displayed().is_some()
            || totals.sessions != 0
            || totals.turns != 0
            || root.join("Sinopia").try_exists()?
        {
            return Err("root shelf created phantom progress".into());
        }
        println!(
            "SHELF books=2 focus=0 sessions=0 turns=0 crc32={:08x}",
            panel.crc
        );
        let next = press((true, false, true), 10, false)?;
        let middle = press((true, false, true), 90, false)?;
        // Open the second EPUB, turn by key and touch, then enlarge type.
        for event in [
            next,
            middle,
            next,
            Event::Touch(Gesture::Tap(450, 300)),
            middle,
            next,
            middle,
        ] {
            app.step(&mut panel, event, labels)?;
        }
    }

    use sinopia_esp32::x4::light;
    if fresh {
        if light::load(root)? != light::DEFAULT {
            return Err("unexpected initial frontlight".into());
        }
        light::save(root, (35, 70))?;
    }
    if light::load(root)? != (35, 70) {
        return Err("frontlight did not survive".into());
    }
    println!("LIGHT brightness=35 warmth=70");

    // On the second boot inspect the very first presentation, before input.
    let session = app.session();
    let reader = session.reader();
    let id = reader.book_id();
    let pos = session.displayed().ok_or("no displayed passage")?;
    let size = session.screen().size();
    let turns = session.tools().totals().turns;
    let crc = panel.crc;
    let boot = if fresh { 1 } else { 2 };
    println!(
        "PERSIST boot={boot} id={id} chapter={} byte={} size={size} turns={turns} crc32={crc:08x}",
        pos.chapter.ok_or("expected an EPUB chapter")?,
        pos.byte_offset
    );
    if session.path().is_none()
        || id.to_string() != "9ad7e5a436520384"
        || pos.chapter != Some(1)
        || pos.byte_offset != 628
        || size != 25
        || turns != 2
        || !(pos.byte_offset as usize)
            .checked_sub(reader.page_range().start)
            .and_then(|offset| reader.page_text().get(offset..))
            .is_some_and(|text| text.starts_with("which the swifts"))
    {
        return Err("unexpected card passage or history".into());
    }
    let back = press((false, true, true), 90, false)?;
    app.step(&mut panel, back, labels)?;
    check_shelf(app, 1)?;
    app.step(&mut panel, back, labels)?;
    if panel.crc != crc || app.session().shelf().is_some() {
        return Err("shelf return changed the page".into());
    }
    let power = (true, true, false);
    app.step(&mut panel, press(power, 8, false)?, labels)?;
    if !app.sleeping() {
        return Err("power did not suspend".into());
    }
    app.step(&mut panel, press(power, 8, true)?, labels)?;
    if app.sleeping() || panel.crc != crc {
        return Err("wake changed the page".into());
    }
    app.step(&mut panel, press(power, 8, false)?, labels)?;
    memory::checkpoint("sleep");
    Ok(crc)
}
