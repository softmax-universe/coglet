#!/usr/bin/env python3
"""CLI adapter for the shared fail-closed CI input policy."""
import sys
from ci_inputs import *  # noqa: F403

if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
