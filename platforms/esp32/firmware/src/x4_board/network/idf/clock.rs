//! One-shot SNTP bootstrap. IDF's default SNTP handler would set the clock
//! before we could inspect the reply. Here only two agreeing public sources
//! can set it. NTP is unauthenticated and cannot defeat an on-path attacker.
use super::super::valid_clock;
use super::{Budget, Error, Result};
use std::{
    ffi::CStr,
    io,
    net::{Ipv4Addr, UdpSocket},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const WINDOW: Duration = Duration::from_secs(10);
const NTP_EPOCH: u32 = 2_208_988_800;

pub(super) trait Datagram {
    fn send(&self, bytes: &[u8]) -> io::Result<usize>;
    fn recv(&self, bytes: &mut [u8]) -> io::Result<usize>;
}

impl Datagram for UdpSocket {
    fn send(&self, bytes: &[u8]) -> io::Result<usize> {
        UdpSocket::send(self, bytes)
    }

    fn recv(&self, bytes: &mut [u8]) -> io::Result<usize> {
        UdpSocket::recv(self, bytes)
    }
}

fn public(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 168, ..]
            | [192, 0, 0 | 2, _]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

fn utc(seconds: u32) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds.into())
}

fn decode(bytes: &[u8], nonce: [u8; 8]) -> Result<u32> {
    if bytes.len() != 48
        || bytes[0] >> 6 == 3 // unsynchronized
        || !matches!(bytes[0] & 0x3f, 0x1c | 0x24) // v3/v4 server
        || !(1..=15).contains(&bytes[1])
        || bytes[24..32] != nonce
    {
        return Err(Error::Offline);
    }
    // NTP timestamps are seconds with 32 fractional bits. The server
    // cannot spend more time processing than our entire receive window.
    // Modular differences also work across the 2036 era rollover.
    let rx = u64::from_be_bytes(bytes[32..40].try_into().map_err(|_| Error::Offline)?);
    let tx = u64::from_be_bytes(bytes[40..48].try_into().map_err(|_| Error::Offline)?);
    if rx == 0 || tx == 0 || tx.wrapping_sub(rx) > (2 << 32) {
        return Err(Error::Offline);
    }
    let seconds = ((tx >> 32) as u32).wrapping_sub(NTP_EPOCH);
    if !valid_clock(utc(seconds)) {
        return Err(Error::Offline);
    }
    Ok(seconds)
}

fn sample(socket: impl Datagram, nonce: [u8; 8], budget: &Budget<'_>) -> Result<u32> {
    budget.check()?;
    let mut request = [0; 48];
    request[0] = 0x23; // v4, client
    request[40..].copy_from_slice(&nonce);
    if nonce == [0; 8] || socket.send(&request).ok() != Some(request.len()) {
        return Err(Error::Offline);
    }
    let start = Instant::now();
    // Leave a byte for detecting oversized datagrams even on truncation.
    let mut reply = [0; 49];
    loop {
        budget.check()?;
        if start.elapsed() >= Duration::from_secs(2) {
            return Err(Error::Timeout);
        }
        match socket.recv(&mut reply) {
            Ok(n) => return decode(&reply[..n], nonce),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) if e.kind() == io::ErrorKind::TimedOut => return Err(Error::Timeout),
            Err(_) => return Err(Error::Offline),
        }
    }
}

