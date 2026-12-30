#!/usr/bin/env python3
"""NUL-delimited (or BASE_SHA/HEAD_SHA Compare-API) CLI adapter for Mac input policies."""
import os
from pathlib import Path
import sys
from ci_inputs import *  # noqa: F403

if __name__ == "__main__":
    args = sys.argv[1:]
    if args == ["--main-selection"]:
        from softmax_mac_main import main_selection
        for key, value in main_selection(Path.cwd(), os.environ).items():
            print(f"{key}={str(value).lower()}")
        raise SystemExit()
    if args == ["--deep-main"]:
        paths = changed_paths_from_git(
            Path.cwd(), os.environ.get("BASE_SHA", ""), os.environ["GITHUB_SHA"], three_dot=False,
        )
        print(str(needs_deep_mac(paths)).lower())
        raise SystemExit()
    use_diff = False
    if "--from-env" in args:
        use_diff = True
        args = [a for a in args if a != "--from-env"]
    selectors = {"--xcframework": needs_xcframework, "--ui-app": needs_ui_app}
    if args and (len(args) != 1 or args[0] not in selectors):
        sys.stderr.write(f"Usage: {sys.argv[0]} --deep-main | [--from-env] [--xcframework | --ui-app]\n")
        raise SystemExit(2)
    selector = selectors[args[0]] if args else needs_mac
    if use_diff:
        paths = changed_paths(
            Path.cwd(),
            os.environ.get("BASE_SHA", ""),
            os.environ.get("HEAD_SHA", ""),
            three_dot=True,
        )
        print("true" if paths is None else str(selector(paths)).lower())
    else:
        paths = sys.stdin.buffer.read().decode("utf-8", errors="surrogateescape").split("\0")
        print(str(selector(paths)).lower())
