use std::process::{Command, Output};

fn export(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rustle-desktop"))
        .args(args)
        .args(["--output", "-"])
        .output()
        .unwrap()
}

// FNV-1a of the complete PGM, including the header. Review visual changes
// before updating these values. No platform-specific image encoder is used.
fn checksum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}

#[test]
fn reference_images() {
    for (profile, w, h, cover, resolution) in [
        ("x4-pro", 480, 800, 0x974abf27, 0xdc7895b2),
        ("waveshare", 800, 480, 0x5e20abe7, 0x1d7600da),
        ("pw5", 1236, 1648, 0x440267d0, 0x8826f58a),
        ("pw6", 1264, 1680, 0xdb18ba3f, 0x938d4e94),
    ] {
        for (card, expected) in [("cover", cover), ("resolution", resolution)] {
            let result = export(&["--profile", profile, "--card", card]);
            assert!(result.status.success(), "{result:?}");
            let header = format!("P5\n{w} {h}\n255\n");
            assert!(result.stdout.starts_with(header.as_bytes()));
            assert_eq!(result.stdout.len(), header.len() + w * h);
            assert_eq!(checksum(&result.stdout), expected, "{profile} {card}");
        }
    }
}

#[test]
fn default_profile_respects_exact_frame_limit() {
    let result = export(&["--frame-budget", "383999"]);
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert!(String::from_utf8_lossy(&result.stderr).contains("384000 bytes"));
    let result = export(&["--frame-budget", "384000"]);
    assert!(result.status.success());
    assert_eq!(checksum(&result.stdout), 0x974abf27);
}
