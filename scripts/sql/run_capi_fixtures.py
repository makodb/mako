#!/usr/bin/env python3
"""Compare manifest-selected C fixtures with SQLite on fresh Mako clusters."""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import signal
import subprocess
import time


def sha(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--controller", type=Path, required=True)
    parser.add_argument("--manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--suite", action="append")
    parser.add_argument("--mode", action="append")
    parser.add_argument("--timeout", type=float, default=180)
    args = parser.parse_args()
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        parser.error("timeout must be positive")
    controller = args.controller.resolve(strict=True)
    manifest_path = args.manifest.resolve(strict=True)
    manifest = json.loads(manifest_path.read_text())
    if manifest.get("error") is not None or manifest.get("backend") != "native":
        parser.error("a successful native fixture build is required")
    suites = args.suite or list(manifest["suites"])
    if len(set(suites)) != len(suites) or set(suites) - set(manifest["suites"]):
        parser.error("suite selections must be unique and present in the manifest")
    if args.mode and len(suites) != 1:
        parser.error("mode selection requires exactly one suite")
    cases = []
    binaries = {}
    for suite in suites:
        entry = manifest["suites"][suite]
        binary = Path(entry["binary"])
        if sha(binary) != entry["binary_sha256"]:
            parser.error(f"fixture binary changed: {binary}")
        binaries[str(binary)] = entry["binary_sha256"]
        modes = [case["mode"] for case in entry["cases"]]
        if args.mode and (len(set(args.mode)) != len(args.mode) or set(args.mode) - set(modes)):
            parser.error("mode selections must be unique and present in the manifest")
        cases.extend((suite, mode) for mode in args.mode or modes)
    if not cases or len(set(cases)) != len(cases):
        parser.error("the manifest must select distinct cases")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    execution_manifest = output / "fixtures.json"
    execution_manifest.write_bytes(manifest_path.read_bytes())
    inputs = {str(controller): sha(controller), str(manifest_path): sha(manifest_path),
              str(execution_manifest): sha(execution_manifest),
              str(Path(__file__).resolve()): sha(__file__), **binaries}
    # Bind the executed consumers to the captured production shared library.
    inputs.update({name: digest for name, digest in manifest["inputs_sha256"].items()
                   if name.endswith(".so")})
    for name, digest in inputs.items():
        if sha(name) != digest:
            parser.error(f"captured input changed: {name}")
    report = dict(started=time.time(), completed=False, passed=False, inputs_sha256=inputs,
                  engine=os.environ.get("MAKO_KV_HISTORY_ENGINE", "rocksdb"),
                  selected=cases, results=[])
    destination = output / "manifest.json"

    def save():
        temporary = destination.with_suffix(".tmp")
        temporary.write_text(json.dumps(report, indent=2) + "\n")
        temporary.replace(destination)

    save()
    try:
        # The shared controller places logs and history markers next to this
        # copy, so a later run cannot overwrite evidence from an earlier one.
        env = {**os.environ, "MAKO_SQL_CAPI_FIXTURES": str(execution_manifest)}
        for index, (suite, mode) in enumerate(cases):
            # Numeric log names keep arbitrary fixture labels out of paths.
            log = output / f"{index:04}.log"
            command = [str(controller), suite, mode]
            started = time.monotonic()
            with log.open("x") as stream:
                process = subprocess.Popen(command, env=env, stdout=stream,
                                           stderr=subprocess.STDOUT, start_new_session=True)
                try:
                    code = process.wait(timeout=args.timeout)
                except subprocess.TimeoutExpired:
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    process.wait()
                    code = "timeout"
            report["results"].append(dict(suite=suite, mode=mode, command=command,
                                          returncode=code, seconds=time.monotonic() - started,
                                          log=str(log), log_sha256=sha(log)))
            save()
            print(f"{index + 1}/{len(cases)} {suite}/{mode}: {code}", flush=True)
            if code != 0:
                break
        report["inputs_unchanged"] = all(sha(name) == digest for name, digest in inputs.items())
        report["completed"] = len(report["results"]) == len(cases)
        report["passed"] = (report["completed"] and report["inputs_unchanged"]
                            and all(row["returncode"] == 0 for row in report["results"]))
    finally:
        report["finished"] = time.time()
        save()
    if not report["passed"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
