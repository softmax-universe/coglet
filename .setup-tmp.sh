export HOME=/tmp/h RUSTUP_HOME=/tmp/rustup CARGO_HOME=/tmp/cargo CARGO_TARGET_DIR=/tmp/target CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
mkdir -p $HOME /tmp/b
uv venv -q /tmp/v && uv pip install -q --python /tmp/v/bin/python ziglang patchelf cmake ninja 2>&1 | tail -2
curl -sSf https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-musl/rustup-init -o /tmp/rustup-init && chmod +x /tmp/rustup-init && /tmp/rustup-init -y -q --default-toolchain none --no-modify-path >/tmp/i.log 2>&1
export PATH=$CARGO_HOME/bin:/tmp/b:$PATH
rustup set default-host x86_64-unknown-linux-gnu >>/tmp/i.log 2>&1; rustup toolchain install 1.100.0 --profile minimal -c clippy -c rustfmt -t wasm32-wasip1 >>/tmp/i.log 2>&1
G=$(echo /nix/store/*-glibc-2.44-79/lib); L=$(echo /nix/store/*-gcc-16.2.0-lib/lib):$(echo /nix/store/*-gcc-16.2.0-libgcc/lib); Z=$(ls /nix/store/*zlib*/lib/libz.so.1 | head -1 | xargs dirname)
T=$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu
P="/tmp/v/bin/patchelf --set-interpreter $G/ld-linux-x86-64.so.2"
for f in $T/bin/* $T/libexec/* $T/lib/rustlib/x86_64-unknown-linux-gnu/bin/*; do $P --set-rpath "\$ORIGIN/../lib:$G:$L:$Z" $f 2>/dev/null; done
SP=/tmp/v/lib/python3.12/site-packages
$P --set-rpath $G:$L $SP/cmake/data/bin/cmake; $P --set-rpath $G:$L /tmp/v/bin/ninja 2>/dev/null
ln -sf $SP/cmake/data/bin/cmake /tmp/v/bin/ninja /tmp/b/
printf '#!/bin/sh\nfor a; do shift; case "$a" in --target=*) a=--target=x86_64-linux-gnu.2.36;; esac; set -- "$@" "$a"; done\nexec /tmp/v/bin/python -m ziglang cc -fno-sanitize=undefined "$@"\n' > /tmp/b/cc
sed() { :; }; python3 - <<'P'
p=open('/tmp/b/cc').read()
open('/tmp/b/c++','w').write(p.replace('ziglang cc','ziglang c++'))
P
for t in ar ranlib; do printf '#!/bin/sh\nexec /tmp/v/bin/python -m ziglang %s "$@"\n' $t > /tmp/b/$t; done; chmod +x /tmp/b/*
export CC=/tmp/b/cc CXX=/tmp/b/c++ AR=/tmp/b/ar RANLIB=/tmp/b/ranlib CMAKE_GENERATOR=Ninja CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/b/cc
export LD_LIBRARY_PATH=$Z:$L
