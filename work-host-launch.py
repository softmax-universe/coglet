#!/usr/bin/python3
"""Load the existing local subscription-pool credential in memory only."""
import os
import stat
from pathlib import Path

credential = Path(os.environ['CREDENTIALS_DIRECTORY']) / 'pool-token'
fd = os.open(credential, os.O_RDONLY | os.O_NOFOLLOW)
with os.fdopen(fd, 'r', encoding='ascii') as stream:
    info = os.fstat(stream.fileno())
    # systemd credentials use root-owned 0440 on a private read-only mount.
    if (not stat.S_ISREG(info.st_mode) or info.st_mode & 0o137
            or info.st_uid not in (0, os.geteuid())
            or info.st_gid not in (0, os.getegid())):
        raise SystemExit('Work pool credential refused')
    token = stream.read(16385).strip()
if not token or len(token) > 16384 or any(ord(c) < 33 or ord(c) > 126 for c in token):
    raise SystemExit('Work pool credential refused')
os.environ['COGLET_WORK_POOL_TOKEN'] = token
binary = '/opt/coglet/releases/t_0a8157e13076440d-d046e2b9/work-installed-host'
os.execv(binary, [binary, '--router-service', '/etc/cogletd/router.json'])
