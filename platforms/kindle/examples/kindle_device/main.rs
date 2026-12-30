//! Opt-in, foreground, portrait Kindle host. See platforms/kindle/device/.
#[cfg(not(feature = "filesystem"))]
fn main() {
    eprintln!("Enable --features filesystem to build the Kindle device reader.");
}

#[cfg(feature = "filesystem")]
mod fbink;
#[cfg(feature = "filesystem")]
mod power;
#[cfg(feature = "filesystem")]
mod pw5;
#[cfg(feature = "filesystem")]
mod reader;
#[cfg(feature = "filesystem")]
mod touch;

#[cfg(feature = "filesystem")]
fn main() -> std::io::Result<()> {
    reader::run()
}
