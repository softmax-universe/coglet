# temporary, removed before publish
start=$(date +%s)
export LD=$(ls /nix/store/*glibc-2.44*/lib/ld-linux-x86-64.so.2 | head -1)
LIBS=$(dirname $LD):$(dirname $(ls /nix/store/*gcc-16*-lib/lib/libgcc_s.so.1 | head -1)):$(dirname $(ls /nix/store/*-zlib-1*/lib/libz.so.1 | head -1))
uv pip install -q --target /tmp/py ziglang patchelf 2>&1 | tail -2
mkdir -p /tmp/dist /tmp/rs /tmp/bin
for p in rustc rust-std cargo rustfmt clippy; do curl -sSf https://static.rust-lang.org/dist/$p-1.100.0-x86_64-unknown-linux-gnu.tar.gz | tar xz -C /tmp/dist & done; wait
for d in /tmp/dist/*/*/; do cp -a $d. /tmp/rs/ 2>/dev/null; done
PE=$(find /tmp/py -name patchelf -type f | head -1)
for f in /tmp/rs/bin/* /tmp/rs/libexec/*; do $PE --set-interpreter $LD $f 2>/dev/null; done
Z=/tmp/py/ziglang/zig
for n in cc c++; do printf '#!/bin/bash\na=(); for x; do case "$x" in --target=*) ;; *) a+=("$x");; esac; done\nexec %s %s -target x86_64-linux-gnu.2.38 -fno-sanitize=all "${a[@]}"\n' $Z $n > /tmp/bin/$n; done
printf '#!/bin/sh\nexec %s ar "$@"\n' $Z > /tmp/bin/ar
chmod +x /tmp/bin/*
uv pip install -q --target /tmp/py cmake ninja 2>&1 | tail -2
for f in /tmp/py/cmake/data/bin/* /tmp/py/ninja/data/bin/* /tmp/py/bin/ninja; do $PE --set-interpreter $LD $f 2>/dev/null; done
export CMAKE=$(find /tmp/py/cmake/data/bin -name cmake) CMAKE_GENERATOR=Ninja
export PATH=$(dirname $CMAKE):$(dirname $(find /tmp/py -type f -name ninja | head -1)):$PATH
export LD_LIBRARY_PATH=$LIBS:/tmp/rs/lib
export PATH=/tmp/rs/bin:/tmp/bin:$PATH CC=/tmp/bin/cc CXX=/tmp/bin/c++ AR=/tmp/bin/ar CARGO_HOME=/tmp/cargo ZIG_GLOBAL_CACHE_DIR=/tmp/zc CARGO_TARGET_DIR=/tmp/target
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/bin/cc CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
export RUSTFLAGS="-Clink-arg=-Wl,--dynamic-linker=$LD -Clink-arg=-Wl,-rpath,$LIBS"
