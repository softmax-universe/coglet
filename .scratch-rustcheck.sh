#!/bin/bash
# scratch (not committed): bootstrap rust in a non-FHS sandbox and test usage.rs standalone
OLDPATH=$PATH
export HOME=/tmp/h CARGO_HOME=/tmp/h/.cargo RUSTUP_HOME=/tmp/h/.rustup
G=/nix/store/lm3pknxi0ipypy3lxh1wmm8wvvavdwrn-glibc-2.42-84; LD=$G/lib/ld-linux-x86-64.so.2
Z=/nix/store/lw86vj9kfwgvlivg3p8qg2nibpmhmsl9-zlib-1.3.2/lib
GC=/nix/store/604gsr59rj7dzd0nrhp143rpvf7gyiaz-gcc-15.3.0-lib/lib
GCC2=/nix/store/wkiqjb44n5k0fwhmc523dvflspd47q3b-gcc-15.3.0-libgcc/lib
T=$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu
LP=$G/lib:$Z:$GC
SRC=$PWD
mkdir -p /tmp/rb /tmp/bin /tmp/chk/src
if [ ! -x $T/bin/rustc ]; then
  curl -sSf https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-gnu/rustup-init -o /tmp/rb/rustup-init
  chmod +x /tmp/rb/rustup-init
  $LD /tmp/rb/rustup-init -y --profile minimal --default-toolchain 1.100.0-x86_64-unknown-linux-gnu --no-modify-path >/dev/null 2>&1
fi
LLD=$T/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld
export CC_LD=$LD CC_LP=$LP CC_LLD=$LLD CC_LIBS="-L$G/lib -L$Z -L$GC -L$GCC2" CC_PRE="$G/lib/Scrt1.o $G/lib/crti.o" CC_POST="$G/lib/crtn.o"
cp $SRC/.scratch-cc.sh /tmp/bin/cc
printf '#!/bin/sh\nexec %s --library-path %s %s/bin/rustc "$@"\n' $LD $LP $T > /tmp/bin/rustc
printf '#!/bin/sh\nexec %s --library-path %s %s/bin/cargo "$@"\n' $LD $LP $T > /tmp/bin/cargo
chmod +x /tmp/bin/cc /tmp/bin/rustc /tmp/bin/cargo
printf '[package]\nname="chk"\nversion="0.0.0"\nedition="2024"\n[dependencies]\nserde_json="1"\nlibc="0.2"\n' > /tmp/chk/Cargo.toml
cp $SRC/crates/coglet-hub/src/kernel/turn/usage.rs /tmp/chk/src/lib.rs
cd /tmp/chk
export RUSTC=/tmp/bin/rustc PATH=/tmp/bin:$OLDPATH CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/bin/cc
timeout 250 /tmp/bin/cargo test --lib > /tmp/chk/out.txt 2>&1
grep -vE '^\s+(Compiling|Downloaded|Downloading|Locking|Adding|Updating)' /tmp/chk/out.txt | cut -c1-300 | tail -30
