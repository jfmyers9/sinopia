use super::*;
use std::cell::Cell;

#[test]
fn irregular_fragments_keep_order_with_one_short_tail_after_teardown() {
    let book: Vec<_> = (0..=250u8).cycle().take((1 << 20) + 123).collect();
    let released = Cell::new(false);
    let (mut calls, mut writes, mut offset) = (0, 0, 0);
    stage(
        &|| false,
        |sink| {
            let mut input = &book[..];
            for size in [7, 13, 29, 1, 112, 512, 311].into_iter().cycle() {
                if input.is_empty() {
                    break;
                }
                let (part, rest) = input.split_at(size.min(input.len()));
                calls += 1;
                assert!(sink(part));
                input = rest;
            }
            released.set(true);
            Ok(())
        },
        |bytes| {
            assert_eq!(bytes.len(), if released.get() { 123 } else { 4096 });
            assert_eq!(bytes, &book[offset..offset + bytes.len()]);
            offset += bytes.len();
            writes += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(offset, book.len());
    assert_eq!((calls, writes), (7454, 257));
}

#[test]
fn exact_limit_without_a_full_book_allocation_or_an_empty_tail_write() {
    let fragment = [9; 512];
    for excess in [false, true] {
        let mut writes = 0;
        let result = stage(
            &|| false,
            |sink| {
                for _ in 0..65536 {
                    assert!(sink(&fragment));
                }
                if excess {
                    assert!(!sink(&[1]));
                    return Err(TransportError::Cancelled);
                }
                Ok(())
            },
            |bytes| {
                assert_eq!(bytes.len(), 4096);
                writes += 1;
                Ok(())
            },
        );
        assert_eq!(writes, 8192);
        assert_eq!(
            result,
            if excess {
                Err(Failure::Storage)
            } else {
                Ok(())
            }
        );
    }
}

#[test]
fn incomplete_response_or_failed_teardown_discards_the_tail() {
    for error in [TransportError::Timeout, TransportError::Offline] {
        let mut writes = 0;
        let result = stage(
            &|| false,
            |sink| {
                assert!(sink(&[3; 4100]));
                Err(error)
            },
            |bytes| {
                assert_eq!(bytes.len(), 4096);
                writes += 1;
                Ok(())
            },
        );
        assert_eq!(result, Err(Failure::Network));
        assert_eq!(writes, 1);
    }
}

#[test]
fn failed_full_or_tail_write_is_never_retried() {
    for fail_at in [1, 2] {
        let mut writes = 0;
        let result = stage(
            &|| false,
            |sink| {
                if !sink(&[2; 4113]) {
                    assert!(!sink(&[3; 4096]));
                    return Err(TransportError::Cancelled);
                }
                Ok(())
            },
            |bytes| {
                writes += 1;
                assert_eq!(bytes.len(), if writes == 1 { 4096 } else { 17 });
                if writes == fail_at {
                    return Err(ErrorKind::WriteZero.into());
                }
                Ok(())
            },
        );
        assert_eq!(result, Err(Failure::Storage));
        assert_eq!(writes, fail_at);
    }
}

#[test]
fn cancellation_before_receive_during_write_or_before_final_flush_stops_staging() {
    assert_eq!(
        stage(&|| true, |_| panic!(), |_| panic!()),
        Err(Failure::Stopped)
    );
    let stop = Cell::new(false);
    for during_write in [false, true] {
        stop.set(false);
        let mut writes = 0;
        let result = stage(
            &|| stop.get(),
            |sink| {
                assert_eq!(sink(&[4; 4097]), !during_write);
                stop.set(true);
                Ok(())
            },
            |_| {
                writes += 1;
                stop.set(during_write);
                Ok(())
            },
        );
        assert_eq!(result, Err(Failure::Stopped));
        assert_eq!(writes, 1);
    }
    stop.set(false);
    let result = stage(
        &|| stop.get(),
        |sink| {
            assert!(sink(b"tail"));
            Ok(())
        },
        |_| {
            stop.set(true);
            Ok(())
        },
    );
    assert_eq!(result, Err(Failure::Stopped));
}
