//! One CS interval per command, parameter block or QY data burst.
//! Run standalone on the host with rustc --edition 2024 --test transfer.rs.
use std::io;

pub(crate) const FIFO: usize = 64;
const ROW: usize = 800 / 8;
pub(crate) const BAND: usize = ROW * 8;

pub(crate) trait Port {
    fn dma(&self) -> bool;
    fn dc(&mut self, data: bool) -> io::Result<()>;
    fn cs(&mut self, high: bool) -> io::Result<()>;
    // Queue copies into the single driver-owned slot. Only the CPU's
    // encoding of the next band may overlap an outstanding transaction.
    fn queued(&self) -> bool;
    fn queue(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn complete(&mut self) -> io::Result<()>;

    fn drain_band(&mut self) -> io::Result<()> {
        if !self.queued() {
            return Ok(());
        }
        self.complete().and(self.cs(true))
    }

    fn band(&mut self, rows: &[[u8; ROW]; 8]) -> io::Result<()> {
        if !self.dma() {
            return self.write_selected(true, rows.as_flattened());
        }
        self.drain_band()?;
        self.dc(true)?;
        if let Err(e) = self
            .cs(false)
            .and_then(|()| self.queue(rows.as_flattened()))
        {
            let _ = self.cs(true);
            return Err(e);
        }
        Ok(())
    }

    fn write_selected(&mut self, data: bool, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty()
            || (bytes.len() > ROW && bytes.len() != BAND)
            || (!data && bytes.len() != 1)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let (burst, chunk) = if self.dma() {
            (BAND, BAND)
        } else {
            (ROW, FIFO)
        };
        for block in bytes.chunks(burst) {
            self.dc(data)?;
            let result = self.cs(false).and_then(|()| {
                for part in block.chunks(chunk) {
                    self.queue(part)?;
                    self.complete()?;
                }
                Ok(())
            });
            // Always attempt deselect. No further transfers after any error.
            result.and(self.cs(true))?;
        }
        Ok(())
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
        dma: bool,
        fail_at: Option<usize>,
        pending: bool,
        timeout: bool,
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
        fn dma(&self) -> bool {
            self.dma
        }
        fn dc(&mut self, data: bool) -> io::Result<()> {
            self.record(Data(data))
        }

        fn cs(&mut self, high: bool) -> io::Result<()> {
            self.record(SelectHigh(high))
        }

        fn queued(&self) -> bool {
            self.pending
        }
        fn complete(&mut self) -> io::Result<()> {
            assert!(self.pending);
            if self.timeout {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.pending = false;
            Ok(())
        }

        fn queue(&mut self, bytes: &[u8]) -> io::Result<()> {
            assert!(!self.pending);
            assert!((1..=if self.dma { BAND } else { FIFO }).contains(&bytes.len()));
            self.record(Bytes(bytes.to_vec()))?;
            self.pending = true;
            Ok(())
        }
    }

    #[test]
    fn overlap_changes_only_when_completion_is_collected() {
        for dma in [true, false] {
            let mut sync = Mock {
                dma,
                ..Default::default()
            };
            let mut piped = Mock {
                dma,
                ..Default::default()
            };
            for n in 0..75 {
                let rows = [[n; ROW]; 8];
                sync.write_selected(true, rows.as_flattened()).unwrap();
                piped.band(&rows).unwrap();
                assert_eq!(piped.queued(), dma);
            }
            piped.drain_band().unwrap();
            assert!(!piped.queued());
            assert_eq!(piped.events, sync.events);
        }
    }

    #[test]
    fn timeout_deselects_without_submitting_the_next_band() {
        let mut port = Mock {
            dma: true,
            timeout: true,
            ..Default::default()
        };
        port.band(&[[0; ROW]; 8]).unwrap();
        assert_eq!(
            port.band(&[[1; ROW]; 8]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(port.queued());
        assert_eq!(port.events.len(), 4);
        assert_eq!(port.events.last(), Some(&SelectHigh(true)));
    }

    #[test]
    fn identical_band_one_dma_transaction_or_sixteen_fifo_chunks() {
        let band = std::array::from_fn::<_, BAND, _>(|i| (i * 13) as u8);
        for dma in [true, false] {
            let mut port = Mock {
                dma,
                ..Default::default()
            };
            port.write_selected(true, &band).unwrap();
            let chunks: Vec<_> = port
                .events
                .iter()
                .filter_map(|event| match event {
                    Bytes(data) => Some(data.as_slice()),
                    _ => None,
                })
                .collect();
            assert_eq!(chunks.len(), if dma { 1 } else { 16 });
            assert_eq!(chunks.concat(), band);
            if dma {
                assert_eq!(
                    port.events,
                    [
                        Data(true),
                        SelectHigh(false),
                        Bytes(band.to_vec()),
                        SelectHigh(true)
                    ]
                );
            }
            let mut port = Mock {
                dma,
                fail_at: Some(3),
                ..Default::default()
            };
            assert!(port.write_selected(true, &band).is_err());
            assert_eq!(port.events.len(), 4);
            assert_eq!(port.events.last(), Some(&SelectHigh(true)));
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
