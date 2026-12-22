# Browser extension fixtures

The Chrome extension lives in
[chromelet](https://github.com/softmax-universe/chromelet), under `extension/`.
The Mac app's tests use these copies of its files:

- `manifest-key.json` holds `key` from `extension/manifest.json`. It determines the
  extension ID pinned in `BrowserTrust.swift`.
- `unicode-snapshots.json` is `extension/tests/fixtures/unicode-snapshots.json`,
  unchanged.

If either one changes in chromelet, update the copy here too.
