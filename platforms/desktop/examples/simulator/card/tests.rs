use super::*;
use sinopia_core::{ProgressStore, ReadingPosition};
use sinopia_storage::{
    FileProgressStore,
    library::{EpubFiles, EpubShelf},
};
use std::fs;
use tempfile::tempdir;

#[test]
fn fresh_card_and_restart_preserve_device_progress() -> io::Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("simulator/waveshare");
    prepare(&root, None)?;
    let books = root.join("Books");
    let state = root.join("Sinopia");
    assert_eq!(
        fs::read(root.join(".sinopia-simulator"))?,
        b"Sinopia simulator v1\n"
    );
    assert_eq!(fs::read(books.join("The Tide Clock.epub"))?, SAMPLE);
    let shelf = EpubShelf::<5>::open(&books, None)?;
    let book = shelf.selected().unwrap();
    assert_eq!(book.title, "The Tide Clock");
    let id = book.id.unwrap();
    let position = ReadingPosition {
        chapter: Some(1),
        byte_offset: 439,
    };
    FileProgressStore::on_fat(&state).save(id, position)?;
    fs::create_dir(state.join("sizes"))?;
    let size = state.join(format!("sizes/{id}.txt"));
    fs::write(&size, "32")?;
    drop(shelf);

    prepare(&root, None)?;
    let shelf = EpubShelf::<5>::open_recent(&books, &state)?;
    assert_eq!(shelf.selected().unwrap().id, Some(id));
    assert_eq!(FileProgressStore::on_fat(&state).load(id)?, Some(position));
    assert_eq!(fs::read(&size)?, b"32");
    assert_eq!(books.read_dir()?.count(), 1);
    drop(shelf);
    fs::remove_file(books.join(SAMPLE_NAME))?;
    prepare(&root, None)?;
    assert_eq!(books.read_dir()?.count(), 0);
    Ok(())
}

// A ZIP comment spans multiple chunks without changing the local BookId.
fn commented(last: u8) -> Vec<u8> {
    let mut bytes = SAMPLE.to_vec();
    let comment = CHUNK * 2 + 1;
    bytes.truncate(bytes.len() - 2);
    bytes.extend((comment as u16).to_le_bytes());
    bytes.resize(bytes.len() + comment - 1, b'x');
    bytes.push(last);
    bytes
}

#[test]
fn explicit_import_repeat_and_collision_check_every_byte() -> io::Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("pw6");
    fs::create_dir(&root)?;
    let path = temp.path().join("La marée.EPUB");
    let bytes = commented(b'a');
    fs::write(&path, &bytes)?;
    prepare(&root, Some(&path))?;
    let books = root.join("Books");
    let target = books.join("La marée.EPUB");
    let original = target.metadata()?;
    fs::write(root.join("Sinopia/recent.ids"), "keep")?;
    prepare(&root, Some(&path))?;
    prepare(&root, None)?;
    assert_eq!(target.metadata()?.modified()?, original.modified()?);
    assert_eq!(books.read_dir()?.count(), 1);
    fs::write(&path, commented(b'b'))?;
    assert_eq!(
        prepare(&root, Some(&path)).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&target)?, bytes);
    assert_eq!(fs::read(root.join("Sinopia/recent.ids"))?, b"keep");
    assert_eq!(books.read_dir()?.count(), 1);
    Ok(())
}

#[test]
fn large_import_and_repeat_have_bounded_heap() -> io::Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("card");
    let path = temp.path().join("large.epub");
    // Add a sparse gap before the ZIP directory. Entry offsets stay fixed.
    let mut tail = SAMPLE[SAMPLE.len() - 6..].to_vec();
    let offset = u32::from_le_bytes(tail[..4].try_into().unwrap()) as usize;
    let gap = 4 << 20;
    tail[..4].copy_from_slice(&((offset + gap) as u32).to_le_bytes());
    let mut file = File::create(&path)?;
    file.write_all(&SAMPLE[..offset])?;
    file.seek(io::SeekFrom::Current(gap as i64))?;
    file.write_all(&SAMPLE[offset..SAMPLE.len() - 6])?;
    file.write_all(&tail)?;
    drop(file);

    // Fixture creation, stack buffers and filesystem caches are excluded.
    for action in ["import", "repeat"] {
        let measured = allocation_counter::measure(|| prepare(&root, Some(&path)).unwrap());
        println!("{action} peak Rust heap {} bytes", measured.bytes_max);
        assert!(measured.bytes_max < 256 * 1024);
    }
    assert_eq!(
        root.join("Books/large.epub").metadata()?.len(),
        (SAMPLE.len() + gap) as u64
    );
    Ok(())
}

