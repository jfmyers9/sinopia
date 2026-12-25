//! Admission rules shared by desktop file transfer and filesystem readers.
//! Hosts still check the font with the reader's renderer before use.

/// Maximum bytes in a single installed face.
pub const MAX_FILE: usize = 1536 * 1024;

/// USB v1 accepts a single portable ASCII filename, never a path or FAT
/// short-name alias. Device names are reserved even with an extension.
pub fn valid_filename(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if !ext.eq_ignore_ascii_case("ttf")
        || !(1..=60).contains(&stem.len())
        || !stem.as_bytes()[0].is_ascii_alphanumeric()
        || !stem
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return false;
    }
    !["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|s| stem.eq_ignore_ascii_case(s))
        && !(stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && (stem[..3].eq_ignore_ascii_case("COM") || stem[..3].eq_ignore_ascii_case("LPT")))
}

/// Check the whole file on import. Existing manual installs can still load
/// without this check, as long as the structure and renderer accept them.
pub fn checksum_valid(bytes: &[u8]) -> bool {
    // A correct transport CRC can still carry a damaged source file.
    // TrueType checkSumAdjustment makes the padded big-endian sum constant.
    let (words, tail) = bytes.as_chunks::<4>();
    let mut last = [0; 4];
    last[..tail.len()].copy_from_slice(tail);
    let sum = words.iter().fold(u32::from_be_bytes(last), |sum, &word| {
        sum.wrapping_add(u32::from_be_bytes(word))
    });
    sum == 0xb1b0_afba
}

/// The metrics parser alone accepts fonts whose outlines were truncated.
/// Require a standalone TrueType directory and complete outline tables.
pub fn true_type(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || !matches!(&bytes[..4], b"\0\x01\0\0" | b"true") {
        return false;
    }
    let count = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
    let end = 12 + 16 * count;
    let Some(directory) = bytes.get(12..end) else {
        return false;
    };
    let tables = directory.as_chunks::<16>().0;
    for table in tables {
        let offset = u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize;
        let len = u32::from_be_bytes(table[12..16].try_into().unwrap()) as usize;
        if offset < end || offset > bytes.len() || len > bytes.len() - offset {
            return false;
        }
        // The renderer collects these two subtable lists into memory.
        // Reject inflated counts before asking it to parse the file.
        let data = &bytes[offset..offset + len];
        match &table[..4] {
            b"cmap" | b"kern" if data.len() < 4 => return false,
            b"kern" if data[..2] != [0, 0] => {
                // Apple kern uses a 32-bit count after its fixed-point version.
                if len < 8 || u32::from_be_bytes(data[4..8].try_into().unwrap()) > 32 {
                    return false;
                }
            }
            b"cmap" | b"kern" => {
                let count = usize::from(u16::from_be_bytes([data[2], data[3]]));
                if count > 32 || (&table[..4] == b"cmap" && (count == 0 || len < 4 + 8 * count)) {
                    return false;
                }
            }
            _ => {}
        }
    }
    [b"cmap", b"glyf", b"hmtx", b"loca"].iter().all(|tag| {
        tables
            .iter()
            .any(|table| table[..4] == **tag && table[12..] != [0; 4])
    })
}
