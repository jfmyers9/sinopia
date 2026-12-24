#![cfg(feature = "sdcard")]
#[allow(dead_code)]
#[path = "support/card.rs"]
mod card;

use sinopia_esp32::x4::light;
use std::fs;

#[test]
fn frontlight_uses_only_sinopia_and_recovers_previous_complete_mix() {
    let card = card::Card::new();
    let root = &card.0;
    assert_eq!(light::load(root).unwrap(), (0, 50));
    assert!(light::save(root, (101, 0)).is_err());
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    light::save(root, (100, 0)).unwrap();
    light::save(root, (5, 90)).unwrap();
    assert_eq!(light::load(root).unwrap(), (5, 90));
    assert_eq!(fs::read_dir(root).unwrap().count(), 1);
    let path = root.join("Sinopia/frontlight.txt");
    fs::write(path.with_extension("new"), "v1 99 99\n").unwrap();
    for broken in [
        "v1 5 9",
        "v1 101 40\n",
        "v1 3 200\n",
        "v2 40 90\n",
        &"9".repeat(65),
    ] {
        fs::write(&path, broken).unwrap();
        assert_eq!(light::load(root).unwrap(), (100, 0));
    }
}
