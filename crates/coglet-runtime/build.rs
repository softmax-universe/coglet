fn main() {
    println!("cargo:rerun-if-changed=src/mcp_socket_owner.c");
    println!("cargo:rerun-if-changed=src/mcp_process_custody.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/mcp_socket_owner.c")
            .file("src/mcp_process_custody.c")
            .warnings_into_errors(true)
            .compile("coglet_mcp_socket_owner");
        println!("cargo:rustc-link-lib=sandbox");
    }
}
