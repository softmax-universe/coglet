use arc_eval::{Error, MAX_INPUT_BYTES, MAX_KIT_BYTES, evaluate, parse_kit, read_bounded};
use std::fs::File;
use std::io::{self, Write};

fn run() -> Result<(), Error> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() != 4 || args[0] != "--kit" || args[2] != "--input" {
        return Err(Error("usage: arc-eval --kit KIT.json --input CASES.jsonl"));
    }
    let kit = read_bounded(
        File::open(&args[1]).map_err(|_| Error("cannot open kit"))?,
        MAX_KIT_BYTES,
    )?;
    let kit = parse_kit(&kit)?;
    let cases = read_bounded(
        File::open(&args[3]).map_err(|_| Error("cannot open corpus"))?,
        MAX_INPUT_BYTES,
    )?;
    let report = evaluate(&cases, &kit)?;
    // Serialize before emitting anything: refused input never produces a partial report.
    let mut output =
        serde_json::to_vec_pretty(&report).map_err(|_| Error("report encoding failed"))?;
    output.push(b'\n');
    io::stdout()
        .lock()
        .write_all(&output)
        .map_err(|_| Error("report write failed"))
}
fn main() {
    if let Err(error) = run() {
        eprintln!("arc-eval: {error}");
        std::process::exit(2);
    }
}
