use super::*;
use sinopia_core::ReadingPosition;
use std::fs;

struct Fixture {
    _dir: tempfile::TempDir,
    desktop: PathBuf,
    reader: PathBuf,
    baseline: PathBuf,
    id: BookId,
}

fn mark(offset: u64) -> Mark {
    Mark {
        start: ReadingPosition {
            chapter: Some(1),
            byte_offset: offset,
        },
        end: None,
        excerpt: "A passage".into(),
    }
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let desktop = dir.path().join("local");
        let reader = dir.path().join("state");
        let baseline = desktop.join("reader-exchange-v1/kindle");
        fs::create_dir(&reader).unwrap();
        Self {
            _dir: dir,
            desktop,
            reader,
            baseline,
            id: BookId::for_text("Tide"),
        }
    }
    fn load(&self, path: &Path) -> Marks {
        Marks::load(path, self.id).unwrap()
    }
    fn preview(&self) -> Plan {
        Plan::preview(&self.desktop, &self.reader, &self.baseline, self.id).unwrap()
    }
}

#[test]
fn one_way_copy_only_remembers_acknowledged_ranges_and_never_copies_a_caption_into_state() {
    let f = Fixture::new();
    f.load(&f.reader).add(mark(4)).unwrap();
    let first = f.preview();
    assert!(!f.desktop.exists());
    assert_eq!((first.to_desktop, first.to_reader), (1, 0));
    assert!(!first.can_apply(Choice::Export));
    first.apply(Choice::Import).unwrap();
    let base = f.load(&f.baseline);
    assert_eq!(base.entries().len(), 1);
    assert_eq!(base.entries()[0].start, mark(4).start);
    assert!(base.entries()[0].excerpt.is_empty());
    f.load(&f.desktop).add(mark(8)).unwrap();
    f.load(&f.reader).add(mark(6)).unwrap();
    f.preview().apply(Choice::Export).unwrap();
    let next = f.preview();
    assert_eq!((next.to_desktop, next.deleted_on_desktop), (1, 0));
    assert_eq!(next.shared.entries().len(), 2);
    next.apply(Choice::Import).unwrap();
    assert!(!f.preview().changed());
}

#[test]
fn delete_or_restore_requires_explicit_choice_and_keeps_new_marks_on_both_sides() {
    for choice in [Choice::Keep, Choice::Delete] {
        let f = Fixture::new();
        f.load(&f.desktop).add(mark(1)).unwrap();
        f.load(&f.reader).add(mark(2)).unwrap();
        f.preview().apply(Choice::Merge).unwrap();
        f.load(&f.desktop).remove(0).unwrap();
        f.load(&f.reader).remove(1).unwrap();
        f.load(&f.desktop).add(mark(3)).unwrap();
        f.load(&f.reader).add(mark(4)).unwrap();
        let plan = f.preview();
        assert_eq!((plan.to_desktop, plan.to_reader), (1, 1));
        assert_eq!((plan.deleted_on_desktop, plan.deleted_on_reader), (1, 1));
        for wrong in [Choice::Merge, Choice::Import, Choice::Export] {
            assert!(plan.apply(wrong).is_err());
        }
        assert_eq!(f.load(&f.reader).entries(), [mark(1), mark(4)]);
        assert_eq!(f.load(&f.desktop).entries(), [mark(2), mark(3)]);
        plan.apply(choice).unwrap();
        let retained = [mark(1), mark(2), mark(3), mark(4)];
        let expected = if choice == Choice::Keep {
            &retained[..]
        } else {
            &retained[2..]
        };
        for root in [&f.desktop, &f.reader] {
            assert_eq!(f.load(root).entries(), expected);
        }
        assert!(!f.preview().changed());
    }
}

