"""Independent current-ABI filesystem identity for receiver evidence only."""
import hashlib


def snapshot_hash(files):
    tree = {}
    for path, encoded in files.items():
        if not path.startswith("/"):
            raise ValueError("snapshot path must be absolute")
        components = path[1:].split("/")
        if len(components) < 2 or components[0] not in {"code", "data", "logs"} or any(
            not c or c in {".", ".."} or c.lower() == ".git"
            or "\\" in c or any(ord(ch) < 32 or ord(ch) == 127 for ch in c)
            for c in components
        ):
            raise ValueError("invalid snapshot path")
        node = tree
        for part in components[:-1]:
            node = node.setdefault(part, {})
            if not isinstance(node, dict):
                raise ValueError("file/directory collision")
        if components[-1] in node:
            raise ValueError("file/directory collision")
        node[components[-1]] = bytes.fromhex(encoded)

    def object_id(kind, data):
        return hashlib.sha256(kind + b" " + str(len(data)).encode() + b"\0" + data).digest()

    def directory(node):
        result = bytearray()
        for name, value in sorted(node.items(), key=lambda row: row[0].encode() + (b"/" if isinstance(row[1], dict) else b"")):
            is_dir = isinstance(value, dict)
            result.extend((b"40000" if is_dir else b"100644") + b" " + name.encode() + b"\0")
            result.extend(directory(value) if is_dir else object_id(b"blob", value))
        return object_id(b"tree", result)

    return directory(tree).hex()
