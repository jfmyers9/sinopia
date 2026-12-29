use super::*;

fn alias(bytes: &mut Vec<u8>, word: &[u8], ordinal: u32) {
    bytes.extend_from_slice(word);
    bytes.push(0);
    bytes.extend_from_slice(&ordinal.to_be_bytes());
}

fn metadata(count: usize, index: &[u8], aliases: usize) -> String {
    format!("{}synwordcount={aliases}\n", ifo(count, index.len()))
}

#[test]
fn one_quota_validates_both_indexes_and_restores_without_scanning() {
    let mut index = Vec::new();
    let mut aliases = Vec::new();
    let mut text = Vec::new();
    // Distinct key prefixes on each side of a checkpoint. Synonym ordinals
    // count from zero and may point backwards into any primary block.
    for i in 0..192 {
        record(&mut index, format!("{i:03}-head").as_bytes(), i, 1);
        alias(&mut aliases, format!("{i:03}-alias").as_bytes(), 191 - i);
        text.push(b'A' + (i % 26) as u8);
    }
    let meta = metadata(192, &index, 192);
    let begin = || {
        StarDict::begin_open(meta.as_bytes(), Counted::new(&index), text.as_slice(), 1024)
            .unwrap()
            .with_synonyms(Counted::new(&aliases))
            .unwrap()
    };
    let mut job = begin();
    assert_eq!(job.remaining(), 384);
    assert!(!job.step(0).unwrap());
    assert_eq!(job.index.source.reads.get(), 0);
    assert!(!job.step(192).unwrap());
    assert_eq!(job.synonyms.as_ref().unwrap().source.reads.get(), 0);
    assert!(!job.step(1).unwrap());
    assert_eq!(job.remaining(), 191);
    assert!(job.step(191).unwrap());
    assert_eq!(job.index.source.requested.get(), index.len());
    assert_eq!(
        job.synonyms.as_ref().unwrap().source.requested.get(),
        aliases.len()
    );
    let direct = job.finish().unwrap();
    let cache = direct.checkpoints().unwrap();
    let dict = begin().restore(&cache).unwrap();
    assert_eq!(dict.checkpoints().unwrap(), cache);
    let syn = &dict.synonyms.as_ref().unwrap().source;
    assert_eq!(dict.index.source.reads.get(), 0);
    assert_eq!(syn.reads.get(), 0);
    assert_eq!(dict.lookup("090-head").unwrap().as_deref(), Some("M"));
    assert_eq!(dict.index.source.reads.get(), 1);
    assert_eq!(syn.reads.get(), 0);
    for i in 0..192 {
        let word = format!("{i:03}-ALIAS");
        let value = dict.lookup(&word).unwrap().unwrap();
        assert_eq!(value.as_bytes(), &text[191 - i..192 - i]);
        assert_eq!(direct.lookup(&word), Ok(Some(value)));
    }
    assert_eq!(dict.lookup("193-alias"), Ok(None));
}

#[test]
fn aliases_are_optional_and_main_words_win_before_duplicates() {
    let mut index = Vec::new();
    record(&mut index, b"blue", 0, 1);
    record(&mut index, b"navy", 1, 1);
    let mut aliases = Vec::new();
    alias(&mut aliases, b"Blue", 1);
    alias(&mut aliases, b"cobalt", 1);
    alias(&mut aliases, b"cobalt", 0);
    let meta = metadata(2, &index, 3);
    let open = || StarDict::begin_open(meta.as_bytes(), index.as_slice(), &b"BN"[..], 512).unwrap();
    let base = open().finish().unwrap();
    assert_eq!(base.lookup("Blue").unwrap().as_deref(), Some("B"));
    assert_eq!(base.lookup("cobalt"), Ok(None));
    let with = || open().with_synonyms(aliases.as_slice()).unwrap();
    let dict = with().finish().unwrap();
    assert_eq!(dict.lookup("Blue").unwrap().as_deref(), Some("B"));
    assert_eq!(dict.lookup("Cobalt").unwrap().as_deref(), Some("N"));
    assert_eq!(
        with().restore(&base.checkpoints().unwrap()).err(),
        Some(LookupError::Index)
    );
    assert_eq!(
        open().restore(&dict.checkpoints().unwrap()).err(),
        Some(LookupError::Index)
    );
    assert_eq!(
        with().with_synonyms(&aliases).err(),
        Some(LookupError::Index)
    );
    let mut later = open();
    later.step(1).unwrap();
    assert_eq!(
        later.with_synonyms(&aliases).err(),
        Some(LookupError::Index)
    );
}

