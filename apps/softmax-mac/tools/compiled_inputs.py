"""Retain measured build inputs; retention is NOT publication qualification."""
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess

MAX_BLOB = 64 * 1024 * 1024


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def retain(output, blobs):
    """Exclusive digest-addressed writes. A retry cannot overwrite prior evidence."""
    if output.is_symlink():
        raise ValueError("retained build input root is an alias")
    output.mkdir(mode=0o700, exist_ok=True)
    directory = output / "inputs"
    directory.mkdir(mode=0o700, exist_ok=True)
    if directory.is_symlink():
        raise ValueError("retained build input directory is an alias")
    index = {}
    for name, raw in blobs.items():
        if not raw or len(raw) > MAX_BLOB:
            raise ValueError("invalid retained build input size")
        pin = digest(raw)
        path = directory / pin
        try:
            with path.open("xb") as file:
                file.write(raw)
                file.flush()
                os.fsync(file.fileno())
            path.chmod(0o400)
        except FileExistsError:
            fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            with os.fdopen(fd, "rb") as file:
                metadata = os.fstat(file.fileno())
                same = (stat.S_ISREG(metadata.st_mode) and metadata.st_size == len(raw)
                        and file.read(MAX_BLOB + 1) == raw)
            if not same:
                raise ValueError("retained build input conflict")
        index[name] = pin
    return index


def qualifier(output, target, root, env, run):
    """Execute a private copy of the actual tool, not its source-file digest."""
    configured = os.environ.get("COGLET_QUALIFY_APPLE_GUEST")
    if configured:
        source = Path(configured)
        if not source.is_absolute():
            raise ValueError("managed qualifier must be an absolute executable")
    else:
        run(["cargo", "build", "--quiet", "--locked", "-p", "coglet-runtime",
             "--features", "native-engine", "--example", "qualify_apple_guest"], cwd=root, env=env)
        source = target / "debug/examples/qualify_apple_guest"
    fd = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as file:
        metadata = os.fstat(file.fileno())
        if not stat.S_ISREG(metadata.st_mode) or not 0 < metadata.st_size <= MAX_BLOB:
            raise ValueError("invalid managed qualifier artifact")
        raw = file.read(MAX_BLOB + 1)
    if not raw or len(raw) > MAX_BLOB:
        raise ValueError("invalid managed qualifier artifact")
    retain(output / "evidence", {"transform": raw})
    # Never chmod the retained input executable or rewrite an existing inode.
    executable = output / "qualifier"
    with executable.open("xb") as file:
        file.write(raw)
        file.flush()
        os.fsync(file.fileno())
    executable.chmod(0o500)
    return executable, raw


def recipe(command, root, manifest):
    # Record lock/toolchain bytes, not only their names or a success boolean.
    # This is reproduction metadata, not an OS-hermetic compiler claim.
    return json.dumps({
        "command": command,
        "cargo_version": subprocess.check_output(["cargo", "--version"], cwd=root, text=True),
        "rustc_version": subprocess.check_output(["rustc", "-vV"], cwd=root, text=True),
        "dependency_lock_hex": manifest.with_name("Cargo.lock").read_bytes().hex(),
        "toolchain_lock_hex": (root / "rust-toolchain.toml").read_bytes().hex(),
    }, sort_keys=True, separators=(",", ":")).encode()


def finish(output, blobs):
    index = retain(output, blobs)
    with (output / "inputs.json").open("x", encoding="utf-8") as file:
        json.dump(index, file, sort_keys=True, separators=(",", ":"))
        file.write("\n")
        file.flush()
        os.fsync(file.fileno())
    (output / "inputs.json").chmod(0o400)
    for directory in [output / "inputs", output]:
        fd = os.open(directory, os.O_RDONLY)
        try:
            os.fsync(fd)
        finally:
            os.close(fd)
    return index