#[test]
fn first_agreement_uses_ranges_and_preserves_existing_captions() {
    let f = Fixture::new();
    let mut highlight = mark(7);
    highlight.end = Some(10);
    let mut alternate = mark(7);
    alternate.excerpt = "Alternate".into();
    f.load(&f.reader)
        .replace_with([&alternate, &highlight])
        .unwrap();
    f.load(&f.desktop)
        .replace_with([&mark(7), &highlight])
        .unwrap();
    let plan = f.preview();
    assert!(plan.changed());
    assert_eq!((plan.to_desktop, plan.to_reader), (0, 0));
    plan.apply(Choice::Merge).unwrap();
    assert_eq!(f.load(&f.desktop).entries(), [mark(7), highlight.clone()]);
    assert_eq!(f.load(&f.reader).entries(), [alternate, highlight.clone()]);
    f.load(&f.desktop).remove(1).unwrap();
    f.preview().apply(Choice::Delete).unwrap();
    assert_eq!(f.load(&f.desktop).entries(), [mark(7)]);
    assert_eq!(f.load(&f.reader).entries().len(), 1);
    assert!(!f.preview().changed());
}

#[test]
fn stale_source_destination_or_baseline_prevents_any_copy() {
    let f = Fixture::new();
    f.load(&f.desktop).add(mark(1)).unwrap();
    f.load(&f.reader).add(mark(2)).unwrap();
    for (i, path) in [&f.reader, &f.desktop, &f.baseline].into_iter().enumerate() {
        let plan = f.preview();
        f.load(path).add(mark(4 + i as u64)).unwrap();
        assert!(plan.apply(Choice::Merge).is_err());
        assert!(!contains(&f.load(&f.desktop), &mark(2)));
        assert!(!contains(&f.load(&f.reader), &mark(1)));
    }
}

#[test]
fn full_lists_do_not_overflow_and_explicit_deletion_can_free_a_slot() {
    let f = Fixture::new();
    let marks = (0..MAX_MARKS).map(|i| mark(i as u64)).collect::<Vec<_>>();
    f.load(&f.reader).replace_with(&marks).unwrap();
    f.preview().apply(Choice::Merge).unwrap();
    f.load(&f.desktop).remove(0).unwrap();
    f.load(&f.desktop).add(mark(66)).unwrap();
    let plan = f.preview();
    assert!(plan.changed());
    assert!(!plan.can_apply(Choice::Keep));
    assert!(plan.apply(Choice::Keep).is_err());
    assert_eq!(f.load(&f.reader).entries(), marks);
    plan.apply(Choice::Delete).unwrap();
    assert_eq!(f.load(&f.reader).entries().len(), MAX_MARKS);
    assert!(contains(&f.load(&f.reader), &mark(66)));
    assert!(!f.preview().changed());
}

#[test]
fn damaged_baseline_and_storage_aliases_block_edits() {
    let f = Fixture::new();
    assert!(Plan::preview(&f.reader, &f.reader, &f.baseline, f.id).is_err());
    assert!(Plan::preview(&f.desktop, &f.reader, &f.reader.join("nested"), f.id).is_err());
    f.load(&f.reader).add(mark(5)).unwrap();
    f.preview().apply(Choice::Import).unwrap();
    let preview = f.preview();
    assert!(!preview.changed());
    fs::write(
        f.baseline.join(format!("annotations/{}.marks", f.id)),
        b"bad",
    )
    .unwrap();
    assert!(Plan::preview(&f.desktop, &f.reader, &f.baseline, f.id).is_err());
    assert_eq!(f.load(&f.reader).entries(), [mark(5)]);
}

#[test]
fn interrupted_copy_can_be_reviewed_without_losing_either_addition() {
    let f = Fixture::new();
    f.load(&f.desktop).add(mark(1)).unwrap();
    f.load(&f.reader).add(mark(2)).unwrap();
    let plan = f.preview();
    // Exhaust only the second destination's staging names.
    let stage = |index| f.desktop.join(format!("annotations/{}.tmp{index}", f.id));
    for i in 0..8 {
        fs::write(stage(i), b"busy").unwrap();
    }
    assert!(plan.apply(Choice::Merge).is_err());
    assert_eq!(f.load(&f.reader).entries(), [mark(1), mark(2)]);
    assert_eq!(f.load(&f.desktop).entries(), [mark(1)]);
    assert!(f.load(&f.baseline).entries().is_empty());
    assert!(plan.apply(Choice::Merge).is_err());
    fs::remove_file(stage(0)).unwrap();
    f.preview().apply(Choice::Merge).unwrap();
    assert_eq!(f.load(&f.desktop).entries(), [mark(1), mark(2)]);
    assert!(!f.preview().changed());
}

