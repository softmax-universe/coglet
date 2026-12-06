"""Exact, unsigned /code acquisition. This is not build or gate authority."""
from hashlib import sha256
import json
import re

from coglet_surface.codec import encode_profile

MAX_FILES = 4096
MAX_BYTES = 64 * 1024 * 1024
MAX_DEPTH = 64


def _object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError('duplicate manifest key')
        result[key] = value
    return result


def _constant(_):
    raise ValueError('non-JSON manifest number')


def _oid(kind, body):
    return sha256(kind + b' ' + str(len(body)).encode() + b'\0' + body).digest()


def _tree(node):
    entries = []
    for name, value in node.items():
        directory = isinstance(value, dict)
        mode = b'40000' if directory else b'100644'
        oid = _tree(value) if directory else _oid(b'blob', value)
        encoded = name.encode('utf-8')
        entries.append((encoded + (b'/' if directory else b''), mode + b' ' + encoded + b'\0' + oid))
    return _oid(b'tree', b''.join(body for _, body in sorted(entries)))


class CodeBundle:
    """Snapshot the complete relative path -> lowercase-hex map from the builder.

    Never rewrite provenance, manifest, budgets, or auxiliary files. Validate
    framing and bound acquisition here; native admission still validates the ABI,
    manifest and executable policy. No serialized map authenticates a builder.
    """
    def __init__(self, files):
        if type(files) is not dict or not 1 <= len(files) <= MAX_FILES:
            raise ValueError('bounded complete code map required')
        tree, retained, total = {}, [], 0
        for path, raw in files.items():
            if (type(path) is not str or not path or len(path.encode('utf-8')) > 4096
                    or len(path.split('/')) > MAX_DEPTH
                    or any(ord(c) < 32 or ord(c) == 127 or c == '\\' for c in path)
                    or any(p in ('', '.', '..') or p.lower() == '.git' for p in path.split('/'))):
                raise ValueError('unsafe relative code path')
            if type(raw) is not str or len(raw) % 2:
                raise ValueError('lowercase hex code bytes required')
            total += len(raw) // 2
            if total > MAX_BYTES:
                raise ValueError('code bundle too large')
            if not re.fullmatch('[0-9a-f]*', raw):
                raise ValueError('lowercase hex code bytes required')
            contents = bytes.fromhex(raw)
            node = tree
            components = ['code', *path.split('/')]
            for part in components[:-1]:
                node = node.setdefault(part, {})
                if not isinstance(node, dict):
                    raise ValueError('code file/directory collision')
            if components[-1] in node:
                raise ValueError('code file/directory collision')
            node[components[-1]] = contents
            retained.append((path, contents))
        # Immutable bytes, not a borrowed caller dictionary or nested manifest.
        self._files = tuple(sorted(retained))
        self._tree = _tree(tree).hex()
        decoded = dict(self._files)
        try:
            manifest = json.loads(decoded['manifest.json'].decode('utf-8'),
                                  object_pairs_hook=_object, parse_constant=_constant)
            wasm = decoded['bin/step.wasm']
        except (KeyError, UnicodeError, json.JSONDecodeError) as error:
            raise ValueError('bundle requires manifest.json and bin/step.wasm') from error
        if (type(manifest) is not dict or type(manifest.get('budgets')) is not dict
                or not wasm.startswith(b'\0asm\x01\0\0\0')):
            raise ValueError('bundle requires manifest budgets and Wasm module')
        self._manifest = encode_profile(manifest)
        self._wasm = wasm

    def files(self):
        return {path: raw.hex() for path, raw in self._files}

    def manifest(self):
        # Decode a fresh object each time; callers cannot mutate retained identity.
        return json.loads(dict(self._files)['manifest.json'].decode('utf-8'),
                          object_pairs_hook=_object, parse_constant=_constant)

    def identity(self):
        return dict(code_tree=self._tree,
                    manifest_sha256=sha256(dict(self._files)['manifest.json']).hexdigest(),
                    manifest_cbor_sha256=sha256(self._manifest).hexdigest(),
                    rewritten_sha256=sha256(self._wasm).hexdigest())

    def setup(self, template, wasm, coglet):
        if wasm != self._wasm or coglet != self.manifest().get('id'):
            raise ValueError('bundle executable or coglet mismatch')
        template['manifest'] = self.manifest()
        template['initial_files'] = {'/code/' + path: raw for path, raw in self.files().items()}
        template['inputs']['coglet'] = coglet
        template['inputs']['budgets'] = self.manifest()['budgets']
        template['inputs']['grants'] = self.manifest().get('required_capabilities', [])
        return template
