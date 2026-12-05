#!/usr/bin/env python3
"""Read-only hosted receipt: unpack a retained v1 gems bundle in quarantine."""
import os
from pathlib import Path
import tempfile

from dependency_bundle import restore_releases

# Historical identity, intentionally independent of today's dependency inputs.
# Never install this old dependency set in the job's real caches or execute it.
NAME = 'conformance-gems-a5b730dea3ef6fa0135fbf72619077f2ae4ac7110e1a765817ca7e3d2b4c1678'


def main():
    with tempfile.TemporaryDirectory(prefix='legacy-mirror-receipt-') as directory:
        target = Path(directory) / 'gems'
        restore_releases(NAME, {'gems': target}, os.environ['GITHUB_REPOSITORY'],
                         release='dependency-mirror-v1', required=True)
        if not any(target.rglob('*.gem')):
            raise RuntimeError('historical bundle did not restore gem files')
        print('Legacy v1 compatibility: verified digest and restored gem files in quarantine', flush=True)


if __name__ == '__main__':
    main()
