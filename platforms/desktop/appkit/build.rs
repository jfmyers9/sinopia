fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/AppKit.m");
        println!("cargo:rerun-if-changed=src/Shaping.m");
        println!("cargo:rustc-link-lib=framework=CoreText");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rerun-if-changed=src/Accessibility.h");
        println!("cargo:rerun-if-changed=src/ReadingSettings.h");
        println!("cargo:rerun-if-changed=src/Review.h");
        println!("cargo:rerun-if-changed=src/Destination.h");
        println!("cargo:rerun-if-changed=src/Keychain.m");
        cc::Build::new()
            .file("src/AppKit.m")
            .file("src/Shaping.m")
            .file("src/Keychain.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("sinopia_appkit");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
        println!("cargo:rustc-link-lib=framework=Security");
    }
}
