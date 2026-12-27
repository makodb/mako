#!/usr/bin/env python3
"""Check out pinned Turso and apply the reviewed patch series without discarding edits.

Source preparation may run on the host. Builds and tests run in the container.
"""

import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[2]
DEPENDENCY = ROOT / "dependencies/turso"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, default=ROOT / "build_sql/turso")
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    source = args.source.resolve()
    pin = tomllib.loads((DEPENDENCY / "pin.toml").read_text())
    revision = pin["revision"]
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise SystemExit("Turso revision must be a complete commit hash")
    patches = []
    for line in (DEPENDENCY / "series").read_text().splitlines():
        name = line.strip()
        if not name or name.startswith("#"):
            continue
        patch = (DEPENDENCY / name).resolve()
        if not patch.is_relative_to(DEPENDENCY) or not patch.is_file():
            raise SystemExit(f"Invalid Turso patch: {name}")
        patches.append(patch)

    if not source.exists():
        if args.verify_only:
            raise SystemExit(f"Turso source is missing: {source}")
        source.parent.mkdir(parents=True, exist_ok=True)
        subprocess.run(
            ["git", "clone", "--filter=blob:none", "--no-checkout", pin["repository"], str(source)],
            check=True,
        )
        git(source, "checkout", "--detach", revision)
    if git(source, "rev-parse", "HEAD").decode().strip() != revision:
        raise SystemExit(f"Refusing to change a different Turso revision in {source}")
    for path, checksum in (("Cargo.lock", "cargo_lock_sha256"), ("LICENSE.md", "license_sha256")):
        if hashlib.sha256(git(source, "show", f"HEAD:{path}")).hexdigest() != pin[checksum]:
            raise SystemExit(f"Pinned Turso {path} checksum does not match")
    if git(source, "diff", "--cached", "--name-only").strip():
        raise SystemExit("Refusing to change staged Turso edits")
    # Construct the intended tree with a separate index. Never reset the user's
    # working copy, even when a checkout contains only part of a patch series.
    with tempfile.TemporaryDirectory(prefix="mako-turso-index-") as temp:
        env = dict(os.environ, GIT_INDEX_FILE=str(Path(temp) / "index"))
        git(source, "read-tree", revision, env=env)
        for patch in patches:
            git(source, "apply", "--cached", "--whitespace=error", str(patch), env=env)
        expected = git(source, "write-tree", env=env).decode().strip()
        untracked = git(source, "ls-files", "--others", "--exclude-standard", env=env).decode().strip()
        if untracked:
            raise SystemExit(f"Untracked Turso source files need review:\n{untracked}")
        if changed(source, env=env):
            if args.verify_only or changed(source):
                raise SystemExit(f"Turso source differs from the pinned patch series: {source}")
            # Existing untracked files may match expected added paths, but must
            # not be overwritten by patch application to an otherwise clean base.
            if git(source, "ls-files", "--others", "--exclude-standard").strip():
                raise SystemExit("Refusing to overwrite new Turso files")
            for patch in patches:
                git(source, "apply", "--whitespace=error", str(patch))
            if changed(source, env=env):
                raise SystemExit("Turso source does not match the applied patch series")
    print(f"Turso revision: {revision}")
    print(f"Turso patched tree: {expected}")
    print(f"Turso source: {source}")


def git(source, *args, env=None):
    return subprocess.check_output(["git", "-C", str(source), *args], env=env)


def changed(source, env=None):
    result = subprocess.run(["git", "-C", str(source), "diff", "--quiet", "--"], env=env)
    if result.returncode not in (0, 1):
        raise SystemExit("Cannot inspect Turso working copy")
    return result.returncode == 1


if __name__ == "__main__":
    main()
