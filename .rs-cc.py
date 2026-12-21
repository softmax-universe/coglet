#!/usr/bin/env python3
# scratch cc shim: translate rustc's gcc-style link line into rust-lld -flavor gnu.
import glob, os, subprocess, sys

G = glob.glob('/nix/store/*-glibc-2.42-84')[0]
GCCL = glob.glob('/nix/store/*-gcc-15.3.0-lib')[0]
LIBP = f"{G}/lib:{GCCL}/lib"
LD = f"{G}/lib/ld-linux-x86-64.so.2"
LLD = '/tmp/rs/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld'

args = sys.argv[1:]
out = []
i = 0
while i < len(args):
    a = args[i]
    if a == '-m64' or a == '-pie' or a == '-no-pie' or a.startswith('-fuse-ld') or a.startswith('-Wl,--as-needed') or a == '-nodefaultlibs' or a == '-static-pie':
        i += 1
        continue
    if a == '-o':
        out += ['-o', args[i + 1]]
        i += 2
        continue
    if a.startswith('-Wl,'):
        out += [x for x in a[4:].split(',') if x]
        i += 1
        continue
    if a == '-nostartfiles':
        i += 1
        continue
    if a == '-lgcc_s':
        out += [f'-L{GCCL}/lib', '-lgcc_s']
        i += 1
        continue
    out.append(a)
    i += 1

cmd = [LD, '--library-path', LIBP, LLD, '-flavor', 'gnu',
       '-dynamic-linker', LD,
       f'-L{G}/lib', f'-L{GCCL}/lib',
       f'{G}/lib/Scrt1.o', f'{G}/lib/crti.o'] + out + ['-lc', f'{G}/lib/crtn.o']
r = subprocess.run(cmd)
sys.exit(r.returncode)
