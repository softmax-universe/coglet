#!/usr/bin/env python3
"""NUL-delimited CLI adapter for the shared Mac input policies."""
import sys
from ci_inputs import *  # noqa: F403

if __name__ == "__main__":
    paths = sys.stdin.buffer.read().decode("utf-8", errors="surrogateescape").split("\0")
    args = sys.argv[1:]
    selectors = {"--xcframework": needs_xcframework, "--ui-app": needs_ui_app}
    if args and (len(args) != 1 or args[0] not in selectors):
        sys.stderr.write(f"Usage: {sys.argv[0]} [--xcframework | --ui-app]\n")
        raise SystemExit(2)
    selector = selectors[args[0]] if args else needs_mac
    print(str(selector(paths)).lower())
