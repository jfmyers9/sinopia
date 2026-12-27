use super::*;

#[test]
fn restore_records_and_only_their_parent_directories_are_scanned() {
    for name in [
        "settings/appearance-v1",
        "settings/layout-v1",
        "settings/typography-v1",
        "settings/reopen-v1",
        "settings/library-v1",
        "settings/books/0123456789abcdef/layout-v1",
        "settings/books/0123456789abcdef/typography-v1",
        "state/library-collections-v1",
        "state/library-recent-v1",
        "state/library-continue-v1",
        "state/library-favourites-v1",
        "state/library-finished-v1",
        "state/library-view-v1",
        "state/library-folders-v1-0123456789abcdef",
        "state/progress/0123456789abcdef.position",
        "state/progress/notebook-v1/0123456789abcdef.notes",
        "state/progress/notebook-v1/0123456789abcdef.pending",
        "state/progress/annotations/0123456789abcdef.marks",
        "state/progress/annotations/0123456789abcdef.bak",
        "state/recovery-v1/0123456789abcdef/ffffffffffffffff.pending",
        "state/statistics/0123456789abcdef/1.session",
        "state/statistics/0123456789abcdef/18446744073709551615.session",
        "state/statistics/0123456789abcdef/x4-pro.device",
        "state/statistics/0123456789abcdef/kindle.device",
        "state/statistics/reader-0123456789abcdef.x4-pro.source",
        "state/statistics/reader-0123456789abcdef.kindle.source",
    ] {
        let path = Path::new(name);
        assert!(allowed(path) && !directory(path), "{name}");
        for parent in path
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            assert!(
                directory(parent) && !allowed(parent),
                "{}",
                parent.display()
            );
        }
    }
}

#[test]
fn account_material_books_resources_caches_and_mount_state_stay_local() {
    for name in [
        "settings/koreader-login-v1",
        "settings/koreader-sync.conf",
        "settings/bookorbit.origin",
        "settings/opds.url",
        "settings/books/0123456789abcdef/opds.url",
        "settings/resources-v1",
        "settings/books/0123456789abcdef/story.epub",
        "state/progress/0123456789abcdef.kosync",
        "state/progress/0123456789abcdef.pending-sync-v1",
        "state/progress/reader-exchange-v2",
        "state/reader-x4-pro-v1",
        "state/reader-kindle-v1",
        "state/progress/notebook-v1/recovered-0123456789abcdef-abc",
        "state/progress/annotations/0123456789abcdef.new",
        "state/library-collections-v1.lock",
        "state/statistics/0123456789abcdef/writer.lock",
        "state/cache",
        "state/library-v1",
        "settings/library-recent-v1",
        "settings/library-v2",
    ] {
        let path = Path::new(name);
        assert!(!allowed(path) && !directory(path), "{name}");
    }
}

#[test]
fn reject_traversal_aliases_and_noncanonical_keys() {
    for name in [
        "",
        "/settings/layout-v1",
        "../settings/layout-v1",
        "settings/./layout-v1",
        "settings//layout-v1",
        "settings/layout-v1/",
        "settings/layout-v1\0",
        "settings/books/../layout-v1",
        "settings/books/0123456789abcdef/layout-v1/other",
        "state/../settings",
        "state/progress/0123456789ABCDEF.position",
        "state/progress/000123.position",
        "state/progress/annotations/0123456789abcdef.marks.bak",
        "state/progress/notebook-v1/0123456789abcdef.notes.tmp",
        "state/recovery-v1/invalid/0123456789abcdef.pending",
        "state/library-folders-v1-0123456789abcdef.tmp",
        "state/statistics/reader-0123456789abcdef.other.source",
        "state/statistics/0123456789abcdef/01.session",
        "state/statistics/0123456789abcdef/+1.session",
        "state/statistics/0123456789abcdef/18446744073709551616.session",
        r"state\progress\0123456789abcdef.position",
    ] {
        let path = Path::new(name);
        assert!(!allowed(path) && !directory(path), "{name:?}");
    }
}
