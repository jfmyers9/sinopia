use super::*;
use io::ErrorKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    High,
    Low,
    Wait(u64),
    Mount,
    Read,
    Unmount,
}
use Op::*;

#[derive(Default)]
struct Mock {
    trace: Vec<Op>,
    faults: Vec<(Op, ErrorKind)>,
}

impl Mock {
    fn call(&mut self, op: Op) -> io::Result<()> {
        self.trace.push(op);
        if self.faults.first().is_some_and(|fault| fault.0 == op) {
            return Err(self.faults.remove(0).1.into());
        }
        Ok(())
    }
}

impl Slot for &mut Mock {
    fn gate_high(&mut self, high: bool) -> io::Result<()> {
        self.call(if high { High } else { Low })
    }
    fn delay(&mut self, ms: u64) {
        self.trace.push(Wait(ms));
    }
    fn mount_fat(&mut self) -> io::Result<()> {
        self.call(Mount)
    }
    fn read_sector_zero(&mut self) -> io::Result<()> {
        self.call(Read)
    }
    fn unmount(&mut self) -> io::Result<()> {
        self.call(Unmount)
    }
}

const START: [Op; 5] = [High, Wait(80), Low, Wait(120), Mount];

#[test]
fn retries_both_mount_and_sector_read_then_holds_low_until_drop() {
    let mut slot = Mock::default();
    slot.faults
        .extend([(Mount, ErrorKind::NotFound), (Read, ErrorKind::TimedOut)]);
    let card = Mounted::mount(&mut slot).unwrap();
    let mut expected = START.repeat(2);
    expected.extend([Read, Unmount]);
    expected.extend(START);
    expected.push(Read);
    assert_eq!(card.0.trace, expected);
    drop(card);
    expected.extend([Unmount, High]);
    assert_eq!(slot.trace, expected);
}

#[test]
fn unavailable_or_unreadable_card_stops_after_four_attempts_and_disables_gate() {
    for fault in [Mount, Read] {
        let mut slot = Mock::default();
        slot.faults.extend([(fault, ErrorKind::TimedOut); 5]);
        let mut cycle = START.to_vec();
        if fault == Read {
            cycle.extend([Read, Unmount]);
        }
        let mut expected = cycle.repeat(4);
        expected.push(High);
        let error = Mounted::mount(&mut slot).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::TimedOut);
        assert_eq!(slot.trace, expected);
    }
}

#[test]
fn unmount_failure_never_cycles_a_live_gate_or_reuses_the_handle() {
    for fail_read in [false, true] {
        let mut slot = Mock::default();
        if fail_read {
            slot.faults.push((Read, ErrorKind::TimedOut));
        }
        slot.faults.push((Unmount, ErrorKind::ResourceBusy));
        if fail_read {
            assert_eq!(
                Mounted::mount(&mut slot).err().unwrap().kind(),
                ErrorKind::ResourceBusy
            );
        } else {
            drop(Mounted::mount(&mut slot).unwrap());
        }
        assert_eq!(slot.trace, [&START[..], &[Read, Unmount]].concat());
    }
}

#[test]
fn failed_enable_and_dma_allocation_stop_without_retry() {
    let mut slot = Mock::default();
    slot.faults.push((Low, ErrorKind::PermissionDenied));
    assert!(Mounted::mount(&mut slot).is_err());
    assert_eq!(slot.trace, [High, Wait(80), Low, High]);

    let mut slot = Mock::default();
    slot.faults.push((Read, ErrorKind::OutOfMemory));
    assert_eq!(
        Mounted::mount(&mut slot).err().unwrap().kind(),
        ErrorKind::OutOfMemory
    );
    assert_eq!(slot.trace, [&START[..], &[Read, Unmount, High]].concat());
}

#[test]
fn explicit_sleep_cleanup_reports_errors_without_a_second_unmount() {
    let mut slot = Mock::default();
    slot.faults.push((Unmount, ErrorKind::ResourceBusy));
    let mut card = Mounted::mount(&mut slot).unwrap();
    assert_eq!(card.close().unwrap_err().kind(), ErrorKind::ResourceBusy);
    drop(card);
    assert_eq!(slot.trace, [&START[..], &[Read, Unmount]].concat());
}
