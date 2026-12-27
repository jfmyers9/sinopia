use super::*;

// Synthetic 600x800 images: four horizontal bands (black, red, green,
// white). cjpeg -progressive 4:2:0 and 8-bit RGBA (transparent last band).
const JPEG: &[u8] = include_bytes!("progressive.epub");
const PNG: &[u8] = include_bytes!("transparent.epub");

fn image(bytes: &[u8]) -> Vec<u8> {
    Publication::open(bytes)
        .unwrap()
        .cover_image(MAX_IMAGE)
        .unwrap()
}

fn check(art: &Frame) {
    assert_eq!(art.pixels().len(), THUMB);
    let white = |y: usize| {
        (y..y + 4)
            .flat_map(|r| (0..WIDTH).map(move |x| art.gray_at(x, r)))
            .filter(|c| *c > 0)
            .count()
    };
    assert_eq!(white(32), 0);
    assert!(white(80) > 0 && white(80) < white(128));
    assert!(white(128) < white(176));
    assert_eq!(white(176), 4 * WIDTH);
}

#[test]
fn library_and_home_match_without_touching_the_passage_or_reopening_on_redraw() {
    for (name, bytes) in [("progressive.epub", JPEG), ("transparent.epub", PNG)] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/x4/daily/cover")
            .join(name);
        let grid = thumbnail(&path).unwrap();
        check(&grid);
        let book = Rc::new(Publication::open(bytes).unwrap());
        let frame = Limits::embedded().frame(480, 800).unwrap();
        let reader = TextReader::from_publication(
            book,
            0,
            crate::FONT,
            &frame,
            sinopia_core::TextStyle::new(24),
        )
        .unwrap();
        let pos = reader.position();
        let mut cache = Cache::default();
        assert!(cache.get(&reader, &path, false).is_none());
        let art = cache.get(&reader, &path, true).unwrap();
        assert_eq!(art.pixels(), grid.pixels());
        assert!(Rc::ptr_eq(&art, &cache.get(&reader, &path, false).unwrap()));
        assert_eq!(reader.position(), pos);
    }
}

#[test]
fn rejects_truncated_oversized_and_over_budget_art() {
    let mut png = image(PNG);
    assert!(decode(&png[..png.len() - 1]).is_err());
    let mut corrupt = png.clone();
    let crc = corrupt.len() - 13; // Last IDAT checksum byte before IEND.
    corrupt[crc] ^= 1;
    assert!(decode(&corrupt).is_err());
    png[16..20].copy_from_slice(&1600u32.to_be_bytes());
    png[24] = 16;
    assert_eq!(decode(&png).unwrap_err(), "limit");
    png[16..20].fill(255);
    assert_eq!(decode(&png).unwrap_err(), "limit");
    let mut jpeg = image(JPEG);
    let sof = jpeg.windows(2).position(|w| w == [255, 194]).unwrap();
    assert_eq!(jpeg::preflight(&jpeg), Ok(38 * 50 * 6 * 128));
    assert!(decode(&jpeg[..jpeg.len() - 4]).is_err());
    let mut scans = jpeg[..jpeg.len() - 2].to_vec();
    for _ in 0..jpeg::SCANS {
        scans.extend([255, 218, 0, 8, 1, 1, 0, 1, 63, 0, 1]);
    }
    scans.extend([255, 217]);
    assert_eq!(decode(&scans).unwrap_err(), "limit");
    jpeg[sof + 11] = 0x11; // 4:4:4 exceeds the plane cap even at the same dimensions.
    assert_eq!(decode(&jpeg).unwrap_err(), "limit");
    jpeg[sof + 11] = 0x22;
    jpeg[sof + 5..sof + 7].copy_from_slice(&1600u16.to_be_bytes());
    assert_eq!(decode(&jpeg).unwrap_err(), "limit");
    assert!(thumbnail(Path::new("relative.epub")).is_none());
}

#[cfg(not(target_os = "espidf"))]
#[test]
fn full_size_input_keeps_progressive_decode_within_budget() {
    // Pad the JPEG with legal APP15 segments, keeping the same pixels and
    // coefficient cost. Include the encoded buffer in the measured peak.
    assert_eq!(MAX_IMAGE, 384 * 1024);
    let original = image(JPEG);
    let used = allocation_counter::measure(|| {
        let mut data = Vec::with_capacity(MAX_IMAGE);
        data.extend_from_slice(&original[..2]);
        let mut remaining = MAX_IMAGE - original.len();
        for count in (1..=6).rev() {
            let segment = remaining / count;
            data.extend_from_slice(&[0xff, 0xef]);
            data.extend_from_slice(&((segment - 2) as u16).to_be_bytes());
            data.resize(data.len() + segment - 4, 0);
            remaining -= segment;
        }
        data.extend_from_slice(&original[2..]);
        check(&decode(&data).unwrap());
    });
    std::eprintln!("384 KiB cover peak = {} bytes", used.bytes_max);
    assert!(used.bytes_max < 2_500_000);
    assert_eq!(used.bytes_current, 0);
}

#[cfg(not(target_os = "espidf"))]
#[test]
fn codec_allocations_fit_device_admission_budget() {
    for book in [JPEG, PNG] {
        let used = allocation_counter::measure(|| {
            let art = decode(&image(book)).unwrap();
            check(&art);
        });
        std::eprintln!("thumbnail peak = {} bytes", used.bytes_max);
        assert!(used.bytes_max < 2_500_000);
        assert_eq!(used.bytes_current, 0);
    }
}

// The Xtensa build checks individual compiler frames separately. Here we
// exercise file discovery through dithering on one small host stack.
#[cfg(all(not(debug_assertions), not(target_os = "espidf")))]
#[test]
fn release_thumbnails_on_reader_sized_stack() {
    std::thread::Builder::new()
        .stack_size(48 * 1024)
        .spawn(|| {
            for name in ["progressive.epub", "transparent.epub"] {
                let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/x4/daily/cover")
                    .join(name);
                check(&thumbnail(&path).unwrap());
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
