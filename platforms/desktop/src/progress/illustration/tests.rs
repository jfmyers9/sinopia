use super::*;
use sinopia_core::{PixelFormat, Publication};

fn png(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, w, h);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgb).unwrap();
        writer.finish().unwrap();
    }
    bytes
}

fn quadrants() -> Illustration {
    let data = png(2, 2, &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
    Illustration::new(&data, "Key to the coast", 100).unwrap()
}

#[test]
fn fit_zoom_and_keyboard_pan_share_the_same_source_coordinates() {
    let mut map = quadrants();
    let mut frame = Frame::new(320, 360, 320 * 360).unwrap();
    map.draw(&mut frame);
    assert_eq!(frame.gray_at(52, 78), 77);
    assert_eq!(frame.gray_at(268, 78), 149);
    assert_eq!(frame.gray_at(52, 282), 29);
    assert_eq!(frame.gray_at(268, 282), 255);
    let pixels = frame.pixels().to_vec();
    assert_eq!(map.touch(Gesture::Tap(15, 180), &frame), Change::None);
    assert_eq!(map.touch(Gesture::Tap(52, 282), &frame), Change::Redraw);
    map.draw(&mut frame);
    assert_eq!(frame.gray_at(160, 180), 29);
    for _ in 0..3 {
        assert_eq!(map.command(Command::Right, &frame), Change::Redraw);
        assert_eq!(
            map.touch(Gesture::Swipe(Direction::Down), &frame),
            Change::Redraw
        );
    }
    map.draw(&mut frame);
    assert_eq!(frame.gray_at(160, 180), 149);
    assert_eq!(map.touch(Gesture::Hold(160, 180), &frame), Change::Redraw);
    map.draw(&mut frame);
    assert!(frame.pixels() == pixels);
    assert_eq!(map.touch(Gesture::Tap(284, 26), &frame), Change::Closed);
    assert_eq!(map.command(Command::Back, &frame), Change::Closed);
}

#[test]
fn taps_and_keys_share_zoom_limits_on_retina_and_small_monochrome_frames() {
    let mut map = quadrants();
    for (scale, w, h, format) in [
        (200, 1280, 960, PixelFormat::Gray8),
        (100, 321, 360, PixelFormat::Mono1),
    ] {
        let mut frame = Frame::with_format(w, h, format, 1_500_000).unwrap();
        map.set_scale(scale);
        map.fit();
        let u = map.layout(&frame).unit as u16;
        assert_eq!(
            map.touch(Gesture::Tap(w / 2 + u, h - 2 * u), &frame),
            Change::Redraw
        );
        assert_eq!(map.zoom, 2);
        map.touch(Gesture::Tap(w / 2 - 5 * u, h - 2 * u), &frame);
        assert_eq!(map.zoom, 1);
        map.command(Command::Turn(Input::Previous), &frame);
        assert_eq!(map.zoom, 1);
        for _ in 0..8 {
            map.command(Command::Turn(Input::Next), &frame);
        }
        assert_eq!(map.zoom, MAX_ZOOM);
        map.draw(&mut frame);
        assert_eq!(map.command(Command::Select, &frame), Change::Redraw);
        assert_eq!(map.zoom, 1);
        map.command(Command::Select, &frame);
        map.touch(Gesture::Tap(w / 2 + 5 * u, h - 2 * u), &frame);
        assert_eq!(map.zoom, 1);
        map.draw(&mut frame);
        if format == PixelFormat::Mono1 {
            assert!(frame.rows_mut().all(|row| row.last().unwrap() & 127 == 127));
        }
    }
}

#[test]
fn native_rgb_matches_the_displayed_crop_and_preserves_gutters_and_controls() {
    let mut map = quadrants();
    let frame = Frame::new(320, 360, 320 * 360).unwrap();
    let mut rgb = vec![0x123456; 200 * 200];
    let paint = |map: &Illustration, pixels: &mut [u32]| {
        map.paint_color(&frame, pixels, 200, (20, 10, 160, 180))
    };
    paint(&map, &mut rgb);
    assert_eq!(rgb[50 * 200 + 50], 0xff0000);
    assert_eq!(rgb[50 * 200 + 150], 0x00ff00);
    assert_eq!(rgb[150 * 200 + 50], 0x0000ff);
    assert_eq!(rgb[150 * 200 + 150], 0xffffff);
    for (x, y) in [(10, 100), (100, 22), (100, 177), (175, 100)] {
        assert_eq!(rgb[y * 200 + x], 0x123456);
    }
    map.touch(Gesture::Tap(52, 78), &frame);
    paint(&map, &mut rgb);
    assert_eq!(rgb[100 * 200 + 100], 0xff0000);
}

#[test]
fn decoding_and_zoom_use_bounded_working_memory() {
    // Synthetic progressive JPEG from the X4 cover suite. Count this thread's
    // Rust allocations, excluding setup, source bytes, stack, frame and OS.
    let data = include_bytes!("../../../../esp32/src/x4/daily/cover/progressive.epub");
    let bytes = Publication::open(&data[..])
        .unwrap()
        .cover_image(4 << 20)
        .unwrap();
    let mut frame = Frame::new(320, 360, 320 * 360).unwrap();
    let mut image = None;
    let decode = allocation_counter::measure(|| {
        image = Some(Illustration::new(&bytes, "Map", 100).unwrap());
    });
    let mut map = image.unwrap();
    assert!(decode.bytes_max < 6 << 20, "{decode:?}");
    let zoom = allocation_counter::measure(|| {
        for _ in 0..4 {
            map.zoom_in();
        }
        map.draw(&mut frame);
    });
    eprintln!(
        "Illustration decode peak {} bytes, zoom peak {} bytes",
        decode.bytes_max, zoom.bytes_max
    );
    assert!(zoom.bytes_max < 64 << 10, "{zoom:?}");
    let excessive = vec![0; (4 << 20) + 1];
    let reject = allocation_counter::measure(|| {
        assert!(Illustration::new(&excessive, "", 100).is_err());
    });
    assert_eq!(reject.bytes_max, 0);
    assert!(Illustration::new(&bytes[..bytes.len() / 2], "", 100).is_err());
    assert!(Illustration::new(b"<svg/>", "", 100).is_err());
}

#[test]
fn extreme_aspect_ratios_and_unicode_labels_stay_in_the_display_area() {
    let label = "☀\nété ລາວ  Coastline ".repeat(100);
    for (w, h) in [(4096, 1), (1, 4096)] {
        let data = png(w, h, &vec![64; 4096 * 3]);
        let mut map = Illustration::new(&data, &label, 200).unwrap();
        assert_eq!(map.caption.chars().count(), 128);
        assert!(!map.caption.contains('\n'));
        let mut frame = Frame::new(320, 360, 320 * 360).unwrap();
        for _ in 0..5 {
            map.draw(&mut frame);
            let Layout { x, y, .. } = map.layout(&frame);
            assert!(x.visible > 0 && y.visible > 0);
            assert_eq!(frame.gray_at(x.start, y.start), 64);
            assert!(x.start + x.visible <= frame.width() && y.start + y.visible <= frame.height());
            map.zoom_in();
        }
        map.paint_color(&frame, &mut [], 320, (900, 0, 0, 99));
    }
}
