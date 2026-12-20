#!/usr/bin/env python3
"""Fail-closed installed browser helper feature contract (build and release)."""
import argparse
import json
import subprocess

EXPECTED = {
    'browser_installed_host': True,
    'native_engine': 'wamr',
    'browser_provider_native': True,
    'control_fd': 5,
    'surface_fd': 6,
    'administrator_fd': 7,
    'max_lifetime_ms': 30000,
}


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('Duplicate browser host feature: ' + key)
        result[key] = value
    return result


def validate_features(output):
    """Require exact fields, types and values; bool is not an integer here."""
    values = json.loads(output, object_pairs_hook=_unique_object)
    if (not isinstance(values, dict) or values.keys() != EXPECTED.keys()
        or any(type(values[key]) is not type(value) or values[key] != value
               for key, value in EXPECTED.items())):
        raise ValueError('Installed browser host feature contract mismatch')
    return values


def verify_binary(binary, architecture=None):
    # Thin build outputs execute their own slice (Rosetta required for x86_64
    # on arm64). Force each universal slice during release readback as well.
    command = [str(binary), '--features']
    if architecture is not None:
        if architecture not in ('arm64', 'x86_64'):
            raise ValueError('Unsupported browser host architecture')
        command = ['/usr/bin/arch', '-' + architecture, *command]
    result = subprocess.run(command, capture_output=True, text=True, check=True,
                            timeout=10, stdin=subprocess.DEVNULL)
    return validate_features(result.stdout)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary')
    parser.add_argument('--architecture', choices=('arm64', 'x86_64'))
    args = parser.parse_args()
    verify_binary(args.binary, args.architecture)
