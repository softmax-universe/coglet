fn main() {
    // Embedded recovery commands carry hex Wasm bytes under a fixed byte cap.
    // Strip optional names, not executable code; keep the release profile intact.
    if std::env::var("CARGO_CFG_TARGET_FAMILY").as_deref() == Ok("wasm") {
        println!("cargo:rustc-link-arg=--strip-all");
        // Remove relocation padding from the linked code, preserving its behavior.
        println!("cargo:rustc-link-arg=--compress-relocations");
    }
}
