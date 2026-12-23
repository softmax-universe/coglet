use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, process::Command};
fn run(cmd: &mut Command) {
    assert!(
        cmd.status().expect("start build prerequisite").success(),
        "{cmd:?}"
    );
}
fn main() {
    println!("cargo:rerun-if-changed=native");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let archive = out.join("wamr.tar.gz");
    if !archive.exists() {
        // Retry stalls and dropped connections too, which plain `--retry` does
        // not. Name the file only once it is whole, so that a failed download
        // cannot break the next build.
        let partial = out.join("wamr.tar.gz.partial");
        run(Command::new("curl")
            .args(["--fail", "--location", "--retry", "5", "--retry-all-errors"])
            .args(["--connect-timeout", "20"])
            .args(["--speed-limit", "1024", "--speed-time", "20"])
            .arg("https://codeload.github.com/wasm-micro-runtime/wasm-micro-runtime/tar.gz/0e47872fb4e57833dbeccf7c312a406fa2dac2bc")
            .arg("-o")
            .arg(&partial));
        fs::rename(&partial, &archive).unwrap();
    }
    assert_eq!(
        format!("{:x}", Sha256::digest(fs::read(&archive).unwrap())),
        "3d051b3c332813aa217f59ac6b3e46bba1de892c915c4a6b54db9983640bbca7",
        "WAMR source checksum"
    );
    let source = out.join("wasm-micro-runtime-0e47872fb4e57833dbeccf7c312a406fa2dac2bc");
    // Re-extract the authenticated source before every rebuild. Never patch an
    // environment-supplied runtime or accept a different private struct layout.
    if source.exists() {
        fs::remove_dir_all(&source).unwrap();
    }
    run(Command::new("tar")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&out));
    let interp = source.join("core/iwasm/interpreter/wasm_interp_fast.c");
    let original = fs::read_to_string(&interp).unwrap();
    let before = "#define CHECK_INSTRUCTION_LIMIT()";
    let start = original.find(before).unwrap();
    let end = start + original[start..].find("\n\n#else").unwrap();
    let replacement = "#define CHECK_INSTRUCTION_LIMIT() do { \\\n    if (exec_env->instructions_to_execute <= 0) { \\\n        wasm_set_exception(module, \"instruction limit exceeded\"); \\\n        goto got_exception; \\\n    } \\\n    exec_env->instructions_to_execute--; \\\n} while (0)";
    let mut patched = original.clone();
    patched.replace_range(start..end, replacement);
    assert_ne!(original, patched);
    fs::write(&interp, patched).unwrap();
    // No guest code during native instantiation. The wrapper invokes reactor
    // initialization (or standalone ctors) under the SAME budget/deadline.
    let runtime = source.join("core/iwasm/interpreter/wasm_runtime.c");
    let mut runtime_source = fs::read_to_string(&runtime).unwrap();
    let begin = runtime_source
        .find("static bool\nexecute_post_instantiate_functions(")
        .unwrap();
    let end = begin
        + runtime_source[begin..]
            .find("\nstatic bool\nexecute_malloc_function(")
            .unwrap();
    runtime_source.replace_range(begin..end, "static bool\nexecute_post_instantiate_functions(WASMModuleInstance *module_inst, bool is_sub_inst, WASMExecEnv *exec_env_main) {\n    (void)module_inst; (void)is_sub_inst; (void)exec_env_main;\n    return true;\n}\n\n");
    fs::write(&runtime, runtime_source).unwrap();
    // Every loaded module has its own pool, supplied zeroed by calloc. Upstream
    // writes all of it on creation and destruction, which would make each pool
    // fully resident; without that, a module costs only the pages it uses.
    let heap = source.join("core/shared/mem-alloc/ems/ems_kfc.c");
    let mut heap_source = fs::read_to_string(&heap).unwrap();
    for clear in [
        "    memset(base_addr, 0, heap_max_size);\n",
        "    memset(heap->base_addr, 0, heap->current_size);\n",
    ] {
        assert_eq!(heap_source.matches(clear).count(), 1, "pinned pool clear");
        heap_source = heap_source.replace(clear, "");
    }
    fs::write(&heap, heap_source).unwrap();
    // Another module's thread may be searching this cluster's list, under the
    // cluster's lock, while the environment leaves it.
    let threads = source.join("core/iwasm/libraries/thread-mgr/thread_manager.c");
    let threads_source = fs::read_to_string(&threads).unwrap();
    let remove =
        "    if (bh_list_remove(&cluster->exec_env_list, exec_env) != 0)\n        ret = false;\n";
    assert_eq!(threads_source.matches(remove).count(), 1, "pinned removal");
    let locked = format!(
        "    if (can_destroy_cluster)\n        os_mutex_lock(&cluster->lock);\n{remove}    if (can_destroy_cluster)\n        os_mutex_unlock(&cluster->lock);\n"
    );
    fs::write(&threads, threads_source.replace(remove, &locked)).unwrap();
    // Upstream marks EVERY Apple-arm64 mapping MAP_JIT, including the
    // interpreter's PROT_NONE/RW linear memory. Hardened hosts correctly refuse
    // that authority without allow-jit. Data is not executable: preserve the
    // existing Darwin guard and reserve MAP_JIT for explicit executable maps on
    // macOS. On iOS, omit MAP_JIT and fail closed on any MMAP_PROT_EXEC request
    // in both os_mmap and os_mprotect so executable pages are never requested.
    let target = env::var("TARGET").unwrap();
    let is_ios = target == "aarch64-apple-ios" || target == "aarch64-apple-ios-sim";
    let mapping = source.join("core/shared/platform/common/posix/posix_memmap.c");
    let mut mapping_source = fs::read_to_string(&mapping).unwrap();
    let before = "    int map_flags = MAP_ANONYMOUS | MAP_PRIVATE | MAP_JIT;";
    assert_eq!(
        mapping_source.matches(before).count(),
        1,
        "pinned Darwin mapping"
    );
    mapping_source = mapping_source.replace(
        before,
        if is_ios {
            "    int map_flags = MAP_ANONYMOUS | MAP_PRIVATE;"
        } else {
            "    int map_flags = MAP_ANONYMOUS | MAP_PRIVATE;\n    if (prot & MMAP_PROT_EXEC)\n        map_flags |= MAP_JIT;"
        },
    );
    if is_ios {
        let mmap_exec = "    if (prot & MMAP_PROT_EXEC)\n        map_prot |= PROT_EXEC;\n\n#if defined(BUILD_TARGET_X86_64)";
        assert_eq!(
            mapping_source.matches(mmap_exec).count(),
            1,
            "pinned os_mmap exec protection"
        );
        mapping_source = mapping_source.replace(
            mmap_exec,
            "    if (prot & MMAP_PROT_EXEC)\n        return NULL;\n\n#if defined(BUILD_TARGET_X86_64)",
        );
        let mprotect_exec = "    if (prot & MMAP_PROT_EXEC)\n        map_prot |= PROT_EXEC;\n\n    return mprotect(addr, request_size, map_prot);";
        assert_eq!(
            mapping_source.matches(mprotect_exec).count(),
            1,
            "pinned os_mprotect exec protection"
        );
        mapping_source = mapping_source.replace(
            mprotect_exec,
            "    if (prot & MMAP_PROT_EXEC)\n        return -1;\n\n    return mprotect(addr, request_size, map_prot);",
        );
    }
    fs::write(&mapping, mapping_source).unwrap();
    let (platform, arch) = match target.as_str() {
        "x86_64-unknown-linux-gnu" => ("linux", "X86_64"),
        "aarch64-unknown-linux-gnu" => ("linux", "AARCH64"),
        "armv7-unknown-linux-gnueabihf" => ("linux", "ARMV7"),
        "x86_64-apple-darwin" => ("darwin", "X86_64"),
        "aarch64-apple-darwin" | "aarch64-apple-ios" | "aarch64-apple-ios-sim" => {
            ("darwin", "AARCH64")
        }
        _ => panic!("unqualified WAMR target: {target}"),
    };
    let mut config = cmake::Config::new("native");
    config
        .define("WAMR_ROOT", &source)
        .define("WAMR_BUILD_PLATFORM", platform)
        .define("WAMR_BUILD_TARGET", arch);
    if target == "aarch64-apple-ios" || target == "aarch64-apple-ios-sim" {
        config
            .define("CMAKE_SYSTEM_NAME", "iOS")
            .define("CMAKE_OSX_ARCHITECTURES", "arm64")
            .define(
                "CMAKE_OSX_SYSROOT",
                if target == "aarch64-apple-ios-sim" {
                    "iphonesimulator"
                } else {
                    "iphoneos"
                },
            )
            .define("CMAKE_OSX_DEPLOYMENT_TARGET", "15.0");
    } else if platform == "darwin" {
        config.define(
            "CMAKE_OSX_ARCHITECTURES",
            if arch == "AARCH64" { "arm64" } else { "x86_64" },
        );
    }
    let dst = config.build();
    println!("cargo:rustc-link-search=native={}/lib", dst.display());
    println!("cargo:rustc-link-lib=static=coglet_wamr_native");
    for lib in ["pthread", "m", "dl"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
