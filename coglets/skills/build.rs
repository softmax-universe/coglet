fn main() {
    // Strip optional names, not executable code; keep the release profile intact.
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("wasm") {
        println!("cargo:rustc-link-arg=--strip-all");
    }
}
