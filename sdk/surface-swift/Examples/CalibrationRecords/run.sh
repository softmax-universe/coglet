#!/bin/sh
# Run from any directory; no manifest changes or third-party dependencies.
set -eu
package=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
swift build --build-system native --package-path "$package" --target CogletSurface >&2
bin=$(swift build --build-system native --package-path "$package" --show-bin-path)
# Link the existing SwiftPM target objects without adding another package target.
work=$(mktemp -d "${TMPDIR:-/tmp}/calibration-example.XXXXXX")
trap 'rm -rf "$work"' EXIT HUP INT TERM
swiftc -I "$bin/Modules" "$package/Examples/CalibrationRecords/Sources/CalibrationRecordsExample/main.swift" \
    "$bin"/CogletSurface.build/*.o "$bin"/CogletTypes.build/*.o -o "$work/example"
"$work/example"
