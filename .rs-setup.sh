#!/bin/bash
# scratch: install rust 1.100.0 gnu toolchain + wasm32-wasip1 std under /tmp/rs and wrap with nix glibc loader
set -e
G=$(ls -d /nix/store/*-glibc-2.42-84 | head -1)
GCCL=$(ls -d /nix/store/*-gcc-15.3.0-lib | head -1)
Z=$(ls -d /nix/store/*-zlib-1.3.2 | head -1)
export LIBP=$G/lib:$GCCL/lib:$Z/lib
LD=$G/lib/ld-linux-x86-64.so.2
cd /tmp
curl -sSf -m 250 https://static.rust-lang.org/dist/rust-1.100.0-x86_64-unknown-linux-gnu.tar.gz | tar xz
curl -sSf -m 100 https://static.rust-lang.org/dist/rust-std-1.100.0-wasm32-wasip1.tar.gz | tar xz
R=/tmp/rust-1.100.0-x86_64-unknown-linux-gnu
mkdir -p /tmp/rs
for c in rustc cargo rust-std-x86_64-unknown-linux-gnu; do cp -a $R/$c/. /tmp/rs/; done
cp -a /tmp/rust-std-1.100.0-wasm32-wasip1/rust-std-wasm32-wasip1/. /tmp/rs/
rm -rf $R /tmp/rust-std-1.100.0-wasm32-wasip1
# wrappers
mkdir -p /tmp/rsbin
LB=/tmp/rs/lib/rustlib/x86_64-unknown-linux-gnu/bin
for b in rust-lld wasm-component-ld; do
  printf '#!/bin/bash\nexec %s --library-path "%s" %s/%s "$@"\n' "$LD" "$LIBP" "$LB" "$b" > /tmp/rsbin/$b
  chmod +x /tmp/rsbin/$b
done
printf '#!/bin/bash\nexec %s --library-path "%s" %s/rust-lld -flavor wasm "$@"\n' "$LD" "$LIBP" "$LB" > /tmp/rsbin/wasm-ld
chmod +x /tmp/rsbin/wasm-ld
for b in rustc cargo rustdoc; do
  mv /tmp/rs/bin/$b /tmp/rs/bin/$b.real
  printf '#!/bin/bash\nexport LD_LIBRARY_PATH="%s"\nexec %s --library-path "%s" /tmp/rs/bin/%s.real "$@"\n' "$LIBP" "$LD" "$LIBP" "$b" > /tmp/rsbin/$b
  chmod +x /tmp/rsbin/$b
done
