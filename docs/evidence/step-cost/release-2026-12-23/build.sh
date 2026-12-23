#!/usr/bin/env bash
# Throwaway: toolchain in /tmp, release build of the unchanged probe at a fixed commit.
set -euo pipefail
OUT="$PWD"
COMMIT=6828418830fcc43157a4990fb729359a7386b176
LD=$(ls -d /nix/store/*-glibc-2.44*/lib/ld-linux-x86-64.so.2 | head -1)
GCCLIB=$(dirname "$(ls /nix/store/*-gcc-*-libgcc/lib/libgcc_s.so.1 | head -1)")
t() { echo "[$SECONDS s] $*"; }
cd /tmp
t fetch
D=https://static.rust-lang.org/dist
H=x86_64-unknown-linux-gnu
mkdir -p rust
P=()
for c in rustc cargo rust-std; do (curl -fsSL "$D/$c-1.100.0-$H.tar.gz" | tar -xz -C rust --strip-components=2) & P[${#P[@]}]=$!; done
curl -fsSL -o mm https://github.com/mamba-org/micromamba-releases/releases/latest/download/micromamba-linux-64 && chmod +x mm
git clone -q https://github.com/softmax-universe/coglet.git coglet & P[${#P[@]}]=$!
uv pip install -q --target /tmp/pe patchelf
$LD --library-path "$(dirname $LD):$GCCLIB" /tmp/pe/bin/patchelf --set-interpreter "$LD" mm
LD_LIBRARY_PATH="$GCCLIB" MAMBA_ROOT_PREFIX=/tmp/mroot ./mm create --cacert-path "$(ls /nix/store/*cacert*/etc/ssl/certs/ca-bundle.crt | head -1)" -q -y -p /tmp/env -c conda-forge gcc_linux-64 gxx_linux-64 cmake make patchelf zlib >mm.log 2>&1 || { tail -30 mm.log; exit 1; }
for p in "${P[@]}"; do wait "$p"; done
git -C coglet checkout -q $COMMIT
t patch
PE="$LD --library-path /tmp/env/lib:$GCCLIB /tmp/env/bin/patchelf"
cp env/bin/patchelf /tmp/patchelf.bin
PE="$LD --library-path /tmp/env/lib:$GCCLIB /tmp/patchelf.bin"
find env rust -type f -perm -u+x | while read -r f; do
  [ "$(head -c4 "$f" | od -An -c | tr -d ' ')" = '177ELF' ] || continue
  i=$($PE --print-interpreter "$f" 2>/dev/null) || continue
  case "$i" in /lib64/*) $PE --set-interpreter "$LD" "$f";; esac
done
export PATH=/tmp/rust/bin:/tmp/env/bin:$PATH
export LD_LIBRARY_PATH="$GCCLIB:/tmp/env/lib"
export CC=/tmp/env/bin/x86_64-conda-linux-gnu-gcc CXX=/tmp/env/bin/x86_64-conda-linux-gnu-g++ AR=/tmp/env/bin/x86_64-conda-linux-gnu-ar
export CARGO_HOME=/tmp/cargo-home CARGO_TARGET_DIR=/tmp/target
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=$CC
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="-C link-arg=-Wl,--dynamic-linker=$LD -C link-arg=-Wl,-rpath,$GCCLIB"
rustc -vV; cargo -V; $CC --version | head -1; cmake --version | head -1
cd coglet
t build
cargo build --release --locked -p coglet-runtime --features native-engine --example step_cost_probe 2>&1 | tail -25
t built
cp /tmp/target/release/examples/step_cost_probe "$OUT/step_cost_probe"
ls -l "$OUT/step_cost_probe"; sha256sum "$OUT/step_cost_probe"
git status --porcelain
