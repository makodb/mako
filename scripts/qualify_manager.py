#!/usr/bin/env python3
"""Qualify optimized manager/CLI processes without Masstree or test hooks.

Run inside the build container. Bootstrap compiles dependencies but cannot pass
qualification. Normal runs preserve logs and a source-bound JSON report.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
FEATURES = "logging,rocksdb-engine"
TARGETS = ["--lib", "--test", "admin", "--test", "admin_production", "--test", "manager"]


def source_id():
    digest = hashlib.sha256()
    for args in (["rev-parse", "HEAD"], ["diff", "HEAD", "--binary", "--", "."]):
        digest.update(subprocess.check_output(["git", *args], cwd=ROOT))
    # Include local submodule edits as well as their pinned commit identities.
    digest.update(subprocess.check_output(
        ["git", "submodule", "foreach", "--recursive",
         "git rev-parse HEAD && git diff HEAD --binary"], cwd=ROOT))
    paths = subprocess.check_output(
        ["git", "ls-files", "--others", "--exclude-standard", "-z"], cwd=ROOT
    )
    for name in sorted(paths.split(b"\0")):
        if name:
            path = ROOT / os.fsdecode(name)
            if path.is_file():
                digest.update(name + b"\0" + path.read_bytes())
    return digest.hexdigest()


def run(command, log, deadline, env):
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        raise TimeoutError("qualification wall deadline exhausted")
    print(f"Running {' '.join(command)}; log: {log}", flush=True)
    with log.open("w") as output:
        child = subprocess.Popen(command, cwd=ROOT, env=env, stdout=output,
                                 stderr=subprocess.STDOUT, start_new_session=True)
        try:
            code = child.wait(timeout=remaining)
        except BaseException:
            # This process group belongs to this invocation, including fixtures.
            os.killpg(child.pid, signal.SIGKILL)
            child.wait()
            raise
    if code:
        try:
            os.killpg(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        raise RuntimeError(f"exit {code}: {log}")
    return log.read_text()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpus", type=int, default=4)
    parser.add_argument("--seconds", type=int, default=600)
    parser.add_argument("--bootstrap", action="store_true")
    args = parser.parse_args()
    if not (Path("/.dockerenv").exists() or Path("/run/.containerenv").exists()):
        parser.error("run in the development container")
    if args.cpus < 1 or args.seconds < 1:
        parser.error("cpus and seconds must be positive")
    available = sorted(os.sched_getaffinity(0))
    os.sched_setaffinity(0, available[:args.cpus])
    env = os.environ.copy()
    for name in list(env):
        if name.startswith("MAKO_MTREE_") or name in {"MAKO_BUILD_DIR", "MAKO_NATIVE_LIB_DIR"}:
            env.pop(name)
    env.update(CARGO_BUILD_JOBS=str(min(args.cpus, len(available))), MAKO_REQUIRE_PRODUCTION="1")
    base = ROOT / os.environ.get("BUILD_DIR", "build") / "manager-release" / "runs"
    base.mkdir(parents=True, exist_ok=True)
    directory = Path(tempfile.mkdtemp(prefix=time.strftime("%Y%m%dT%H%M%S-", time.gmtime()), dir=base))
    started = time.monotonic()
    report = {"status": "running", "head": subprocess.check_output(
        ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
        "source_sha256": source_id(), "features": FEATURES,
        "profile": "release", "test_hooks": False, "cpus": len(os.sched_getaffinity(0)),
        "scope": "private-network manager and administration CLI", "bootstrap": args.bootstrap}
    deadline = started + args.seconds
    try:
        report["rustc"] = subprocess.check_output(["rustc", "--version"], env=env, text=True).strip()
        if args.bootstrap:
            command = ["cargo", "test", "--locked", "--manifest-path", "crates/Cargo.toml",
                       "-p", "mako-runtime", "--features", FEATURES, "--release", "--no-run", *TARGETS]
            run(command, directory / "bootstrap.log", deadline, env)
            report["status"] = "built-only"
        else:
            command = [sys.executable, "scripts/run_native_rust_tests.py", "--manifest",
                       "crates/Cargo.toml", "--package", "mako-runtime", "--features",
                       FEATURES, "--release", *TARGETS]
            output = run(command, directory / "process-tests.log", deadline, env)
            count = re.search(r"native Rust tests: (\d+) passed in fresh processes", output)
            if not count:
                raise RuntimeError("runner did not report a completed test suite")
            report["passed"] = int(count[1])
            suites = {}
            for name in ("mako_runtime", "admin", "admin_production", "manager"):
                suites[name] = len(re.findall(rf"^PASS {name}-[0-9a-f]+::", output, re.MULTILINE))
                if not suites[name]:
                    raise RuntimeError(f"required suite did not run: {name}")
            if "::metrics_remain_available_under_overload_and_shutdown_rejects_queued_mutations" not in output:
                raise RuntimeError("production binary test-hooks/admission check did not run")
            report["suites"] = suites
            target = Path(env.get("CARGO_TARGET_DIR", ROOT / "crates/target"))
            if not target.is_absolute():
                target = ROOT / target
            binaries = {}
            for name in ("mako_admin", "mako_manager", "mako_node"):
                path = target / "release" / name
                run([str(path), "--help"], directory / f"{name}-help.log", deadline, env)
                symbols = run(["nm", "-C", str(path)], directory / f"{name}-symbols.log", deadline, env)
                if re.search(r"\bmtree_|\bMasstree::|\bsto_masstree::", symbols):
                    raise RuntimeError(f"unexpected Masstree linkage in {name}")
                binaries[name] = hashlib.sha256(path.read_bytes()).hexdigest()
            report["binaries_sha256"] = binaries
            report["status"] = "passed"
        if source_id() != report["source_sha256"]:
            raise RuntimeError("source changed during qualification; rerun against a fixed tree")
    except Exception as error:
        report.update(status="failed", error=str(error))
    finally:
        report["elapsed_seconds"] = round(time.monotonic() - started, 3)
        (directory / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        print(json.dumps(report, indent=2), flush=True)
        print(f"Report: {directory / 'report.json'}", flush=True)
    return 0 if report["status"] in {"passed", "built-only"} else 1


if __name__ == "__main__":
    sys.exit(main())
