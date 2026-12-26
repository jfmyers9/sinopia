use super::*;
use alloc::format;

const ROOT: &str = "/api/v1/opds";
const PAGE: &str = "/api/v1/opds/catalog?page=1&size=1";

fn feed(content: &str) -> String {
    format!(r#"<feed xmlns="http://www.w3.org/2005/Atom">{content}</feed>"#)
}

fn page(content: &str) -> Result<Vec<Entry>> {
    parse(feed(content).as_bytes(), PAGE)
}

fn folder(title: &str, href: &str) -> String {
    format!(r#"<entry><title>{title}</title><link rel="subsection" href="{href}"/></entry>"#)
}

#[test]
fn bookorbit_catalog_and_query_only_pagination_keep_the_request_target() {
    let xml = feed(
        r#"<title>BookOrbit</title>
        <entry><title>All Books</title>
        <link rel="subsection" type="application/atom+xml;profile=opds-catalog;kind=acquisition"
        href="/api/v1/opds/catalog?page=1&amp;size=1"/></entry>"#,
    );
    let folders = parse(xml.as_bytes(), ROOT).unwrap();
    assert_eq!(folders.len(), 1);
    assert_eq!(folders[0].path, PAGE);
    assert!(!folders[0].epub);

    let xml = feed(
        r#"<link rel="next" href="?page=2&amp;size=1" title="Fake"/>
        <entry><link rel="http://opds-spec.org/acquisition" href="7/download" type="application/pdf"/></entry>
        <entry><title>The Tide &amp; Clock</title><author><name>Test Author</name></author>
          <link rel="http://opds-spec.org/acquisition" type="application/epub+zip"
             href="8/download?fileId=3&amp;variant=original" title="EPUB (original)"/>
        </entry>"#,
    );
    let rows = parse(xml.as_bytes(), &folders[0].path).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "The Tide & Clock");
    assert_eq!(rows[0].author, "Test Author");
    assert_eq!(
        rows[0].path,
        "/api/v1/opds/8/download?fileId=3&variant=original"
    );
    assert!(rows[0].epub);
    assert_eq!(rows[1].title, "Next page");
    assert!(rows[1].author.is_empty());
    assert_eq!(rows[1].path, "/api/v1/opds/catalog?page=2&size=1");
    assert!(!rows[1].epub);
}

#[test]
fn only_the_first_direct_plain_atom_author_is_used_and_budgeted() {
    let entry = |author: &str| {
        format!(
            r#"<entry><title>Title</title>{author}<link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="8/download"/></entry>"#
        )
    };
    let rows = page(&entry(
        r#"<author><name>  Alice &amp;   <![CDATA[Bob]]> </name></author><author><name>Later</name></author>"#,
    )).unwrap();
    assert_eq!(rows[0].author, "Alice & Bob");
    for author in [
        "<author><name>Fake&#x202e;Name</name></author>",
        "<author><name>Fake <b>Name</b></name></author>",
        "<author><name xmlns='urn:other'>Fake</name></author>",
        "<category><name>Fake</name></category>",
    ] {
        let rows = page(&entry(author)).unwrap();
        assert_eq!(rows[0].title, "Title");
        assert!(rows[0].author.is_empty());
    }
    let author = |n| format!("<author><name>{}</name></author>", "x".repeat(n));
    assert!(
        page(&entry(&author(MAX_AUTHOR + 1))).unwrap()[0]
            .author
            .is_empty()
    );
    assert_eq!(
        page(&entry(
            &author(MAX_AUTHOR + 1).replace("</name>", "&broken;</name>")
        )),
        Err(Error::Xml)
    );
    let full = entry(&author(MAX_AUTHOR)).replace("Title", &"A".repeat(88));
    assert_eq!(page(&full).unwrap()[0].author.len(), MAX_AUTHOR);
    let rows = page(&full.repeat(110)).unwrap();
    assert_eq!(rows.len(), 110);
    assert!(
        rows.iter()
            .all(|e| e.author.is_empty() && e.title.len() == 88)
    );
}

#[test]
fn prefixed_atom_namespaces_entities_and_acquisition_preference() {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?>
      <a:feed xmlns:a="http://www.w3.org/2005/Atom" xmlns:f="urn:other">
        <f:entry><a:link rel="subsection" href="bad"/></f:entry>
        <a:entry>
          <a:link type="application/atom+xml" href="details"/>
          <a:link xmlns:a="urn:other" type="application/epub+zip" rel="http://opds-spec.org/acquisition" href="bad"/>
          <a:link rel="other http://opds-spec.org/acquisition/open-access" type="Application/EPUB+ZIP; foo=bar" href="./1/download?a=1&#38;b=%C3%A9"/>
          <a:link rel="http://opds-spec.org/acquisition" type="application/epub+zip" href="duplicate"/>
          <a:title>  &#x6D77; &#127754;
             &quot;A&quot; &apos;B&apos; <![CDATA[& C]]></a:title>
        </a:entry>
        <a:entry><a:title>Series</a:title><a:link type="application/atom+xml" href="series/"/></a:entry>
      </a:feed>"#;
    let rows = parse(xml.as_bytes(), PAGE).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "海 🌊 \"A\" 'B' & C");
    assert_eq!(rows[0].path, "/api/v1/opds/1/download?a=1&b=%C3%A9");
    assert!(rows[0].epub);
    assert_eq!(rows[1].title, "Series");
    assert_eq!(rows[1].path, "/api/v1/opds/series/");
    assert!(!rows[1].epub);
    let root = feed(&folder("Books", "opds/books"));
    assert_eq!(
        parse(root.as_bytes(), ROOT).unwrap()[0].path,
        "/api/v1/opds/books"
    );
}

