"""Canonical publisher identity: derive Chrome's ID from the MV3 manifest key.

The extension lives in softmax-universe/chromelet; its key is copied into
Tests/BrowserExtensionFixtures/manifest-key.json.

This is source/policy coverage; native handshake tests and signed Mac acceptance
remain separate gates. No store publication or unpacked installation is performed.
"""
import base64
import hashlib
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[4]
EXTENSION_ID = "cknfnngnbjjibipdknkkbgiknfnjjkep"
PUBLIC_KEY_SHA256 = "2ad5dd6d199818f3adaa168ad5d99a4fa3376766c9cfeef8252fa1fbe6c8201f"


def extension_id(key):
    der = base64.b64decode(key, validate=True)
    return "".join(chr(ord("a") + int(n, 16)) for n in hashlib.sha256(der).hexdigest()[:32])


class BrowserReleaseIdentityTests(unittest.TestCase):
    def test_canonical_publisher_key_derives_exact_release_pin(self):
        manifest = json.loads((ROOT / "apps/softmax-mac/Tests/BrowserExtensionFixtures/manifest-key.json").read_text())
        key = manifest["key"]
        der = base64.b64decode(key, validate=True)
        self.assertEqual(hashlib.sha256(der).hexdigest(), PUBLIC_KEY_SHA256)
        self.assertEqual(extension_id(key), EXTENSION_ID)
        source = (ROOT / "apps/softmax-mac/BrowserHost/Sources/SoftmaxBrowserKit/BrowserTrust.swift").read_text()
        chrome = re.search(r'BrowserTrustEntry\(kind: \.chrome,.*?\)', source, re.S).group()
        self.assertIn('bundleID: "com.google.Chrome"', chrome)
        self.assertIn('teamID: "EQHXZ8M8AV"', chrome)
        self.assertIn(f'extensionID: "{extension_id(key)}"', chrome)
        for vendor in ["arc", "brave", "edge", "vivaldi"]:
            entry = re.search(rf'BrowserTrustEntry\(kind: \.{vendor},.*?\)', source, re.S).group()
            self.assertIn("teamID: nil, extensionID: nil", entry)

    def test_different_key_cannot_derive_pinned_identity(self):
        key = json.loads((ROOT / "apps/softmax-mac/Tests/BrowserExtensionFixtures/manifest-key.json").read_text())["key"]
        mutated = bytearray(base64.b64decode(key, validate=True))
        mutated[-10] ^= 1
        self.assertNotEqual(extension_id(base64.b64encode(mutated)), EXTENSION_ID)


if __name__ == "__main__":
    unittest.main()
