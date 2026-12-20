//! Emit the public streaming BookId and one normalized chapter. When supplied
//! byte offsets, also verify that the reader opens each containing page.
use sinopia_core::{Frame, Publication, ReadingPosition, TextReader, TextStyle};
use std::{env, fs, rc::Rc};

const FONT: &[u8] =
    include_bytes!("../../../crates/sinopia-core/tests/fixtures/LiberationSerif-Regular.ttf");

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let bytes = fs::read(args.next().expect("EPUB path"))?;
    let chapter: u32 = args.next().expect("chapter").parse()?;
    let book = Rc::new(Publication::open(bytes.as_slice()).unwrap());
    let section = book
        .open_chapter(chapter as usize)
        .unwrap()
        .expect("nonempty");
    let offsets = args
        .map(|s| s.parse::<usize>())
        .collect::<Result<Vec<_>, _>>()?;
    if !offsets.is_empty() {
        let frame = Frame::new(340, 420, 384000).unwrap();
        for size in [18, 32] {
            let mut reader =
                TextReader::from_publication(book.clone(), 0, FONT, &frame, TextStyle::new(size))
                    .unwrap();
            for &at in &offsets {
                let position = ReadingPosition {
                    chapter: Some(chapter),
                    byte_offset: at as u64,
                };
                assert!(reader.try_restore_position(position).unwrap());
                assert_eq!(reader.chapter_index(), Some(chapter as usize));
                let range = reader.page_range();
                assert!(range.contains(&at));
                assert_eq!(reader.page_text(), &section.text()[range]);
            }
        }
    }
    println!("{}", book.book_id());
    print!("{}", section.text());
    Ok(())
}
