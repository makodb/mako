"""Build the official Rust driver's library tests from a pinned upstream archive."""

import fcntl
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import tomllib

import rust_observer
from sources import CACHE, digest, obtain
from targets import binary_id


ROOT = CACHE / "rust-distributed"
SOURCE = ROOT / "source"
REVISION = "ea756de533cd682fc8b47d56ae8e11707c0a861f"
URL = f"https://codeload.github.com/mongodb/mongo-rust-driver/tar.gz/{REVISION}"
SHA256 = "0369b4137b08723d48d0ff2d285916b88c7eca66798ed86f12a4291b398b3115"


def _files(root):
    return {p.relative_to(root): p.readlink() if p.is_symlink() else digest(p.read_bytes())
            for p in root.rglob("*") if p.is_symlink() or not p.is_dir()}


def build(offline=False):
    """Return the source root, native libtest executable and build provenance."""
    ROOT.mkdir(parents=True, exist_ok=True)
    with (ROOT / "build.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        archive = obtain(ROOT / "source.tar.gz", URL, SHA256, offline)
        # The runner reads spec/*.json at runtime from the same checkout.
        # Verify cached fixtures as well as compile inputs on every run.
        with tempfile.TemporaryDirectory(dir=ROOT) as tmp, tarfile.open(archive) as tar:
            tar.extractall(tmp, filter="data")
            pristine = Path(tmp) / f"mongo-rust-driver-{REVISION}"
            if not SOURCE.exists():
                pristine.rename(SOURCE)
            elif SOURCE.is_symlink() or _files(pristine) != _files(SOURCE):
                raise ValueError(f"upstream Rust driver source or test inputs changed in {SOURCE}")

        manifest = SOURCE / "driver/Cargo.toml"
        version = tomllib.loads(manifest.read_text())["package"]["version"]
        if version != rust_observer.VERSION:
            raise ValueError("review Rust test runner and observer version pins")

        # Ask Cargo for the executable. Globbing target/debug/deps can pick
        # up an older binary or a different feature combination.
        command = ["cargo", "test", "--locked", "--lib", "--no-run", "-p", "mongodb",
                   "--features", "tracing-unstable", "--message-format=json-render-diagnostics"]
        if offline:
            command.append("--offline")
        env = {**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target"),
               "CARGO_PROFILE_TEST_DEBUG": "0", "CARGO_PROFILE_DEV_DEBUG": "0"}
        output = subprocess.check_output(command, cwd=SOURCE, env=env)
        artifact, = (m for m in map(json.loads, output.splitlines())
                     if m["reason"] == "compiler-artifact" and m["manifest_path"] == str(manifest)
                     and m["target"]["name"] == "mongodb" and m["profile"]["test"] and m["executable"])
        binary = Path(artifact["executable"])
        return SOURCE, binary, {
            "version": version, "revision": REVISION, "url": URL, "sha256": SHA256,
            "cargoLockSHA256": digest((SOURCE / "Cargo.lock").read_bytes()),
            "rustc": subprocess.check_output(["rustc", "--version"], cwd=SOURCE, text=True).strip(),
            "features": artifact["features"], "binarySHA256": binary_id(binary),
        }
