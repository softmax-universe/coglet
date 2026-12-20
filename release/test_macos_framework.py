"""Distribution checks over synthetic archives, not native build or product execution proof."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import plistlib
import struct
import tempfile
import unittest
import zipfile

SPEC = importlib.util.spec_from_file_location("macos_framework", Path(__file__).with_name("macos_framework.py"))
assert SPEC is not None and SPEC.loader is not None
TAG = "macos-runtime-v0.0.0-rc1"
ARM64, X86_64 = 0x0100000C, 0x01000007
ROOT = "CogletRuntime.xcframework/"
LIB = ROOT + "macos-arm64_x86_64/libCogletRuntime.a"


def fat(*cputypes, magic=b"\xca\xfe\xba\xbe", body=b"fixture only"):
    width = 20 if magic == b"\xca\xfe\xba\xbe" else 32
    out = magic + struct.pack(">I", len(cputypes))
    for cpu in cputypes:
        out += struct.pack(">I", cpu) + b"\0" * (width - 4)
    return out + body


def sha(data):
    return hashlib.sha256(data).hexdigest()


class DistributionTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.framework = self.root / "CogletRuntime.xcframework"
        self.framework.mkdir()
        self.entry = {"LibraryIdentifier": "macos-arm64_x86_64", "LibraryPath": "libCogletRuntime.a", "HeadersPath": "Headers", "SupportedArchitectures": ["arm64", "x86_64"], "SupportedPlatform": "macos"}
        folder = self.framework / "macos-arm64_x86_64"
        (folder / "Headers").mkdir(parents=True)
        self.lib = folder / "libCogletRuntime.a"
        self.lib.write_bytes(fat(ARM64, X86_64))
        (folder / "Headers/coglet_runtime.h").write_text("fixture header")
        (folder / "Headers/module.modulemap").write_text("fixture module")
        self.save_plist()

    def save_plist(self, entries=None):
        entries = [self.entry] if entries is None else entries
        (self.framework / "Info.plist").write_bytes(plistlib.dumps({"AvailableLibraries": entries, "XCFrameworkFormatVersion": "1.0"}))

    def module(self):
        module = importlib.util.module_from_spec(SPEC)
        SPEC.loader.exec_module(module)
        return module

    def seal(self, tag=TAG, name="out"):
        return self.module().seal(self.framework, self.root / name, tag, "a" * 40, "fixture rust", "fixture Xcode")

    def refuse_seal(self, label):
        with self.assertRaises(ValueError, msg=label):
            self.seal(name=label.replace(" ", "-"))

    def reseal(self, directory, mutate_members=None, mutate_manifest=None, extra=(), drop=(), rename=None):
        """Rewrite ZIP, manifest and SHA256SUMS consistently so only verify's own checks can object."""
        manifest_path = directory / "macos-runtime.json"
        manifest = json.loads(manifest_path.read_text())
        archive = directory / manifest["archive"]["name"]
        with zipfile.ZipFile(archive) as z:
            members = [(i, z.read(i)) for i in z.infolist() if not i.filename.endswith(tuple(drop))]
        if rename:
            archive = archive.rename(directory / rename)
            manifest["archive"]["name"] = rename
        with zipfile.ZipFile(archive, "w") as z:
            for item, data in members:
                z.writestr(item, mutate_members(item, data) if mutate_members else data)
            for item, data in extra:
                z.writestr(item, data)
        manifest["archive"].update(size=archive.stat().st_size, sha256=sha(archive.read_bytes()))
        if mutate_manifest:
            mutate_manifest(manifest)
        manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
        (directory / "SHA256SUMS").write_text(f"{sha(archive.read_bytes())}  {archive.name}\n{sha(manifest_path.read_bytes())}  macos-runtime.json\n")

    def test_sealed_inventory_and_zip_are_bound(self):
        manifest = self.seal()
        data = json.loads(manifest.read_text())
        self.assertEqual(data["source_sha"], "a" * 40)
        self.assertEqual(data["platforms"], ["arm64", "x86_64"])
        self.assertEqual(data["minimum_macos"], "14.0")
        self.assertIn("declared", data["minimum_macos_basis"])
        self.assertEqual(data["archive"]["name"], f"CogletRuntime-{TAG}.macos.xcframework.zip")
        self.module().verify(manifest.parent)
        archive = manifest.parent / data["archive"]["name"]
        with zipfile.ZipFile(archive) as z:
            self.assertEqual(len(z.namelist()), 4)
        archive.write_bytes(archive.read_bytes() + b"corruption")
        with self.assertRaises(ValueError):
            self.module().verify(manifest.parent)

    def test_tampered_manifest_and_sums_are_refused(self):
        manifest = self.seal()
        original = manifest.read_text()
        manifest.write_text(original.replace("a" * 40, "b" * 40))
        with self.assertRaises(ValueError):
            self.module().verify(manifest.parent)
        manifest.write_text(original)
        (manifest.parent / "SHA256SUMS").write_text("0" * 64 + "  x\n")
        with self.assertRaises(ValueError):
            self.module().verify(manifest.parent)

    def test_consistently_rewritten_archives_are_refused_by_verify(self):
        poisoned = fat(ARM64, X86_64, body=b"_coglet_surface_test_hold")

        def swap_lib(item, data):
            return poisoned if item.filename == LIB else data

        def relist_lib(manifest):
            for entry in manifest["files"]:
                if entry["name"] == LIB:
                    entry.update(size=len(poisoned), sha256=sha(poisoned))

        def add(name, data):
            return lambda m: m["files"].append({"name": name, "size": len(data), "sha256": sha(data)})

        cases = {
            "traversal": dict(extra=[(ROOT + "../escape", b"x")], mutate_manifest=add(ROOT + "../escape", b"x")),
            "outside-prefix": dict(extra=[("other/file", b"x")], mutate_manifest=add("other/file", b"x")),
            "unlisted-member": dict(extra=[(ROOT + "unlisted", b"x")]),
            "member-content": dict(mutate_members=lambda i, d: b"tampered" if i.filename.endswith("coglet_runtime.h") else d),
            "equal-size-flip": dict(mutate_members=lambda i, d: bytes([d[0] ^ 1]) + d[1:] if i.filename.endswith("module.modulemap") else d),
            "forbidden-symbol": dict(mutate_members=swap_lib, mutate_manifest=relist_lib),
            "platforms": dict(mutate_manifest=lambda m: m.update(platforms=["arm64"])),
            "minimum": dict(mutate_manifest=lambda m: m.update(minimum_macos="15.0")),
            "missing-member": dict(drop=("module.modulemap",)),
            "archive-name": dict(rename="other.zip"),
            "archive-digest-stale": dict(mutate_manifest=lambda m: m["archive"].update(sha256="0" * 64)),
            "uppercase-sha": dict(mutate_manifest=lambda m: m.update(source_sha="A" * 40)),
            "consistent-bad-tag": dict(rename="CogletRuntime-v0.0.0-rc1.macos.xcframework.zip", mutate_manifest=lambda m: m.update(tag="v0.0.0-rc1")),
            "duplicate-file": dict(mutate_manifest=lambda m: m["files"].append(dict(m["files"][0]))),
        }
        for label, options in cases.items():
            with self.subTest(label):
                out = self.seal(name=label).parent
                self.module().verify(out)
                self.reseal(out, **options)
                with self.assertRaises((ValueError, KeyError, FileNotFoundError)):
                    self.module().verify(out)

    def test_symlink_zip_entry_is_refused_by_verify(self):
        out = self.seal().parent

        def link(item, data):
            if item.filename.endswith("module.modulemap"):
                item.external_attr = 0o120777 << 16
            return data

        self.reseal(out, mutate_members=link)
        with self.assertRaises(ValueError):
            self.module().verify(out)

    def test_seal_runs_verify(self):
        calls = []
        module = self.module()
        original = module.verify
        module.verify = lambda out: calls.append(out) or original(out)
        module.seal(self.framework, self.root / "checked", TAG, "a" * 40, "r", "x")
        self.assertEqual(calls, [self.root / "checked"])

    def test_wrong_slice_metadata_is_refused(self):
        for key, value in [("SupportedArchitectures", ["arm64"]), ("SupportedPlatform", "ios"), ("SupportedPlatformVariant", "maccatalyst"), ("LibraryPath", "other.a"), ("HeadersPath", "Include"), ("LibraryIdentifier", "../outside")]:
            self.save_plist([{**self.entry, key: value}])
            self.refuse_seal(key)
        self.save_plist([self.entry, self.entry])
        self.refuse_seal("two slices")

    def test_binary_must_be_a_universal_arm64_x86_64_archive(self):
        for label, data in {
            "thin": b"!<arch>\nfixture only",
            "arm64-only": fat(ARM64),
            "x86-only": fat(X86_64),
            "empty-fat": fat(),
            "wrong-magic": b"\xca\xfe\xba\xba" + fat(ARM64, X86_64)[4:],
            "truncated-header": b"\xca\xfe\xba\xbe\x00\x00\x00\x02" + b"\0" * 8,
            "extra-arch": fat(ARM64, X86_64, 7),
        }.items():
            self.lib.write_bytes(data)
            self.refuse_seal(label)
        self.lib.write_bytes(fat(X86_64, ARM64, magic=b"\xca\xfe\xba\xbf"))
        self.seal(name="fat64")

    def test_missing_headers_and_special_files_are_refused(self):
        header = self.framework / "macos-arm64_x86_64/Headers/module.modulemap"
        header.unlink()
        self.refuse_seal("missing modulemap")
        header.write_text("fixture module")
        (header.parent / "coglet_runtime.h").unlink()
        self.refuse_seal("missing header")
        (header.parent / "coglet_runtime.h").write_text("fixture header")
        (self.framework / "stray").symlink_to(self.root)
        self.refuse_seal("symlink")
        (self.framework / "stray").unlink()
        os.mkfifo(self.framework / "pipe")
        self.refuse_seal("fifo")

    def test_framework_directory_must_be_the_real_named_directory(self):
        link = self.root / "CogletRuntime.xcframework.link"
        link.symlink_to(self.framework)
        with self.assertRaises(ValueError):
            self.module().seal(link, self.root / "a", TAG, "a" * 40, "r", "x")
        real = self.root / "real"
        real.mkdir()
        self.framework.rename(real / "payload")
        self.framework.symlink_to(real / "payload")
        with self.assertRaises(ValueError):
            self.module().seal(self.framework, self.root / "same-name", TAG, "a" * 40, "r", "x")
        self.framework.unlink()
        (real / "payload").rename(self.framework)
        renamed = self.root / "Other.xcframework"
        self.framework.rename(renamed)
        with self.assertRaises(ValueError):
            self.module().seal(renamed, self.root / "b", TAG, "a" * 40, "r", "x")

    def test_fault_injection_symbols_are_refused(self):
        for marker in (b"_coglet_surface_test_hold", b"_coglet_runtime_test_panic"):
            self.lib.write_bytes(fat(ARM64, X86_64, body=marker))
            self.refuse_seal(marker.decode())

    def test_existing_output_and_invalid_identity_are_refused(self):
        self.seal()
        with self.assertRaises(FileExistsError):
            self.seal()
        for tag in ("v0.0.0-rc1", "ios-runtime-v0.0.0-rc1", "macos-runtime-v0.0.0-rc0"):
            with self.assertRaises(ValueError, msg=tag):
                self.module().seal(self.framework, self.root / tag, tag, "a" * 40, "r", "x")
        for sha_text in ("A" * 40, "a" * 7, "a" * 41, "a" * 39 + "g"):
            with self.assertRaises(ValueError, msg=sha_text):
                self.module().seal(self.framework, self.root / "sha", TAG, sha_text, "r", "x")
        for tag in ("macos-runtime-1.0.0", "macos-runtime-v1.0", "macos-runtime-v1.0.0-rc", "xmacos-runtime-v1.0.0", "macos-runtime-v1.0.0-rc1x"):
            with self.assertRaises(ValueError, msg=tag):
                self.module().identity(tag, "a" * 40)
        self.module().identity("macos-runtime-v12.3.4", "a" * 40)


if __name__ == "__main__":
    unittest.main()
