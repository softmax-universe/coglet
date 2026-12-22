//! `r3 IN OUT`: read a guest (Wasm or WAT), apply the R3 NaN rewrite that
//! admission requires, write Wasm.
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let wasm = wat::parse_file(&args[1]).expect("read guest");
    let (rewritten, _) = coglet_engine::nancanon::canonicalize(&wasm).expect("rewrite");
    std::fs::write(&args[2], rewritten).expect("write guest");
}
