use super::*;
use core::cell::Cell;

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Policy(BodyError),
    Cancelled,
    Interrupted,
    Storage,
}

impl From<BodyError> for Failure {
    fn from(value: BodyError) -> Self {
        Self::Policy(value)
    }
}

#[test]
fn small_scratch_streams_both_framings_to_verified_eof() {
    // Only policy state and scratch are measured. Excludes the caller's
    // transport, destination and stack frames. Neither test holds a full body.
    assert!(size_of::<Body>() <= 2 * size_of::<usize>());
    const LEN: usize = 128 * 1024 + 7;
    let mut scratch = [0; 31];
    for expected in [None, Some(LEN as u64)] {
        let mut body = Body::new(LEN, expected).unwrap();
        let (mut sent, mut staged) = (0, 0);
        let mut probes = 0;
        loop {
            let step = body
                .step(
                    &mut scratch,
                    || Ok::<_, Failure>(()),
                    |buf| {
                        // Return short reads even when more data is available.
                        let count = buf.len().min(19).min(LEN - sent);
                        if sent == LEN {
                            assert_eq!(buf.len(), 1);
                            probes += 1;
                        }
                        for byte in &mut buf[..count] {
                            *byte = sent as u8;
                            sent += 1;
                        }
                        Ok(count)
                    },
                    |chunk| {
                        assert!(!chunk.is_empty());
                        for &byte in chunk {
                            assert_eq!(byte, staged as u8);
                            staged += 1;
                        }
                        Ok(())
                    },
                )
                .unwrap();
            match step {
                Step::More(next) => body = next,
                Step::Complete => break,
            }
        }
        assert_eq!((sent, staged, probes), (LEN, LEN, 1));
    }
}

#[test]
fn reject_bad_lengths_and_invalid_adapter_counts_before_writing() {
    assert_eq!(
        Body::new(8, Some(u64::MAX)).err(),
        Some(BodyError::TooLarge)
    );
    for (limit, declared, allowance, read, error) in [
        (2, None, 3, 3, BodyError::TooLarge),
        (0, None, 1, 1, BodyError::TooLarge),
        (8, Some(2), 3, 3, BodyError::LengthMismatch),
        (8, Some(2), 3, 0, BodyError::LengthMismatch),
        (usize::MAX, None, 8, 9, BodyError::InvalidRead),
    ] {
        let step = Body::new(limit, declared).unwrap().step(
            &mut [0; 8],
            || Ok::<_, BodyError>(()),
            |buf| {
                assert_eq!(buf.len(), allowance);
                Ok(read)
            },
            |_| panic!("rejected chunk reached the sink"),
        );
        assert_eq!(step.err(), Some(error));
    }
    let empty = Body::new(0, Some(0)).unwrap();
    let result = empty.step(
        &mut [],
        || Ok::<_, BodyError>(()),
        |_| panic!("empty buffer cannot establish EOF"),
        |_| panic!(),
    );
    assert_eq!(result.err(), Some(BodyError::EmptyBuffer));
}

#[test]
fn cancellation_before_or_during_read_stops_data_and_eof() {
    for count in [0, 1] {
        for pre_cancel in [true, false] {
            let cancelled = Cell::new(pre_cancel);
            let result = Body::new(1, None).unwrap().step(
                &mut [0; 1],
                || {
                    if cancelled.get() {
                        Err(Failure::Cancelled)
                    } else {
                        Ok(())
                    }
                },
                |_| {
                    assert!(!pre_cancel);
                    cancelled.set(true);
                    Ok(count)
                },
                |_| panic!("cancelled data reached the sink"),
            );
            assert_eq!(result.err(), Some(Failure::Cancelled));
        }
    }
}

#[test]
fn interrupted_source_or_sink_cannot_complete_a_partial_response() {
    for (declared, result, failure) in [
        (Some(4), Ok(0), Failure::Policy(BodyError::LengthMismatch)),
        (None, Err(Failure::Interrupted), Failure::Interrupted),
        (Some(4), Ok(2), Failure::Storage),
    ] {
        let first = Body::new(4, declared)
            .unwrap()
            .step(&mut [0; 2], || Ok::<_, Failure>(()), |_| Ok(2), |_| Ok(()))
            .unwrap();
        let Step::More(next) = first else {
            panic!("premature completion")
        };
        let step = next.step(
            &mut [0; 2],
            || Ok(()),
            |_| result,
            |_| Err(Failure::Storage),
        );
        assert_eq!(step.err(), Some(failure));
    }
}
