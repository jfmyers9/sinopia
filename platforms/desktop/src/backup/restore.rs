//! Preview is read-only. Apply repeats verification while staging beside
//! each target, then publishes with no-clobber. A retry can finish a
//! partially published restore because identical records need no rewrite.
use super::*;
use std::io::Write;

pub struct Plan {
    pub summary: Summary,
    roots: Roots,
    archive: PathBuf,
    review: Review,
}

#[derive(PartialEq, Eq)]
struct Review {
    stamp: Stamp,
    checksum: u32,
    records: Vec<Record>,
}

pub fn preview(roots: &Roots, archive: &Path, cancel: &AtomicBool) -> io::Result<Plan> {
    let (summary, review) = inspect(roots, archive, cancel, None)?;
    Ok(Plan {
        summary,
        roots: roots.clone(),
        archive: archive.into(),
        review,
    })
}

impl Plan {
    pub fn apply(self, cancel: &AtomicBool) -> io::Result<Summary> {
        if self.summary.conflicts != 0 {
            return Err(AlreadyExists.into());
        }
        self.review.stamp.verify(&self.archive)?;
        let mut queued = Transaction::default();
        let (summary, review) = inspect(&self.roots, &self.archive, cancel, Some(&mut queued))?;
        if self.review != review || self.summary != summary || summary.conflicts != 0 {
            return Err(InvalidData.into());
        }
        // A new standalone mark file could change the meaning of a
        // notebook even if none of its individual targets already existed.
        let current = self.roots.inventory(cancel)?;
        if current.ambiguous != 0 || current.files != review.records {
            return Err(InvalidData.into());
        }
        queued.commit(cancel)?;
        Ok(summary)
    }
}

fn inspect(
    roots: &Roots,
    path: &Path,
    cancel: &AtomicBool,
    mut queue: Option<&mut Transaction>,
) -> io::Result<(Summary, Review)> {
    check(cancel)?;
    directories(path.parent().ok_or(InvalidInput)?, false)?;
    let (file, stamp) = open(path)?;
    let (mut reader, mut summary) = archive::Reader::new(file)?;
    let inventory = roots.inventory(cancel)?;
    let mut remaining = inventory.files.len();
    let mut previous = String::new();
    for _ in 0..summary.files {
        check(cancel)?;
        let name = reader.header()?;
        if name <= previous {
            return Err(InvalidData.into());
        }
        previous = name;
        summary.contents.include(Path::new(&previous));
        let target = match roots.path(&previous) {
            Err(e) if e.kind() == Unsupported => {
                summary.conflicts += 1;
                reader.transfer(&mut summary.bytes, None, &mut io::sink(), cancel)?;
                continue;
            }
            other => other?,
        };
        if let Ok(index) = inventory.files.binary_search_by(|r| r.name.cmp(&previous)) {
            remaining -= 1;
            let (existing, current) = open(&target)?;
            if current != inventory.files[index].stamp {
                return Err(InvalidData.into());
            }
            if reader.transfer(&mut summary.bytes, Some(existing), &mut io::sink(), cancel)? {
                summary.identical += 1;
            } else {
                summary.conflicts += 1;
            }
        } else {
            // Validate even on preview. Broken links must not masquerade
            // as missing files, including links in intermediate directories.
            let parent = target.parent().ok_or(InvalidData)?;
            directories(parent, false)?;
            match target.symlink_metadata() {
                Err(e) if e.kind() == NotFound => {}
                Ok(_) => return Err(InvalidData.into()),
                Err(e) => return Err(e),
            }
            if let Some(tx) = &mut queue {
                directories(parent, true)?;
                let mut temp = tempfile::NamedTempFile::new_in(parent)?;
                reader.transfer(&mut summary.bytes, None, &mut temp, cancel)?;
                tx.stage(target, temp)?;
            } else {
                reader.transfer(&mut summary.bytes, None, &mut io::sink(), cancel)?;
            }
        }
    }
    summary.conflicts += remaining + inventory.ambiguous;
    let checksum = reader.finish()?;
    stamp.verify(path)?;
    Ok((
        summary,
        Review {
            stamp,
            checksum,
            records: inventory.files,
        },
    ))
}

#[derive(Default)]
struct Transaction {
    items: Vec<Staged>,
    complete: bool,
}

struct Staged {
    target: PathBuf,
    temp: Option<tempfile::TempPath>,
    stamp: Stamp,
}

impl Transaction {
    fn stage(&mut self, target: PathBuf, mut temp: tempfile::NamedTempFile) -> io::Result<()> {
        temp.flush()?;
        temp.as_file().sync_all()?;
        let stamp = Stamp::read(&temp.as_file().metadata()?)?;
        self.items.try_reserve(1).map_err(|_| OutOfMemory)?;
        self.items.push(Staged {
            target,
            temp: Some(temp.into_temp_path()),
            stamp,
        });
        Ok(())
    }

    fn commit(mut self, cancel: &AtomicBool) -> io::Result<()> {
        for item in &mut self.items {
            check(cancel)?;
            directories(item.target.parent().ok_or(InvalidData)?, false)?;
            let temp = item.temp.take().ok_or(InvalidData)?;
            item.stamp.verify(&temp)?;
            temp.persist_noclobber(&item.target).map_err(|e| e.error)?;
        }
        self.complete = true;
        Ok(())
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if self.complete {
            return;
        }
        for item in &self.items {
            if item.temp.is_none()
                && item
                    .target
                    .parent()
                    .is_some_and(|parent| directories(parent, false).is_ok())
                && item.stamp.verify(&item.target).is_ok()
            {
                let _ = fs::remove_file(&item.target);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn collision_during_commit_keeps_prior_files_and_unwinds_new_ones() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first");
    let second = dir.path().join("second");
    let mut tx = Transaction::default();
    for target in [&first, &second] {
        let mut temp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        temp.write_all(b"staged").unwrap();
        tx.stage(target.clone(), temp).unwrap();
    }
    fs::write(&second, b"late").unwrap();
    assert!(tx.commit(&AtomicBool::new(false)).is_err());
    assert!(!first.exists());
    assert_eq!(fs::read(second).unwrap(), b"late");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}
