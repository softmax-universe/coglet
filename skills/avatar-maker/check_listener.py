"""Run an external listener's real-Maker test against this production adapter.

The external source stays outside this repository. Only its disposable fixture
launcher is replaced, never listener code or assertions. No installed host runs.
"""
import argparse
import os
import shutil
import subprocess
import tempfile
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--checkout', required=True, type=Path)
    parser.add_argument('--fixture', required=True, help='relative Python launcher accepting socket, store')
    parser.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args()
    source = Path(__file__).resolve().parent
    fixture = Path(args.fixture)
    if fixture.is_absolute() or '..' in fixture.parts:
        parser.error('fixture must be inside the disposable checkout')
    command = args.command
    if command[:1] == ['--']:
        command = command[1:]
    if not command:
        parser.error('test command required after --')
    with tempfile.TemporaryDirectory(prefix='maker-listener-') as temp:
        checkout = Path(temp) / 'listener'
        shutil.copytree(args.checkout, checkout,
                        ignore=shutil.ignore_patterns('.git', 'target', '__pycache__'))
        launcher = checkout / fixture
        if not launcher.is_file() or launcher.is_symlink():
            parser.error('fixture must be an existing regular file')
        launcher.write_text('''import os
import sys
os.execv(sys.executable, [sys.executable, '-B', os.environ['MAKER_SOCKET_ADAPTER'],
                        '--socket', sys.argv[1], '--store', sys.argv[2]])
''')
        environment = dict(os.environ, MAKER_SOCKET_ADAPTER=str(source / 'socket_adapter.py'),
                           PYTHONDONTWRITEBYTECODE='1')
        # Reuse only build artifacts, not source or test results, when provided.
        result = subprocess.run(command, cwd=checkout, env=environment, check=False)
        raise SystemExit(result.returncode)


if __name__ == '__main__':
    main()