pub(super) fn ensure<S: Datagram>(
    budget: &Budget<'_>,
    now: impl Fn() -> SystemTime,
    resolve: impl Fn(&CStr, &Budget<'_>) -> Result<Ipv4Addr>,
    open: impl Fn(Ipv4Addr) -> Result<(S, [u8; 8])>,
    set: impl FnOnce(u32) -> Result<()>,
) -> Result<()> {
    budget.check()?;
    if valid_clock(now()) {
        return Ok(());
    }
    // DNS and both samples share one window, inside the HTTPS deadline.
    let window = Budget::new(budget.cancelled);
    window
        .deadline
        .set(budget.deadline.get().min(Instant::now() + WINDOW));
    // Keep a single missing lookup from consuming the whole window.
    // Use a spare source only on a missing response. A malformed packet,
    // private address, duplicate source or disagreement still fails closed.
    let mut sources = [c"time.cloudflare.com", c"time.google.com", c"time.nist.gov"].into_iter();
    let mut next = |previous: Option<Ipv4Addr>| {
        for name in sources.by_ref() {
            window.check()?;
            let lookup = Budget::new(window.cancelled);
            lookup.deadline.set(
                window
                    .deadline
                    .get()
                    .min(Instant::now() + Duration::from_secs(2)),
            );
            let answer = resolve(name, &lookup);
            window.check()?;
            let ip = match answer {
                Ok(ip) if lookup.check().is_ok() => ip,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Ok(_) | Err(Error::Timeout | Error::Offline) => {
                    println!("X4 clock dns-unavailable");
                    continue;
                }
                Err(e) => return Err(e),
            };
            if !public(ip) || previous == Some(ip) {
                return Err(Error::Offline);
            }
            let (socket, nonce) = open(ip)?;
            let reply = sample(socket, nonce, &window);
            window.check()?;
            match reply {
                Ok(seconds) => {
                    println!("X4 clock sample-accepted");
                    return Ok((ip, seconds));
                }
                Err(Error::Timeout) => println!("X4 clock sample-timeout"),
                Err(e) => {
                    println!("X4 clock sample-failed");
                    return Err(e);
                }
            }
        }
        Err(Error::Timeout)
    };
    let (first_ip, first) = next(None)?;
    let start = Instant::now();
    let (_, second) = next(Some(first_ip))?;
    // Account for elapsed lookup time, whole-second precision and leap smear.
    if (u64::from(first) + start.elapsed().as_secs()).abs_diff(second.into()) > 3 {
        return Err(Error::Offline);
    }
    window.check()?;
    set(second)?;
    window.check()?;
    let current = now();
    if !valid_clock(current)
        || !current
            .duration_since(utc(second))
            .is_ok_and(|d| d.as_secs() <= 1)
    {
        return Err(Error::Offline);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const NONCE: [u8; 8] = *b"testonly";
    const NOW: u32 = 1_800_000_000;
    const A: Ipv4Addr = Ipv4Addr::new(1, 2, 3, 4);
    const B: Ipv4Addr = Ipv4Addr::new(5, 6, 7, 8);

    fn packet(unix: u32) -> [u8; 48] {
        let mut bytes = [0; 48];
        bytes[0] = 0x24;
        bytes[1] = 2;
        bytes[24..32].copy_from_slice(&NONCE);
        bytes[40..44].copy_from_slice(&unix.wrapping_add(NTP_EPOCH).to_be_bytes());
        bytes[44] = 1;
        bytes.copy_within(40..48, 32);
        bytes
    }

    #[test]
    fn validate_server_origin_framing_and_dates_across_ntp_era() {
        for unix in [1_704_067_200, 2_085_978_495, 2_085_978_496, 4_102_444_799] {
            assert_eq!(decode(&packet(unix), NONCE), Ok(unix));
        }
        for unix in [0, 1_704_067_199, 4_102_444_800, u32::MAX] {
            assert_eq!(decode(&packet(unix), NONCE), Err(Error::Offline));
        }
        let valid = packet(NOW);
        assert!(decode(&valid[..47], NONCE).is_err());
        assert!(decode(&[0; 49], NONCE).is_err());
        assert!(decode(&valid, [3; 8]).is_err());
        for receive in [NOW - 3, NOW + 1] {
            let mut bad = valid;
            bad[32..40].copy_from_slice(&packet(receive)[32..40]);
            assert!(decode(&bad, NONCE).is_err());
        }
        for (offset, value) in [(0, 0xe4), (0, 0x23), (0, 0x14), (1, 0), (1, 16)] {
            let mut bad = valid;
            bad[offset] = value;
            assert!(decode(&bad, NONCE).is_err());
        }
        for start in [32, 40] {
            let mut bad = valid;
            bad[start..start + 8].fill(0);
            assert!(decode(&bad, NONCE).is_err());
        }
    }

    struct Socket<'a> {
        closed: &'a Cell<usize>,
        reply: u32,
        cancel: Option<&'a Cell<bool>>,
    }

    impl Datagram for Socket<'_> {
        fn send(&self, bytes: &[u8]) -> io::Result<usize> {
            assert_eq!(bytes.len(), 48);
            assert_eq!(bytes[0], 0x23);
            assert_eq!(bytes[1..40], [0; 39]);
            assert_eq!(bytes[40..], NONCE);
            Ok(bytes.len())
        }

        fn recv(&self, bytes: &mut [u8]) -> io::Result<usize> {
            if self.reply == u32::MAX {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Some(cancel) = self.cancel {
                cancel.set(true);
                return Err(io::ErrorKind::WouldBlock.into());
            }
            bytes[..48].copy_from_slice(&packet(self.reply));
            Ok(48)
        }
    }

    impl Drop for Socket<'_> {
        fn drop(&mut self) {
            self.closed.set(self.closed.get() + 1);
        }
    }

    #[test]
    fn validate_both_sources_before_setting_once_and_reuse_valid_time() {
        for (second_ip, second_time, expected) in [
            (B, NOW + 1, Ok(())),
            (B, NOW + 60, Err(Error::Offline)),
            (B, 0, Err(Error::Offline)),
            (A, NOW, Err(Error::Offline)),
            (Ipv4Addr::LOCALHOST, NOW, Err(Error::Offline)),
        ] {
            let now = Cell::new(UNIX_EPOCH);
            let closed = Cell::new(0);
            let budget = Budget::new(&|| false);
            let deadline = budget.deadline.get();
            let run = || {
                ensure(
                    &budget,
                    || now.get(),
                    |host, window| {
                        assert_eq!(now.get(), UNIX_EPOCH);
                        assert!(window.deadline.get() <= Instant::now() + WINDOW);
                        match host.to_bytes() {
                            b"time.cloudflare.com" => Ok(A),
                            b"time.google.com" => Ok(second_ip),
                            _ => panic!("unexpected resolver input"),
                        }
                    },
                    |ip| {
                        assert_eq!(closed.get(), usize::from(ip == B));
                        Ok((
                            Socket {
                                closed: &closed,
                                reply: if ip == A { NOW } else { second_time },
                                cancel: None,
                            },
                            NONCE,
                        ))
                    },
                    |seconds| {
                        assert_eq!(closed.get(), 2);
                        now.set(utc(seconds));
                        Ok(())
                    },
                )
            };
            assert_eq!(run(), expected);
            if expected.is_ok() {
                assert_eq!(now.get(), utc(second_time));
                assert_eq!(run(), Ok(()));
            } else {
                assert_eq!(now.get(), UNIX_EPOCH);
            }
            assert_eq!(closed.get(), if second_ip == B { 2 } else { 1 });
            assert_eq!(budget.deadline.get(), deadline);
        }
    }

    #[test]
    fn missing_dns_or_time_reply_uses_spare_only_with_two_good_samples() {
        for (missing_dns, missing_time, expected) in [
            (0, 1, Ok(())),
            (2, 0, Ok(())),
            (1, 2, Err(Error::Timeout)),
            (0, 2, Ok(())),
        ] {
            let now = Cell::new(UNIX_EPOCH);
            let closed = Cell::new(0);
            let calls = Cell::new(0);
            let result = ensure(
                &Budget::new(&|| false),
                || now.get(),
                |name, lookup| {
                    let n = calls.get() + 1;
                    calls.set(n);
                    assert!(lookup.deadline.get() <= Instant::now() + Duration::from_secs(2));
                    if n == 3 {
                        assert_eq!(name, c"time.nist.gov");
                    }
                    if n == missing_dns {
                        return Err(Error::Timeout);
                    }
                    Ok(Ipv4Addr::new(1, 2, 3, n))
                },
                |ip| {
                    Ok((
                        Socket {
                            closed: &closed,
                            reply: if ip.octets()[3] == missing_time {
                                u32::MAX
                            } else {
                                NOW
                            },
                            cancel: None,
                        },
                        NONCE,
                    ))
                },
                |seconds| {
                    now.set(utc(seconds));
                    Ok(())
                },
            );
            assert_eq!(result, expected);
            assert_eq!(calls.get(), 3);
            assert_eq!(now.get() != UNIX_EPOCH, expected.is_ok());
        }
    }

    #[test]
    fn failed_or_ineffective_set_does_not_authorize_tls() {
        for outcome in [Err(Error::Offline), Ok(())] {
            let closed = Cell::new(0);
            let called = Cell::new(false);
            let result = ensure(
                &Budget::new(&|| false),
                || UNIX_EPOCH,
                |host, _| Ok(if host == c"time.cloudflare.com" { A } else { B }),
                |_| {
                    Ok((
                        Socket {
                            closed: &closed,
                            reply: NOW,
                            cancel: None,
                        },
                        NONCE,
                    ))
                },
                |_| {
                    called.set(true);
                    outcome
                },
            );
            assert!(called.get());
            assert_eq!(closed.get(), 2);
            assert_eq!(result, Err(Error::Offline));
        }
    }

    #[test]
    fn cancel_pending_receive_or_time_out_during_dns_without_installing() {
        let closed = Cell::new(0);
        let stop = Cell::new(false);
        let cancelled = || stop.get();
        let budget = Budget::new(&cancelled);
        for timeout in [true, false] {
            let result = ensure(
                &budget,
                || UNIX_EPOCH,
                |_, window| {
                    if timeout {
                        window.deadline.set(Instant::now());
                    }
                    Ok(A)
                },
                |_| {
                    Ok((
                        Socket {
                            closed: &closed,
                            reply: NOW,
                            cancel: Some(&stop),
                        },
                        NONCE,
                    ))
                },
                |_| panic!("late clock write"),
            );
            assert_eq!(
                result,
                Err(if timeout {
                    Error::Timeout
                } else {
                    Error::Cancelled
                })
            );
            assert_eq!(closed.get(), usize::from(!timeout));
        }
    }
}
