#!/usr/bin/env python3
"""Check XcodeGen before generating/building, using the spec's own minimum."""
import re
import sys
from pathlib import Path


def check(version, spec):
    minimum = re.search(r"^  minimumXcodeGenVersion: (\d+\.\d+\.\d+)\s*$", spec, re.M)
    actual = re.fullmatch(r"(?:Version: )?(\d+\.\d+\.\d+)", version.strip())
    if not minimum or not actual:
        raise ValueError("Cannot determine XcodeGen version/minimum; refusing generation")
    parts = lambda value: tuple(map(int, value.split(".")))
    if parts(actual[1]) < parts(minimum[1]):
        raise ValueError(f"XcodeGen {minimum[1]} or newer required; found {actual[1]}. Upgrade xcodegen.")


if __name__ == "__main__":
    try:
        check(sys.argv[1], Path(sys.argv[2]).read_text())
    except ValueError as error:
        sys.exit(str(error))
