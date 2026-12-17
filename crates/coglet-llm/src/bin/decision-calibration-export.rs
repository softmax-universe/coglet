//! Offline-only operator entrypoint; no provider or production journal discovery.
use coglet_llm::decide::calibration::{export_fixture, read_manifest};
use std::{io::Write, path::Path};

fn run() -> Result<(), ()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 4 || args[0] != "--mock-journal" || args[2] != "--requests" {
        return Err(());
    }
    let requests = read_manifest(Path::new(&args[3])).map_err(|_| ())?;
    let bytes = export_fixture(Path::new(&args[1]), &requests).map_err(|_| ())?;
    std::io::stdout().lock().write_all(&bytes).map_err(|_| ())
}
fn main() {
    if run().is_err() {
        // Deliberately omit paths, SQL errors and private request/result bytes.
        eprintln!(
            "export refused; use decision-calibration-export --mock-journal CLOSED_FIXTURE_DB --requests CANONICAL_MANIFEST_JSON"
        );
        std::process::exit(2);
    }
}
