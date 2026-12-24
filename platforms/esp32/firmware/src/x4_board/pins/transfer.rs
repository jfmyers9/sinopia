//! One CS interval per command, parameter block or 800-bit QY scan row.
//! Run standalone on the host with rustc --edition 2024 --test transfer.rs.
use std::io;

pub(crate) const FIFO: usize = 64;
const ROW: usize = 800 / 8;

pub(crate) trait Port {
    fn dc(&mut self, data: bool) -> io::Result<()>;
    fn cs(&mut self, high: bool) -> io::Result<()>;
    fn send(&mut self, bytes: &[u8]) -> io::Result<()>;

    fn write_selected(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() || bytes.len() > ROW || (!data && bytes.len() != 1) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.dc(data)?;
        let result = self.cs(false).and_then(|()| {
            for chunk in bytes.chunks(FIFO) {
                self.send(chunk)?;
            }
            Ok(())
        });
        // Attempt deselect even on a failed assertion or second chunk,
        // preserving the first error for Panel::present.
        result.and(self.cs(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Event {
        Data(bool),
        SelectHigh(bool),
        Bytes(Vec<u8>),
    }
    use Event::*;

    #[derive(Default)]
    struct Mock {
        events: Vec<Event>,
        fail_at: Option<usize>,
    }

    impl Mock {
        fn record(&mut self, event: Event) -> io::Result<()> {
            self.events.push(event);
            if self.fail_at == Some(self.events.len()) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            Ok(())
        }
    }

    impl Port for Mock {
        fn dc(&mut self, data: bool) -> io::Result<()> {
            self.record(Data(data))
        }

        fn cs(&mut self, high: bool) -> io::Result<()> {
            self.record(SelectHigh(high))
        }

        fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
            assert!((1..=64).contains(&bytes.len()));
            self.record(Bytes(bytes.to_vec()))
        }
    }

    #[test]
    fn preserve_command_parameters_and_entire_row_under_manual_cs() {
        let mut port = Mock::default();
        port.write_selected(false, &[0x50]).unwrap();
        port.write_selected(true, &[0x29, 7]).unwrap();
        let row = std::array::from_fn::<_, 100, _>(|i| i as u8);
        port.write_selected(true, &row).unwrap();
        assert_eq!(
            port.events,
            [
                Data(false),
                SelectHigh(false),
                Bytes(vec![0x50]),
                SelectHigh(true),
                Data(true),
                SelectHigh(false),
                Bytes(vec![0x29, 7]),
                SelectHigh(true),
                Data(true),
                SelectHigh(false),
                Bytes(row[..64].to_vec()),
                Bytes(row[64..].to_vec()),
                SelectHigh(true),
            ]
        );
    }

    #[test]
    fn fail_at_each_stage_and_stop_on_first_failed_chunk() {
        for stage in 1..=5 {
            let mut port = Mock {
                fail_at: Some(stage),
                ..Default::default()
            };
            let error = port.write_selected(true, &[0xff; 100]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            if stage == 1 {
                assert_eq!(port.events, [Data(true)]);
            } else {
                assert_eq!(port.events.last(), Some(&SelectHigh(true)));
                assert_eq!(port.events.len(), (stage + 1).min(5));
            }
        }
    }

    #[test]
    fn reject_oversized_rows_or_malformed_commands_before_select() {
        let mut port = Mock::default();
        assert!(port.write_selected(true, &[0; 101]).is_err());
        assert!(port.write_selected(true, &[]).is_err());
        assert!(port.write_selected(false, &[0; 2]).is_err());
        assert!(port.events.is_empty());
    }
}