#[test]
fn malformed_or_oversized_synonyms_never_enable_an_invalid_ordinal() {
    let mut index = Vec::new();
    record(&mut index, b"word", 0, 1);
    let meta = metadata(1, &index, 2);
    for (first, last, ordinal, extra) in [
        (&b"later"[..], &b"earlier"[..], 0, false),
        (b"a", b"b", 1, false),
        (b"a", b"b", u32::MAX, false),
        (b"a", b"\xff", 0, false),
        (b"a", b"b", 0, true),
        (b"a", &[b'z'; MAX_WORD_BYTES + 1], 0, false),
    ] {
        let mut syn = Vec::new();
        alias(&mut syn, first, 0);
        alias(&mut syn, last, ordinal);
        if extra {
            syn.push(0);
        }
        let mut job = StarDict::begin_open(meta.as_bytes(), index.as_slice(), &b"A"[..], 512)
            .unwrap()
            .with_synonyms(syn.as_slice())
            .unwrap();
        assert!(!job.step(2).unwrap());
        assert_eq!(job.step(1), Err(LookupError::Index));
        assert_eq!(job.finish().err(), Some(LookupError::Index));
    }
    let oversized = metadata(1, &index, MAX_WORDS + 1);
    assert_eq!(
        StarDict::open(oversized.as_bytes(), index.as_slice(), &b"A"[..]).err(),
        Some(LookupError::Limit)
    );
    // When candidates exist but cannot fit the budget, the descriptor
    // remains usable for a fresh attempt without optional aliases.
    let max = metadata(1, &index, MAX_WORDS);
    let job = StarDict::begin_open(max.as_bytes(), index.as_slice(), &b"A"[..], 512).unwrap();
    assert_eq!(
        job.with_synonyms(&vec![0; MAX_WORDS * 6]).err(),
        Some(LookupError::Limit)
    );
}

#[test]
fn damaged_stale_and_out_of_range_checkpoints_are_rejected() {
    let mut index = Vec::new();
    for i in 0..129 {
        record(&mut index, format!("{i:03}").as_bytes(), 0, 1);
    }
    let meta = ifo(129, index.len());
    let begin = || StarDict::begin_open(meta.as_bytes(), index.as_slice(), &b"x"[..], 512).unwrap();
    let cache = begin().finish().unwrap().checkpoints().unwrap();
    for n in 0..cache.len() {
        assert_eq!(begin().restore(&cache[..n]).err(), Some(LookupError::Index));
        let mut damaged = cache.clone();
        damaged[n] ^= 1;
        assert_eq!(begin().restore(&damaged).err(), Some(LookupError::Index));
    }
    let mut begun = begin();
    begun.step(1).unwrap();
    assert_eq!(begun.restore(&cache).err(), Some(LookupError::Index));
    let changed = meta.replace("Test", "Other");
    assert_eq!(
        StarDict::begin_open(changed.as_bytes(), index.as_slice(), &b"x"[..], 512)
            .unwrap()
            .restore(&cache)
            .err(),
        Some(LookupError::Index)
    );
    // Supply a valid CRC over structurally impossible lengths, offsets,
    // block spans or out-of-order prefixes. No unchecked offset reaches I/O.
    for (at, value) in [
        (8, 1u32),
        (12, 2),
        (16, 1),
        (20, u32::MAX),
        (24, 2),
        (24, 129 * 12),
        (28, 0),
        (32, 1),
    ] {
        let mut forged = cache.clone();
        forged[at..at + 4].copy_from_slice(&value.to_le_bytes());
        let n = forged.len() - 4;
        let crc = crc32fast::hash(&forged[..n]);
        forged[n..].copy_from_slice(&crc.to_le_bytes());
        assert_eq!(
            begin().restore(&forged).err(),
            Some(LookupError::Index),
            "{at}"
        );
    }
}

#[test]
fn prefix_acceleration_is_optional_and_uses_the_same_record_order() {
    let mut idx = Vec::new();
    for i in 0..4096 {
        record(&mut idx, format!("{i:04}").as_bytes(), 0, 1);
    }
    let meta = ifo(4096, idx.len());
    let begin = |budget| {
        StarDict::begin_open(meta.as_bytes(), Counted::new(&idx), &b"x"[..], budget).unwrap()
    };
    let base = begin(256).finish().unwrap();
    let fast = begin(512).finish().unwrap();
    let base_cache = base.checkpoints().unwrap();
    let fast_cache = fast.checkpoints().unwrap();
    assert!(base.index.keys.is_empty());
    assert_eq!(fast.index.keys.len(), 64);
    let small = begin(256).restore(&fast_cache).unwrap();
    let large = begin(512).restore(&base_cache).unwrap();
    assert!(small.index.keys.is_empty());
    assert_eq!(base_cache, large.checkpoints().unwrap());
    for word in ["0000", "0064", "0191", "1304", "4095", "4096"] {
        let expected = base.lookup(word);
        assert_eq!(fast.lookup(word), expected);
        assert_eq!(small.lookup(word), expected);
        assert_eq!(large.lookup(word), expected);
    }
    fast.index.source.reads.set(0);
    small.index.source.reads.set(0);
    assert_eq!(fast.lookup("3001"), small.lookup("3001"));
    assert_eq!(fast.index.source.reads.get(), 1);
    assert!(small.index.source.reads.get() > 1);
}
