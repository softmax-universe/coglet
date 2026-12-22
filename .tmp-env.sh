set -e; export HOME=/tmp/h; mkdir -p $HOME /tmp/rust /tmp/bin /tmp/tmp; export TMPDIR=/tmp/tmp; D=https://static.rust-lang.org/dist; T=x86_64-unknown-linux-gnu
for c in rustc cargo clippy rustfmt rust-std; do curl -sSf $D/$c-1.100.0-$T.tar.gz | tar xz -C /tmp/rust --strip-components=2 & done
uv venv -q /tmp/v && VIRTUAL_ENV=/tmp/v uv pip install -q ziglang cmake ninja patchelf jsonschema referencing; wait
LD=$(ls /nix/store/*glibc-2.44*/lib/ld-linux-x86-64.so.2|head -1); GL=$(dirname $LD); Zl=$(dirname $(ls /nix/store/*zlib*/lib/libz.so.1|head -1)); export LD_LIBRARY_PATH=$Zl; RP=$GL:$(ls -d /nix/store/*gcc*libgcc/lib|head -1):$(ls -d /nix/store/*gcc-*-lib/lib|head -1):$Zl:/tmp/rust/lib:/lib
SP=/tmp/v/lib/python3.12/site-packages; NJ=$(find /tmp/v -name ninja -type f -size +50k | head -1)
for f in /tmp/rust/bin/* /tmp/rust/libexec/* $SP/cmake/data/bin/cmake $NJ; do [ -f $f ] && /tmp/v/bin/patchelf --set-interpreter $LD --set-rpath $RP:'$ORIGIN/../lib' $f 2>/dev/null || true; done
Z=$SP/ziglang/zig
for t in cc c++; do cat > /tmp/bin/$t <<EOF
#!/bin/bash
a=(); for x in "\$@"; do case "\$x" in --target=*|-lgcc_s) ;; *) a+=("\$x");; esac; done
case " \${a[*]} " in *' -c '*) exec $Z $t -target x86_64-linux-gnu.2.36 -fno-sanitize=undefined "\${a[@]}";; esac
exec $Z $t -target x86_64-linux-gnu.2.36 -fno-sanitize=undefined "\${a[@]}" -lunwind -Wl,--dynamic-linker=$LD -Wl,-rpath,$RP
EOF
done
printf '#!/bin/bash\nexec %s ar "$@"\n' $Z > /tmp/bin/ar; printf '#!/bin/bash\nexec %s ranlib "$@"\n' $Z > /tmp/bin/ranlib; ln -s $NJ /tmp/bin/ninja; chmod +x /tmp/bin/cc /tmp/bin/c++ /tmp/bin/ar /tmp/bin/ranlib
export PATH=/tmp/bin:/tmp/rust/bin:$SP/cmake/data/bin:$PATH CC=/tmp/bin/cc CXX=/tmp/bin/c++ AR=/tmp/bin/ar RANLIB=/tmp/bin/ranlib CMAKE_GENERATOR=Ninja CARGO_TARGET_DIR=/tmp/t CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/tmp/bin/cc CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_OPT_LEVEL=0 CARGO_PROFILE_TEST_OPT_LEVEL=0
set +e
