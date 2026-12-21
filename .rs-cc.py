#!/usr/bin/env python3
# scratch cc shim: translate rustc's gcc-style link line into rust-lld -flavor gnu (dynamic glibc).
import glob, subprocess, sys

G = glob.glob('/nix/store/*-glibc-2.42-84')[0]
GCCL = glob.glob('/nix/store/*-gcc-15.3.0-lib')[0]
Z = glob.glob('/nix/store/*-zlib-1.3.2')[0]
LIBP = f"{G}/lib:{GCCL}/lib:{Z}/lib"
LD = f"{G}/lib/ld-linux-x86-64.so.2"
LLD = '/tmp/rs/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld'

args = sys.argv[1:]
out = []
i = 0
skip = {'-m64', '-pie', '-no-pie', '-static', '-static-pie', '-nodefaultlibs', '-nostartfiles', '-fuse-ld=lld'}
while i < len(args):
    a = args[i]
    if a in skip or a.startswith('-B'):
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
    if a in ('-lgcc_eh', '-lgcc'):
        out.append('-lgcc_s')
        i += 1
        continue
    if a in ('-lutil', '-lrt'):
        i += 1
        continue
    out.append(a)
    i += 1

import os
os.makedirs('/tmp/rsstub', exist_ok=True)
for n in ('libgcc.a', 'libgcc_eh.a', 'libutil.a', 'librt.a'):
    p = '/tmp/rsstub/' + n
    if not os.path.exists(p):
        open(p, 'wb').write(b'!<arch>\n')

shared = '-shared' in out
if shared:
    out = [x for x in out if x != '-shared']
    pre = ['-shared']
    startfiles = []
    endfiles = []
else:
    pre = []
    startfiles = [f'{G}/lib/Scrt1.o', f'{G}/lib/crti.o']
    endfiles = [f'{G}/lib/crtn.o']

cmd = [LD, '--library-path', LIBP, LLD, '-flavor', 'gnu',
       '-dynamic-linker', LD,
       f'-L{G}/lib', f'-L{GCCL}/lib', '-L/tmp/rsstub',
       f'{G}/lib/Scrt1.o', f'{G}/lib/crti.o'] + out + ['-lc', f'{G}/lib/crtn.o']
sys.exit(subprocess.run(cmd).returncode)
