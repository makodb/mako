"""Run reviewed Mako implementation tests by full libtest name, offline."""

import os
from pathlib import Path
import re
import subprocess
import sys


MANIFEST = Path(__file__).with_suffix(".txt")
NAME = re.compile(r"(?:[a-z][a-z0-9_]*::)+[a-z][a-z0-9_]*")


def select(requested, path=MANIFEST):
    names = path.read_text().splitlines()
    if (not names or names != sorted(set(names)) or any(not NAME.fullmatch(n) for n in names)):
        raise ValueError("expected sorted, unique, fully qualified Rust test names")
    if len(set(requested)) != len(requested) or not set(requested).issubset(names):
        raise ValueError(f"choose exact test names from {path.name}")
    return list(requested) or names


def run(requested, *, path=MANIFEST, threads=1):
    names = select(requested, path)
    env = dict(os.environ)
    if fast := env.get("MAKO_MONGODB_FAST_TARGET_DIR"):
        env.update(CARGO_TARGET_DIR=fast, CARGO_INCREMENTAL="1",
                   CARGO_PROFILE_DEV_DEBUG="0", CARGO_PROFILE_TEST_DEBUG="0")
    env.setdefault("MAKO_MONGODB_SOURCE_REVISION", "unversioned-contract-memory")
    args = ["cargo", "test", "--manifest-path", "crates/Cargo.toml", "-p", "mako-mongodb",
            "--locked", "--offline", "--features", "test-memory", "--lib", "--", "--exact", *names]
    # A misspelled filter can return success with zero tests. Verify all
    # names before execution, then account for ignored tests separately.
    listing = subprocess.run([*args, "--list"], env=env, stdout=subprocess.PIPE, text=True, check=True)
    listed = sorted(line.removesuffix(": test") for line in listing.stdout.splitlines() if line.endswith(": test"))
    if listed != sorted(names):
        raise ValueError(f"Rust test selection changed: {sorted(set(names) ^ set(listed))}")
    result = subprocess.run([*args, f"--test-threads={threads}", "--format=pretty"], env=env,
                            stdout=subprocess.PIPE, text=True)
    print(result.stdout, end="")
    result.check_returncode()
    passed = sorted(re.findall(r"^test (\S+) \.\.\. ok$", result.stdout, re.MULTILINE))
    if passed != sorted(names):
        raise ValueError(f"unaccounted Rust tests: {sorted(set(names) ^ set(passed))}")


if __name__ == "__main__":
    try:
        run(sys.argv[1:])
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
