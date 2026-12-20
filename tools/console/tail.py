"""User-triggered, bounded ADR-0047 inspection through the production CLI.

Never poll this endpoint: every observation has a permanent operator receipt.
"""
import os
from pathlib import Path
import re
import secrets
import stat
import subprocess
import tempfile
from schema import strict


class Tail:
    def __init__(self, executable, socket):
        if not Path(executable).is_absolute():
            raise ValueError('CLI executable must be an absolute path')
        self.executable = Path(executable).resolve(strict=True)
        mode = self.executable.stat().st_mode
        if not stat.S_ISREG(mode) or not os.access(self.executable, os.X_OK):
            raise ValueError('CLI executable must be an executable regular file')
        self.socket = Path(socket).absolute()

    def read(self, target, device, offset):
        if not isinstance(offset, str) or not re.fullmatch(r'0|[1-9][0-9]{0,19}',offset) or int(offset)>2**64-1:
            raise ValueError('Invalid unsigned cursor')
        operation_id = secrets.token_hex(16)
        args = [str(self.executable),'attach','tail','--operator-socket',str(self.socket),'--operation-id',operation_id,
                '--device',device,'--target',target,'--from-offset',offset,'--timeout-ms','1000']
        # Only a startup-selected trusted CLI; no shell or browser executable,
        # endpoint, actor/ticket, method or filesystem path selectors.
        with tempfile.TemporaryFile() as output:
            result = subprocess.run(args, stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.DEVNULL, timeout=5, check=False)
            output.seek(0); raw=output.read(1048577)
        if len(raw)>1048576:
            raise ValueError('CLI response exceeds bound')
        response = strict(raw)
        if result.returncode or response.get('version')!='local-2' or response.get('operation_id')!=operation_id or response.get('op')!='manage.tail_log' or response.get('receipt',{}).get('state')!='applied':
            raise ValueError('Log tail not disclosed by operator service')
        value=response.get('result',{})
        data,end=value.get('hex'),value.get('next_offset')
        if not isinstance(data,str) or not re.fullmatch(r'(?:[0-9a-f]{2}){0,65536}',data) or type(end) is not int or not 0<=end<=2**64-1 or end-int(offset)!=len(data)//2:
            raise ValueError('Invalid disclosed tail bytes/cursor')
        return {'hex':data,'next_offset':str(end),'from_offset':offset}