#[test]
fn hostile_hrefs_and_unrelated_links_never_leave_the_subtree() {
    for href in [
        "",
        "//elsewhere/test",
        "https://host/api/v1/opds/x",
        "file:///api/v1/opds",
        "/api/v1/opds-other",
        "/api/v1/koreader",
        "/api/v1/opds/../secret",
        "../secret",
        "&#x2e;./secret",
        "%2e%2E/secret",
        ".%2f./secret",
        "foo/%255c/secret",
        "foo/.;/secret",
        "%00",
        "%",
        "%ax",
        "book#token",
        "user@host:80",
        "a\\b",
        "x&#13;&#10;Host:y",
        "x?x=%0a",
        "x?x=&#9;",
        "&#x2f;&#x2f;evil",
        "a b",
        "a//b",
        "a/%5Csecret",
        "x/%3f../secret",
        "x/%c0%afsecret",
        "%f0%80%80%ae",
        "x/%C2%80",
        "x/%E0",
    ] {
        assert!(page(&folder("Bad", href)).unwrap().is_empty(), "{href}");
    }
    for path in [
        "/",
        "//host/api/v1/opds",
        "/api/v1/opdsxyz",
        "/api/v1/opds/%2e./x",
        "opds",
        "/api/v1/opds#frag",
    ] {
        assert_eq!(parse(feed("").as_bytes(), path), Err(Error::InvalidPath));
    }
    let unrelated = r#"
          <link rel="next" href="https://attacker.invalid"/>
          <entry><title>Fake</title>
            <link rel="alternate" type="application/epub+zip" href="alternate"/>
            <link rel="http://opds-spec.org/acquisition-fake" type="application/epub+zip" href="bad"/>
            <content><link rel="subsection" href="spoof"/></content>
          </entry>"#;
    assert!(page(unrelated).unwrap().is_empty());
}

#[test]
fn remote_markup_and_direction_controls_are_never_used_as_labels() {
    for title in [
        "<strong>Unsafe</strong>",
        "&lt;img src='x'&gt;",
        "<![CDATA[<b>Open</b>]]>",
        "Fake&#x202e;book",
        "Fake\u{2067}name",
        "one</title><title>two",
        "<link rel='subsection' href='bad'/>",
        "",
    ] {
        let rows = page(&folder(title, "books")).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Untitled");
        assert_eq!(rows[0].path, "/api/v1/opds/books");
    }
    let entry =
        r#"<entry><title type="html">Remote</title><link rel="subsection" href="ok"/></entry>"#;
    assert_eq!(page(entry).unwrap()[0].title, "Untitled");
}

#[test]
fn malformed_or_ambiguous_feeds_never_return_partial_results() {
    assert!(page("").unwrap().is_empty());
    for xml in [
        "",
        "<feed/>",
        "<feed xmlns='urn:spoof'/>",
        "<feed xmlns='http://www.w3.org/2005/Atom'>",
        "<!DOCTYPE feed [<!ENTITY x SYSTEM 'file:///none'>]><feed xmlns='http://www.w3.org/2005/Atom'/>",
        "<?xml version='1.0' encoding='latin1'?><feed xmlns='http://www.w3.org/2005/Atom'/>",
    ] {
        assert_eq!(parse(xml.as_bytes(), ROOT), Err(Error::Xml));
    }
    assert_eq!(parse(&[0xff], ROOT), Err(Error::Xml));
    for tail in [
        "<entry></title>",
        "<entry>",
        "</feed>",
        "<entry/><bad",
        "<entry x='1' x='2'/>",
        "<entry xmlns:a='urn:u' xmlns:b='urn:u' a:x='1' b:x='2'/>",
        "<x:entry/>",
        "<entry xml:base='//evil'/>",
        "<entry><link rel='next' href='x' href='y'/></entry>",
        "&bogus;",
        "&#x110000;",
        "&#0;",
        "&#xD800;",
        "<title>bad &</title>",
        "<entry href='a&b'/>",
    ] {
        assert_eq!(
            page(&(folder("Good", "ok") + tail)),
            Err(Error::Xml),
            "{tail}"
        );
    }
}

#[test]
fn wire_structure_text_and_output_budgets_are_enforced() {
    let xml = feed(&" ".repeat(MAX_FEED_BYTES - feed("").len()));
    assert!(parse(xml.as_bytes(), ROOT).unwrap().is_empty());
    assert_eq!(parse((xml + " ").as_bytes(), ROOT), Err(Error::Limit));
    assert_eq!(
        page(&folder(&"é".repeat(128), "ok")).unwrap()[0]
            .title
            .len(),
        MAX_TITLE
    );
    assert_eq!(page(&folder(&"é".repeat(129), "ok")), Err(Error::Limit));
    assert_eq!(
        page(&folder("ok", &"x".repeat(MAX_PATH_BYTES))),
        Err(Error::Limit)
    );
    assert_eq!(
        page(&folder("ok", "x").repeat(MAX_ENTRIES)).unwrap().len(),
        MAX_ENTRIES
    );
    assert_eq!(page(&"<entry/>".repeat(MAX_ENTRIES + 1)), Err(Error::Limit));
    assert_eq!(
        page(&folder(&"x".repeat(240), "x").repeat(MAX_ENTRIES)),
        Err(Error::Limit)
    );
    assert_eq!(page(&"<level>".repeat(16)), Err(Error::Limit));
    let mut attrs = String::new();
    for n in 0..25 {
        attrs.push_str(&format!(" x{n}='v'"));
    }
    assert_eq!(page(&format!("<entry{attrs}/>")), Err(Error::Limit));
}
