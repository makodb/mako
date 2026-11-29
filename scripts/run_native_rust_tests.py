#!/usr/bin/env python3
"""Run native storage tests with fresh process-wide runtime state per case.

Several existing tests intentionally poison native storage or negotiate
incompatible runtime limits. The old CMake runner already ran them in separate
processes. Discover Cargo's actual test executables once and retain that contract
without invoking Cargo again for every case.
"""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cargo", default="cargo")
    parser.add_argument("--manifest", required=True)
    parser.add_argument("--package", action="append", required=True)
    parser.add_argument("--features")
    parser.add_argument("--test", action="append", default=[])
    parser.add_argument("--case", action="append", default=[], help="exact case name; repeat to select cases")
    parser.add_argument("--lib", action="store_true")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--timeout", type=int, default=180)
    args = parser.parse_args()
    command = [args.cargo, "test", "--locked", "--manifest-path", args.manifest,
               "--no-run", "--message-format=json"]
    for package in args.package:
        command.extend(["-p", package])
    if args.features:
        command.extend(["--features", args.features])
    for test in args.test:
        command.extend(["--test", test])
    if args.lib:
        command.append("--lib")
    if args.release:
        command.append("--release")
    built = subprocess.run(command, stdout=subprocess.PIPE, text=True, check=False)
    executables = {}
    environment = os.environ.copy()
    for line in built.stdout.splitlines():
        event = json.loads(line)
        if event.get("reason") == "compiler-message":
            print(event["message"].get("rendered", ""), end="", file=sys.stderr)
        if (event.get("reason") == "compiler-artifact" and event.get("executable")
                and "bin" in event["target"]["kind"] and not event.get("profile", {}).get("test")):
            environment[f'CARGO_BIN_EXE_{event["target"]["name"]}'] = event["executable"]
        if event.get("reason") == "compiler-artifact" and event.get("profile", {}).get("test"):
            executable = event.get("executable")
            if executable:
                executables[executable] = str(Path(event["manifest_path"]).parent)
    if built.returncode:
        return built.returncode
    count = 0
    selected = set()
    for executable, directory in sorted(executables.items()):
        listing = subprocess.check_output([executable, "--list", "--format", "terse"],
                                          cwd=directory, text=True, timeout=args.timeout)
        cases = [line.removesuffix(": test") for line in listing.splitlines()
                 if line.endswith(": test")]
        for case in cases:
            if args.case and case not in args.case:
                continue
            result = subprocess.run([executable, case, "--exact", "--include-ignored",
                                     "--test-threads=1"], capture_output=True,
                                    cwd=directory, env=environment, text=True, timeout=args.timeout)
            if result.returncode:
                print(result.stdout, end="")
                print(result.stderr, end="", file=sys.stderr)
                return result.returncode
            # Exact test names come from this same binary; insist that a real
            # test ran so an argument mismatch cannot produce a false pass.
            if "1 passed; 0 failed; 0 ignored" not in result.stdout:
                raise RuntimeError(f"test did not run: {executable} {case}\n{result.stdout}")
            print(f"PASS {Path(executable).name}::{case}", flush=True)
            count += 1
            selected.add(case)
    if set(args.case) - selected:
        raise RuntimeError(f"requested cases not found: {sorted(set(args.case) - selected)}")
    if not count:
        raise RuntimeError("Cargo produced no runnable native tests")
    print(f"native Rust tests: {count} passed in fresh processes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
