use std::{env, path::Path, process::ExitCode};

use sinopia::networking::{Cancellation, run_opds_with_cancel};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let (Some(endpoint), Some(library), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: opds CATALOG_URL LIBRARY_DIRECTORY".into());
    };
    let endpoint = endpoint.to_str().ok_or("invalid catalog URL")?;
    let cancel = Cancellation::default();
    let signal = cancel.clone();
    ctrlc::set_handler(move || signal.cancel())?;
    run_opds_with_cancel(endpoint, Path::new(&library), &cancel)
}