#[test]
fn custom_choices_use_ranges_and_surviving_captions_in_book_order() {
    let f = Fixture::new();
    let mut highlight = mark(7);
    highlight.end = Some(18);
    // Both sides lack the first range. Both retain the last. Neither is a
    // reviewable deletion, and the two in the middle share a start and caption.
    f.load(&f.desktop)
        .replace_with([&mark(2), &mark(7), &highlight, &mark(50)])
        .unwrap();
    f.preview().apply(Choice::Merge).unwrap();
    f.load(&f.desktop)
        .replace_with([&highlight, &mark(30), &mark(50)])
        .unwrap();
    f.load(&f.reader)
        .replace_with([&mark(7), &mark(20), &mark(50)])
        .unwrap();

    let mut plan = f.preview();
    assert_eq!(
        plan.deletions()
            .map(|d| (d.mark.clone(), d.deleted_on_desktop, d.restore))
            .collect::<Vec<_>>(),
        [(mark(7), true, true), (highlight.clone(), false, true)]
    );
    assert!(!plan.toggle_deletion(2));
    assert!(plan.toggle_deletion(1));
    assert!(plan.toggle_deletion(0));
    assert!(plan.toggle_deletion(0));
    assert_eq!(
        plan.deletions().map(|d| d.restore).collect::<Vec<_>>(),
        [true, false]
    );
    assert_eq!(
        f.load(&f.desktop).entries(),
        [highlight, mark(30), mark(50)]
    );
    assert_eq!(f.load(&f.reader).entries(), [mark(7), mark(20), mark(50)]);
    assert!(plan.can_apply(Choice::Custom));
    plan.apply(Choice::Custom).unwrap();
    for root in [&f.reader, &f.desktop] {
        assert_eq!(
            f.load(root).entries(),
            [mark(7), mark(20), mark(30), mark(50)]
        );
    }
    let complete = f.preview();
    assert!(!complete.changed());
    assert!(!complete.can_apply(Choice::Custom));
    assert!(
        complete
            .shared
            .entries()
            .iter()
            .all(|m| m.excerpt.is_empty())
    );
}

