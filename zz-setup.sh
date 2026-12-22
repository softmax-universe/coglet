R=$PWD
cd /tmp
LD=$(ls /nix/store/*glibc-2.44*/lib/ld-linux-x86-64.so.2 | head -1); GL=$(dirname $LD)
GCCL=$(dirname $(ls /nix/store/*gcc-16.2.0-lib/lib/libgcc_s.so.1 | head -1)); ZL=$(dirname $(ls /nix/store/*zlib*/lib/libz.so.1 | head -1))
RP=$GL:$GCCL:$ZL
uv pip install -q --target /tmp/py ziglang cmake ninja patchelf
PE=/tmp/py/bin/patchelf
fix(){ for f in "$@"; do $PE --set-interpreter $LD "$f" 2>/dev/null; $PE --set-rpath "$RP:\$ORIGIN/../lib" "$f" 2>/dev/null; done; true; }
curl -sS -o rustup-init https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init; chmod +x rustup-init; $PE --set-interpreter $LD rustup-init
export RUSTUP_HOME=/tmp/tc/rustup CARGO_HOME=/tmp/tc/cargo
./rustup-init -y --profile minimal --default-toolchain none --no-modify-path >/dev/null 2>&1
$PE --set-interpreter $LD $CARGO_HOME/bin/rustup 2>/dev/null
$CARGO_HOME/bin/rustup toolchain install 1.100.0 --profile minimal -c rustfmt -c clippy -t wasm32-wasip1 >/dev/null 2>&1
TC=$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu
fix $TC/bin/* $TC/libexec/* $TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/* $TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/*
fix /tmp/py/cmake/data/bin/* /tmp/py/bin/ninja
ZIG=/tmp/py/ziglang/zig
mkdir -p /tmp/w; ln -sf /tmp/py/bin/ninja /tmp/w/ninja
for c in cc c++; do cat > /tmp/w/$c <<W
#!/bin/bash
a=()
for x in "\$@"; do case "\$x" in --target=*) ;; -lgcc_s) a+=(-lunwind);; *) a+=("\$x");; esac; done
exec $ZIG $c -target x86_64-linux-gnu.2.39 -Wl,--dynamic-linker=$LD -Wl,-rpath,$RP "\${a[@]}"
W
chmod +x /tmp/w/$c; done
for t in ar ranlib; do printf '#!/bin/bash\nexec %s %s "$@"\n' $ZIG $t > /tmp/w/$t; chmod +x /tmp/w/$t; done
export LD_LIBRARY_PATH=$TC/lib:$GCCL:$ZL
export PATH=$TC/bin:/tmp/w:/tmp/py/cmake/data/bin:$PATH
export CMAKE=/tmp/py/cmake/data/bin/cmake CC=/tmp/w/cc CXX=/tmp/w/c++ AR=/tmp/w/ar RANLIB=/tmp/w/ranlib CMAKE_GENERATOR=Ninja
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/w/cc CARGO_TARGET_DIR=/tmp/target CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
cd $R