#[test]
fn interrupted_or_growing_copy_never_exposes_a_partial_book() -> io::Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("card");
    prepare(&root, None)?;
    let books = root.join("Books");
    let bytes = commented(b'a');
    let size = bytes.len() as u64;
    assert!(stage(&books, &bytes[..CHUNK + 5], size).is_err());
    assert!(stage(&books, bytes.as_slice(), size - 1).is_err());
    assert_eq!(books.read_dir()?.count(), 1);

    // Simulate abrupt termination, where the temp file's destructor did not run.
    let partial = books.join(".import-interrupted");
    fs::write(&partial, &bytes[..CHUNK])?;
    let path = temp.path().join("New.epub");
    fs::write(&path, &bytes)?;
    prepare(&root, Some(&path))?;
    assert_eq!(EpubFiles::open(&books)?.count(), 2);
    assert_eq!(fs::read(books.join("New.epub"))?, bytes);
    assert_eq!(fs::read(books.join(SAMPLE_NAME))?, SAMPLE);
    assert_eq!(fs::read(partial)?, &bytes[..CHUNK]);
    Ok(())
}

#[test]
fn bad_imports_leave_no_books_or_state() -> io::Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("empty");
    fs::create_dir(&root)?;
    for name in [
        "book.txt",
        ".hidden.epub",
        "missing.epub",
        "folder.epub",
        "bad.epub",
        "large.epub",
    ] {
        let path = temp.path().join(name);
        match name {
            "missing.epub" => {}
            "folder.epub" => fs::create_dir(&path)?,
            "bad.epub" => fs::write(&path, b"PK\x03\x04")?,
            "large.epub" => File::create(&path)?.set_len(MAX_BOOK + 1)?,
            _ => fs::write(&path, SAMPLE)?,
        }
        assert!(prepare(&root, Some(&path)).is_err(), "{name}");
        assert_eq!(root.read_dir()?.count(), 0);
    }
    prepare(&root, None)?;
    assert!(prepare(&root, Some(&temp.path().join("bad.epub"))).is_err());
    assert_eq!(root.join("Books").read_dir()?.count(), 1);
    Ok(())
}

#[test]
fn refuse_to_repair_missing_or_conflicting_directories() -> io::Result<()> {
    for name in ["Books", "Sinopia"] {
        let temp = tempdir()?;
        let root = temp.path().join("card");
        prepare(&root, None)?;
        let dir = root.join(name);
        fs::rename(&dir, temp.path().join("moved"))?;
        assert!(prepare(&root, None).is_err());
        assert!(!dir.exists());
        fs::write(&dir, "keep")?;
        assert!(prepare(&root, None).is_err());
        assert_eq!(fs::read(dir)?, b"keep");
    }
    Ok(())
}

#[test]
fn never_adopt_an_unmarked_or_damaged_directory() -> io::Result<()> {
    let root = tempdir()?;
    let root = root.path();
    fs::create_dir(root.join("Books"))?;
    fs::create_dir(root.join("Sinopia"))?;
    fs::write(root.join("Sinopia/last.id"), "keep")?;
    assert!(prepare(root, None).is_err());
    let marker = root.join(".sinopia-simulator");
    assert!(!marker.exists());
    fs::write(&marker, "Sinopia simulator v2\n")?;
    assert!(prepare(root, None).is_err());
    assert_eq!(fs::read(&marker)?, b"Sinopia simulator v2\n");
    assert_eq!(fs::read(root.join("Sinopia/last.id"))?, b"keep");
    assert_eq!(root.join("Books").read_dir()?.count(), 0);
    let unrelated = tempdir()?;
    fs::write(unrelated.path().join("notes"), "keep")?;
    assert!(prepare(unrelated.path(), None).is_err());
    assert_eq!(unrelated.path().read_dir()?.count(), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn reject_redirected_roots_inputs_and_workspace_entries() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let temp = tempdir()?;
    let outside = temp.path().join("outside");
    fs::create_dir(&outside)?;
    let alias = temp.path().join("alias");
    symlink(&outside, &alias)?;
    assert!(prepare(&alias, None).is_err());
    assert!(prepare(&alias.join("nested"), None).is_err());
    assert_eq!(outside.read_dir()?.count(), 0);
    let source = outside.join("Book.epub");
    fs::write(&source, SAMPLE)?;
    let link = temp.path().join("Book.epub");
    symlink(&source, &link)?;
    for name in [
        ".sinopia-simulator",
        "Books",
        "Sinopia",
        "Books/Book.epub",
        "Sinopia/statistics",
        "Sinopia/sizes/1.txt",
    ] {
        let root = tempdir()?;
        prepare(root.path(), None)?;
        assert!(prepare(root.path(), Some(&link)).is_err());
        let path = root.path().join(name);
        if path.exists() {
            fs::rename(&path, temp.path().join(name))?;
        }
        fs::create_dir_all(path.parent().unwrap())?;
        symlink(&outside, &path)?;
        assert!(prepare(root.path(), Some(&source)).is_err(), "{name}");
        assert!(path.is_symlink());
    }
    assert_eq!(outside.read_dir()?.count(), 1);
    assert_eq!(fs::read(source)?, SAMPLE);
    Ok(())
}

#[cfg(unix)]
#[test]
fn linked_state_cannot_write_through_to_another_reader() -> io::Result<()> {
    let temp = tempdir()?;
    let root = temp.path().join("card");
    prepare(&root, None)?;
    let real = temp.path().join("last.id");
    fs::write(&real, "reader")?;
    fs::hard_link(&real, root.join("Sinopia/last.id"))?;
    assert!(prepare(&root, None).is_err());
    assert_eq!(fs::read(real)?, b"reader");
    Ok(())
}
