#!/usr/bin/env python3
"""Reject stale quarantine source references before compiling any test suite.

The executable inventory checks in Miri and the sanitizer runner remain the
authority for exact module names, cfg selection and nonempty test discovery.
"""
from pathlib import Path
import re


def check(root):
    identities = set()
    for inventory in ("rust_sto_quarantine_tests.txt", "native-adapter-quarantine-tests.txt"):
        for line in (root / "scripts/ci" / inventory).read_text().splitlines():
            if not line or line.startswith("#"):
                continue
            package, suite, name = line.split("|")
            if line in identities:
                raise ValueError(f"duplicate quarantine identity: {line}")
            identities.add(line)
            package_root = root / "crates" / package
            # Integration targets also use #[path] modules beside their root.
            # Exact module membership is checked against compiled inventories.
            source_root = package_root / ("src" if suite == "lib" else "tests")
            entry = source_root / ("lib.rs" if suite == "lib" else f"{suite}.rs")
            sources = list(source_root.rglob("*.rs")) if entry.is_file() else []
            pattern = re.compile(r"\bfn\s+" + re.escape(name.split("::")[-1]) + r"\s*\(")
            if not any(path.is_file() and pattern.search(path.read_text()) for path in sources):
                raise ValueError(f"missing quarantine test source: {line}")
    print(f"checked {len(identities)} quarantine source references")


if __name__ == "__main__":
    check(Path(__file__).resolve().parents[2])
