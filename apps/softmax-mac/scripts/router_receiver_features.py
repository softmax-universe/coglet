"""Fail closed on the managed receiver's exact production feature contract."""
import argparse
import subprocess

EXPECTED = 'engine=wamr device=true validator=coglet-runtime-git-validator'


def validate(features):
    if features.strip() != EXPECTED:
        raise ValueError('Managed router receiver feature mismatch')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('helper')
    parser.add_argument('--architecture', choices=('arm64', 'x86_64'))
    args = parser.parse_args()
    command = [args.helper, '--features']
    if args.architecture:
        command = ['/usr/bin/arch', '-' + args.architecture, *command]
    validate(subprocess.check_output(command, text=True, timeout=30))


if __name__ == '__main__':
    main()
