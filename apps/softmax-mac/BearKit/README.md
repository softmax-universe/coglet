# BearKit

A standalone Metal bear renderer, the `BearKit` library of the app package
(`../Package.swift`, macOS 14). It includes
ten models (Biscuit, Mochi, Purl, Pebble, Pop, Nimbus, Bramble, Cocoa, Fig and Luna),
shared props, 97 behaviors and eight independent color schemes. Model numbers
1–10 identify geometry, not schemes: every model supports all eight palettes.
It is not connected to the Softmax picker or app face yet.

Use `BearKitResources.folder` with `BearAssets(folder:)`, then create a
`BearController(assets:bear:scheme:)` and show `BearView(controller)`.
The controller supports state changes, one-shot behaviors, gaze and voice level;
Reduce Motion shows a still pose. Asset loading throws on invalid containers.

`behaviors.json` holds channels, aliases, bear-specific signatures, behaviors and
prop animation definitions. `schemes.json` maps color roles independently of bears.
The binary `.bear` files contain a BEA1 header, JSON and raw-deflated mesh data.

On a Mac: `swift test --package-path apps/softmax-mac --filter BearKitTests`.
The same `BearKitTests` run in the existing Mac core suite.
Tests load resources without Metal; live rendering still needs a Mac/GPU check.
