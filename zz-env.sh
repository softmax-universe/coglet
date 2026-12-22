# TEMPORARY toolchain bootstrap for the hermetic sandbox; never published.
export HOME=/tmp/h CARGO_HOME=/tmp/rs/cargo RUSTUP_HOME=/tmp/rs/rustup CARGO_TARGET_DIR=/tmp/rs/target
mkdir -p /tmp/rs/bin /tmp/h
GL=$(ls -d /nix/store/*-glibc-2.* | grep -v -e '-bin$' -e '-dev$' | head -1)
LG=$(dirname $(ls /nix/store/*libgcc*/lib/libgcc_s.so.1 /nix/store/*gcc*-lib/lib/libgcc_s.so.1 2>/dev/null | head -1))
LD=$GL/lib/ld-linux-x86-64.so.2
(uv venv -q /tmp/rs/venv && VIRTUAL_ENV=/tmp/rs/venv uv pip install -q ziglang cmake ninja patchelf) >/dev/null
PE=/tmp/rs/venv/bin/patchelf
fix() { for f in "$@"; do [ -f "$f" ] && $PE --set-interpreter $LD "$f" 2>/dev/null; done; true; }
curl -sSfL https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init -o /tmp/rs/rustup-init; chmod +x /tmp/rs/rustup-init
$PE --set-interpreter $LD /tmp/rs/rustup-init
export LD_LIBRARY_PATH=$LG:$(dirname $(ls /nix/store/*zlib*/lib/libz.so.1 | head -1))
# Install the toolchain directly (rustup proxies re-exec unpatched binaries).
/tmp/rs/rustup-init -y --no-modify-path --profile minimal --default-toolchain none >/dev/null 2>&1
$PE --set-interpreter $LD $CARGO_HOME/bin/rustup 2>/dev/null
for f in $CARGO_HOME/bin/*; do fix $f; done
$CARGO_HOME/bin/rustup toolchain install 1.100.0 --profile minimal -t wasm32-wasip1 -c clippy -c rustfmt >/tmp/rs/rustup.log 2>&1 || tail -20 /tmp/rs/rustup.log
TC=$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu
fix $TC/bin/* $TC/libexec/* $TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/* $TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/gcc-ld/*
Z=/tmp/rs/venv/bin/python
cat > /tmp/rs/bin/cc <<EOF
#!$(command -v sh)
n=\$#
while [ \$n -gt 0 ]; do a=\$1; shift; n=\$((n-1)); case "\$a" in --target=*) ;; *) set -- "\$@" "\$a";; esac; done
exec $Z -m ziglang cc -target x86_64-linux-gnu.2.38 -Wl,--dynamic-linker=$LD "\$@"
EOF
sed_free() { :; }
printf '#!%s\nexec %s -m ziglang c++ -target x86_64-linux-gnu.2.38 "$@"\n' "$(command -v sh)" $Z > /tmp/rs/bin/c++
printf '#!%s\nexec %s -m ziglang ar "$@"\n' "$(command -v sh)" $Z > /tmp/rs/bin/ar
printf '#!%s\nexec %s -m ziglang ranlib "$@"\n' "$(command -v sh)" $Z > /tmp/rs/bin/ranlib
chmod +x /tmp/rs/bin/*
CM=$(echo /tmp/rs/venv/lib/python3.12/site-packages/cmake/data/bin/cmake)
fix $CM /tmp/rs/venv/bin/ninja
cp /tmp/rs/venv/bin/ninja /tmp/rs/bin/ninja
export PATH=$TC/bin:/tmp/rs/bin:$(dirname $CM):/tmp/rs/venv/lib/python3.12/site-packages/ninja/data/bin:$PATH
export CC=/tmp/rs/bin/cc CXX=/tmp/rs/bin/c++ AR=/tmp/rs/bin/ar RANLIB=/tmp/rs/bin/ranlib CMAKE_GENERATOR=Ninja
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/rs/bin/cc CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
