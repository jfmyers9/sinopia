fn main() {
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/AppKit.m");
        cc::Build::new()
            .file("src/AppKit.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("sinopia_appkit");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
    }
}
