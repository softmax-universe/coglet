"""Provision the pinned Ubuntu 24.04 ARMv7 CI runner, not developer hosts.

Use private signed sources, never the runner's slow mirror-list indirection.
Download retries are bounded separately from dpkg: do not kill a half-install
merely to try another mirror. All package/signature failures remain fatal.
"""
import subprocess
import tempfile
from pathlib import Path

PACKAGES = (
    'cmake', 'gcc-arm-linux-gnueabihf', 'g++-arm-linux-gnueabihf',
    'libc6-dev-armhf-cross', 'qemu-user', 'wabt', 'time',
)
MIRRORS = ('https://azure.archive.ubuntu.com/ubuntu',
           'https://archive.ubuntu.com/ubuntu')


def install():
    # Workflow pins noble amd64. Keep the runner's global APT files untouched;
    # both mirrors serve Ubuntu-signed indices checked with its existing keyring.
    with tempfile.TemporaryDirectory(prefix='coglet-armv7-apt-') as directory:
        source = Path(directory) / 'sources.list'
        options = [
            '-o', f'Dir::Etc::sourcelist={source}',
            '-o', 'Dir::Etc::sourceparts=-',
            '-o', 'Acquire::Retries=1',
            '-o', 'Acquire::http::Timeout=10',
            '-o', 'Acquire::https::Timeout=10',
            '-o', 'APT::Update::Error-Mode=any',
        ]
        for mirror in MIRRORS:
            source.write_text(''.join(
                f'deb [signed-by=/usr/share/keyrings/ubuntu-archive-keyring.gpg] '
                f'{mirror} {suite} main restricted universe multiverse\n'
                for suite in ('noble', 'noble-updates', 'noble-security')
            ))
            print(f'ARMv7 dependencies: trying {mirror}', flush=True)
            # timeout catches trickling transfers that never hit APT's idle timeout.
            update = subprocess.run(['timeout', '--kill-after=5s', '45s',
                                     'apt-get', *options, 'update'])
            if update.returncode:
                continue
            download = subprocess.run(['timeout', '--kill-after=5s', '180s',
                                       'apt-get', *options, 'install', '-y',
                                       '--download-only', *PACKAGES])
            if download.returncode:
                continue
            # No network or mirror fallback during dpkg. Preserve install failure.
            subprocess.run(['apt-get', *options, 'install', '-y', '--no-download',
                            *PACKAGES], check=True)
            return
        raise SystemExit('ARMv7 dependencies: both signed mirrors failed')


if __name__ == '__main__':
    install()
