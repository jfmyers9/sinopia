use super::*;
use sinopia_device::artwork::{MAX_SIDE, dimensions};
use sinopia_storage::FileReader;
use std::{fs::File, path::Path};

// Replay the same synthetic, repository-owned cover books as the X4 Pro
// host tests. The desktop binary never embeds another platform's fixtures.
fn book(path: &str) -> Publication<'static> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    Publication::open(FileReader::from(File::open(root.join(path)).unwrap())).unwrap()
}

const BASELINE: &str = "esp32/tests/support/cover.epub";
const PROGRESSIVE: &str = "esp32/src/x4/daily/cover/progressive.epub";
const ALPHA: &str = "esp32/src/x4/daily/cover/transparent.epub";

#[test]
fn baseline_gradient_and_no_cover_fallback() {
    let art = thumbnail(&book(BASELINE)).unwrap();
    assert_eq!((art.width, art.height), (96, 148));
    assert_eq!(art.pixels.len(), 96 * 148);
    assert!(art.pixels[48] < art.pixels[72 * 96 + 48]);
    assert!(art.pixels[72 * 96 + 48] < art.pixels[147 * 96 + 48]);
    assert!(thumbnail(&book("desktop/tests/fixtures/the-tide-clock.epub")).is_none());
}

#[test]
fn x4_cover_downsamples_dimensions_even_when_encoded_bytes_already_fit() {
    for path in [PROGRESSIVE, ALPHA] {
        let book = book(path);
        assert!(book.cover_image(x4_cover::MAX_BYTES).is_ok());
        let png = prepare_x4_cover(&book, || Ok(())).unwrap().unwrap();
        assert!(png.len() <= x4_cover::MAX_BYTES);
        let raster = Raster::decode(&png).unwrap();
        assert_eq!(
            (raster.width(), raster.height(), raster.channels()),
            (480, 640, 1)
        );
        assert_eq!(raster.bytes()[64 * 480], 0);
        assert!(raster.bytes()[576 * 480] >= 252);
    }
}

#[test]
fn progressive_and_transparent_covers_preserve_color_with_bounded_scratch() {
    for path in [PROGRESSIVE, ALPHA] {
        let publication = book(path);
        // Rust heap allocated by extraction, decoding and downsampling on
        // this thread. Excludes publication metadata, stack and OS buffers.
        let usage = allocation_counter::measure(|| {
            let art = thumbnail(&publication).unwrap();
            assert_eq!((art.width, art.height), (384, 512));
            assert_eq!(art.pixels.len(), art.width * art.height);
            for (y, rgb) in [(64, 0), (192, 0xff0000), (320, 0x00ff00), (448, 0xffffff)] {
                let p = art.pixels[y * art.width + art.width / 2];
                for s in [0, 8, 16] {
                    assert!(((p >> s) & 255u32).abs_diff((rgb >> s) & 255u32) <= 3);
                }
            }
        });
        eprintln!("thumbnail heap peak {} bytes", usage.bytes_max);
        assert!(usage.bytes_max < 6 << 20);
        assert_eq!(usage.bytes_current, 0);
    }
}

#[test]
fn excessive_and_incomplete_rasters_are_discarded() {
    assert!(dimensions(4096, 2048));
    for (w, h) in [(0, 1), (4097, 1), (1, usize::MAX), (4096, 2049)] {
        let usage = allocation_counter::measure(|| assert!(Raster::new(w, h, 4).is_none()));
        assert_eq!(usage.bytes_max, 0);
    }
    let mut data = book(PROGRESSIVE).cover_image(ENCODED_LIMIT).unwrap();
    assert!(Raster::decode(&data[..data.len() / 2]).is_none());
    let sof = data.windows(2).position(|pair| pair == [255, 194]).unwrap();
    data[sof + 5..sof + 9].fill(255);
    assert!(Raster::decode(&data).is_none());
    let mut data = book(ALPHA).cover_image(ENCODED_LIMIT).unwrap();
    assert!(Raster::decode(&data[..data.len() - 1]).is_none());
    let last_crc = data.len() - 13;
    data[last_crc] ^= 1;
    assert!(Raster::decode(&data).is_none());
}

#[test]
fn fractional_downsampling_conserves_fine_type_and_extreme_shapes() {
    // One thin black rule at the midpoint of a 385-pixel white stripe
    // contributes equally to the central pair of destination pixels.
    let mut raster = Raster::new(385, 1, 1).unwrap();
    raster.bytes_mut().fill(255);
    raster.bytes_mut()[192] = 0;
    let art = raster.shrink().unwrap();
    assert_eq!((art.width, art.height), (384, 1));
    assert_eq!(
        art.pixels[190..194],
        [0xffffff, 0x808080, 0x808080, 0xffffff]
    );
    let art = Raster::new(1, MAX_SIDE, 2).unwrap().shrink().unwrap();
    assert_eq!((art.width, art.height), (1, 576));
    assert!(art.pixels.iter().all(|p| *p == 0xffffff));
}

#[test]
fn indexed_png_uses_palette_alpha_on_white() {
    let mut data = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut data, 3, 1);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_palette([255, 128, 0, 0, 0, 255, 0, 0, 0].as_slice());
        encoder.set_trns([255, 128, 0].as_slice());
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 1, 2]).unwrap();
        writer.finish().unwrap();
    }
    let art = Raster::decode(&data).unwrap().shrink().unwrap();
    assert_eq!(art.pixels, [0xff8000, 0x7f7fff, 0xffffff]);
}

#[cfg(unix)]
#[test]
fn sleep_conversion_accepts_jpeg_and_alpha_png_and_rejects_broken_input() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("image");
    for name in [BASELINE, PROGRESSIVE, ALPHA] {
        let bytes = book(name).cover_image(ENCODED_LIMIT).unwrap();
        std::fs::write(&file, &bytes).unwrap();
        let pixels = sleep_image(&file).unwrap();
        assert_eq!(pixels.len(), 48_000);
        assert!(pixels[..60].iter().all(|&b| b == 255));
        assert!(pixels.contains(&0));
        std::fs::write(&file, &bytes[..12]).unwrap();
        assert!(sleep_image(&file).is_err());
    }
    File::create(&file)
        .unwrap()
        .set_len(ENCODED_LIMIT as u64 + 1)
        .unwrap();
    assert!(sleep_image(&file).is_err());
}