#[test]
fn custom_merge_respects_the_exchange_limit_before_writing_either_side() {
    let f = Fixture::new();
    let marks = (0..MAX_MARKS).map(|i| mark(i as u64)).collect::<Vec<_>>();
    f.load(&f.reader).replace_with(&marks).unwrap();
    f.preview().apply(Choice::Merge).unwrap();
    f.load(&f.desktop).remove(0).unwrap();
    f.load(&f.desktop).remove(0).unwrap();
    f.load(&f.desktop).add(mark(99)).unwrap();
    let mut plan = f.preview();
    assert!(!plan.can_apply(Choice::Custom)); // restore both needs 33 slots
    assert_eq!(
        plan.apply(Choice::Custom).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(f.load(&f.reader).entries(), marks);
    assert_eq!(f.load(&f.desktop).entries().len(), MAX_MARKS - 1);
    assert!(plan.toggle_deletion(0));
    assert!(plan.can_apply(Choice::Custom));
    assert!(!plan.can_apply(Choice::Keep));
    plan.apply(Choice::Custom).unwrap();
    for root in [&f.desktop, &f.reader] {
        let result = f.load(root);
        assert_eq!(result.entries().len(), MAX_MARKS);
        assert_eq!(&result.entries()[..MAX_MARKS - 1], &marks[1..]);
        assert_eq!(result.entries().last(), Some(&mark(99)));
    }
}

#[test]
fn custom_merge_rechecks_every_snapshot_before_committing() {
    for changed in 0..3 {
        let f = Fixture::new();
        f.load(&f.reader)
            .replace_with([&mark(1), &mark(2)])
            .unwrap();
        f.preview().apply(Choice::Merge).unwrap();
        f.load(&f.desktop).remove(0).unwrap();
        f.load(&f.reader).remove(1).unwrap();
        let mut plan = f.preview();
        assert!(plan.toggle_deletion(0));
        let roots = [&f.desktop, &f.reader, &f.baseline];
        f.load(roots[changed]).add(mark(3)).unwrap();
        let before = roots.map(|p| f.load(p));
        assert_eq!(
            plan.apply(Choice::Custom).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        for (root, original) in roots.into_iter().zip(before) {
            assert_eq!(f.load(root).entries(), original.entries());
        }
    }
}

#[test]
fn mixed_deletion_keeps_private_material_local_and_preserves_the_restored_note() {
    use crate::notebook::{Color, Entry, Notebook};
    let f = Fixture::new();
    let notes = || Notebook::load(&f.desktop, f.id).unwrap();
    let mut original = notes();
    for (offset, color) in [(1, Color::Pink), (60, Color::Blue)] {
        let mut highlight = mark(offset);
        let quote = "A passage with private context".to_owned();
        highlight.end = Some(offset + quote.len() as u64);
        original
            .add(Entry {
                mark: highlight,
                quote,
                note: format!("Personal note {offset}"),
                color,
                shared: true,
            })
            .unwrap();
    }
    f.preview().apply(Choice::Merge).unwrap();
    f.load(&f.reader).replace_with([]).unwrap();
    let mut plan = f.preview();
    assert!(plan.toggle_deletion(0));
    plan.apply(Choice::Custom).unwrap();
    let mut expected = original.into_entries();
    expected[0].shared = false;
    assert_eq!(notes().entries(), expected);
    assert_eq!(
        f.load(&f.reader).entries(),
        std::slice::from_ref(&expected[1].mark)
    );
    for dir in [&f.reader, &f.baseline] {
        assert!(!dir.join("notebook-v1").exists());
        let bytes = fs::read(dir.join(format!("annotations/{}.marks", f.id))).unwrap();
        for private in [b"Personal note".as_slice(), b"private context"] {
            assert!(!bytes.windows(private.len()).any(|w| w == private));
        }
    }
    assert!(!f.preview().changed());
}

#[test]
fn interrupted_mixed_merge_only_reoffers_unresolved_deletions() {
    let f = Fixture::new();
    f.load(&f.reader)
        .replace_with([&mark(1), &mark(2)])
        .unwrap();
    f.preview().apply(Choice::Merge).unwrap();
    f.load(&f.reader).replace_with([]).unwrap();
    // Restore #1 to the reader. Remove #2 from Desktop.
    let mut review = f.preview();
    assert!(review.toggle_deletion(1));
    let stage = |index| f.desktop.join(format!("annotations/{}.tmp{index}", f.id));
    for i in 0..8 {
        fs::write(stage(i), b"busy").unwrap();
    }
    assert!(review.apply(Choice::Custom).is_err());
    assert_eq!(f.load(&f.reader).entries(), [mark(1)]);
    assert_eq!(f.load(&f.desktop).entries(), [mark(1), mark(2)]);
    assert!(review.apply(Choice::Custom).is_err());
    fs::remove_file(stage(0)).unwrap();
    let mut retry = f.preview();
    assert_eq!(retry.deletions().count(), 1);
    assert_eq!(retry.deletions().next().unwrap().mark, &mark(2));
    assert!(retry.toggle_deletion(0));
    retry.apply(Choice::Custom).unwrap();
    assert_eq!(f.load(&f.desktop).entries(), [mark(1)]);
    assert!(!f.preview().changed());
}
