export HOME=/tmp RUSTUP_HOME=/tmp/rh CARGO_HOME=/tmp/ch
G=/nix/store/lm3pknxi0ipypy3lxh1wmm8wvvavdwrn-glibc-2.42-84; Z=/nix/store/lw86vj9kfwgvlivg3p8qg2nibpmhmsl9-zlib-1.3.2; S=/nix/store/604gsr59rj7dzd0nrhp143rpvf7gyiaz-gcc-15.3.0-lib
T=/tmp/rh/toolchains/1.100.0-x86_64-unknown-linux-gnu
ZIGBIN=/tmp/.local/share/uv/tools/ziglang/lib/python3.12/site-packages/ziglang/zig
mkdir -p /tmp/w /tmp/rb
if [ ! -x $T/bin/cargo ]; then (cd /tmp/rb && curl -sSf -o rustup-init https://static.rust-lang.org/rustup/dist/x86_64-unknown-linux-musl/rustup-init && chmod +x rustup-init && ./rustup-init -y --profile minimal --default-toolchain 1.100.0-x86_64-unknown-linux-gnu --no-modify-path >/dev/null 2>&1); fi
if [ ! -x $ZIGBIN ]; then uv tool install ziglang >/dev/null 2>&1; fi
L="$G/lib/ld-linux-x86-64.so.2 --library-path $G/lib:$Z/lib:$S/lib:$T/lib"
for b in cargo rustc rustdoc; do printf '#!/bin/sh\nexec %s %s/bin/%s "$@"\n' "$L" $T $b > /tmp/w/$b; chmod +x /tmp/w/$b; done
cat > /tmp/w/zigwrap <<EOF
#!/bin/bash
mode=\$1; shift
args=()
for a in "\$@"; do case "\$a" in --target=*) ;; *) args+=("\$a");; esac; done
exec $ZIGBIN \$mode -target x86_64-linux-gnu -Wl,--dynamic-linker=$G/lib/ld-linux-x86-64.so.2 -Wl,-rpath,$G/lib:$Z/lib:$S/lib "\${args[@]}"
EOF
chmod +x /tmp/w/zigwrap
printf '#!/bin/sh\nexec /tmp/w/zigwrap cc "$@"\n' > /tmp/w/cc; printf '#!/bin/sh\nexec /tmp/w/zigwrap c++ "$@"\n' > /tmp/w/c++
printf '#!/bin/sh\nexec %s ar "$@"\n' $ZIGBIN > /tmp/w/ar; chmod +x /tmp/w/cc /tmp/w/c++ /tmp/w/ar
export LD_LIBRARY_PATH=$G/lib:$Z/lib:$S/lib:$T/lib
for t in cmake ninja; do [ -x /tmp/.local/bin/$t ] || uv tool install $t >/dev/null 2>&1; done
CM=$(find /tmp/.local/share/uv/tools/cmake -path '*cmake/data/bin/cmake' -type f 2>/dev/null | head -1); NJ=/tmp/.local/share/uv/tools/ninja/bin/ninja
[ -x /tmp/.local/bin/patchelf ] || uv tool install patchelf >/dev/null 2>&1
for f in "$CM" "$NJ"; do /tmp/.local/bin/patchelf --set-interpreter $G/lib/ld-linux-x86-64.so.2 --set-rpath $G/lib:$Z/lib:$S/lib "$f" 2>/dev/null; done
printf '#!/bin/sh\nexec %s "$@"\n' "$CM" > /tmp/w/cmake; printf '#!/bin/sh\nexec %s %s "$@"\n' "$L" "$NJ" > /tmp/w/ninja; chmod +x /tmp/w/cmake /tmp/w/ninja
export PATH=/tmp/w:$PATH
export CMAKE_GENERATOR=Ninja
export CC=/tmp/w/cc CXX=/tmp/w/c++ AR=/tmp/w/ar
export RUSTC=/tmp/w/rustc RUSTDOC=/tmp/w/rustdoc
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/w/cc
export CARGO_HOME=/tmp/ch CARGO_TARGET_DIR=/tmp/tgt
