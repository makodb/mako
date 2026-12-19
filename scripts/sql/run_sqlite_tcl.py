#!/usr/bin/env python3
"""Run original SQLite Tcl files, a binding control and Mako's model in isolation."""

import argparse
from collections import Counter
import concurrent.futures
import json
import os
from pathlib import Path
import re
import resource
import shlex
import shutil
import signal
import subprocess
import tempfile
import time

from build_capi_fixtures import verify_reference
from prepare_sqlite_tcl import PIN, digest, prepare

HERE = Path(__file__).resolve().parent
DRIVER = HERE / "tcl_driver.tcl"
BINDING = HERE / "tcl_binding.c"
MODES = ("original", "control", "model")


def make_bindings(work, src, fixture, config, sqlite, model):
    # Extract the exact testfixture comparison and error-name functions.
    helpers = work / "test_helpers.inc"
    with helpers.open("w") as out:
        for file, signature in [("test1.c", "static int SQLITE_TCLAPI fpnum_compare("),
                                ("main.c", "const char *sqlite3ErrName(")]:
            source = (src / "src" / file).read_text()
            start = source.index(signature)
            out.write(source[start:source.index("\n}", start) + 2] + "\n")
    dump = work / "options.tcl"
    dump.write_text('puts [sqlite3 -sourceid]\nputs [list array set sqlite_options [array get sqlite_options]]\n')
    identity, options = subprocess.check_output([fixture, dump], cwd=work, text=True).splitlines()
    if identity != PIN["source_id"]:
        raise ValueError(f"unexpected testfixture source ID {identity}")
    dump.write_text(options + "\n")
    # Use the same capabilities in both controls and the model. Unsupported
    # commands are failures, never a reason to hide a branch with ifcapable.
    flags = shlex.split(subprocess.check_output(
        ["sh", "-c", '. "$1"; echo "$TCL_INCLUDE_SPEC $TCL_LIB_SPEC"', "sh", config],
        text=True))
    shutil.copyfile(model, work / model.name)
    for mode, provider in [("control", sqlite / "libsqlite3.so"), ("model", work / model.name)]:
        so = work / (mode + ".so")
        cmd = ["cc", "-std=gnu11", "-fPIC", "-shared", "-Wl,-z,defs",
               "-I.", "-I" + str(src / "src"), "-I" + str(sqlite)]
        if mode == "model":
            cmd.append("-DMAKO_MODEL")
        subprocess.run([*cmd, BINDING, provider, *flags, "-o", so], cwd=work, check=True)
        deps = subprocess.check_output(["ldd", so], text=True)
        if str(provider) not in deps or (mode == "model" and "libsqlite3.so" in deps):
            raise RuntimeError(f"wrong provider: {deps}")


def read_events(path):
    cases, stack, omitted = [], [], []
    finish = None
    if path.exists():
        for line in path.read_text().splitlines():
            op, encoded = line.split("\t")
            name = bytes.fromhex(encoded).decode()
            if op == "begin":
                stack.append(len(cases))
                cases.append([name, "unfinished"])
            elif op in ("pass", "fail"):
                index = stack.pop()
                if cases[index][0] != name:
                    raise ValueError(f"mismatched events for {name}")
                cases[index][1] = op
            elif op == "omit":
                omitted.append(name)
            elif op == "finish" and finish is None:
                finish = [int(n) for n in name.split()]
            else:
                raise ValueError(f"invalid event {op}")
    return cases, omitted, finish


def execute(work, output, test, mode, executable, timeout):
    label = test.stem + "-" + mode
    cwd = work / label
    cwd.mkdir()
    # Root can write through chmod 0444. SQLite's permission tests rely on
    # an ordinary user. Keep the executable and inputs outside writable cwd.
    credentials = {}
    if os.geteuid() == 0:
        os.chown(cwd, 65534, 65534)
        credentials = dict(user=65534, group=65534, extra_groups=[])
    log = output / (label + ".log")
    start = time.monotonic()
    with log.open("wb") as f:
        proc = subprocess.Popen(
            [executable, DRIVER, mode, test, work / (mode + ".so"), work / "options.tcl"],
            cwd=cwd, stdout=f, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
            start_new_session=True, **credentials)
        try:
            rc = proc.wait(timeout)
            status = "finished" if rc in (0, 1) else "unsupported" if rc == 77 else "aborted"
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            rc = proc.wait()
            status = "timeout"
    events = cwd / "events.tsv"
    cases, omitted, finish = read_events(events)
    errors = sum(result == "fail" for _, result in cases)
    if status == "finished" and (finish != [len(cases), errors] or rc != int(errors > 0)
                                 or any(result == "unfinished" for _, result in cases)):
        status = "incomplete"
    return dict(status=status, returncode=rc, cases=cases, omitted=omitted, finish=finish,
                seconds=round(time.monotonic() - start, 3), log=log.name, log_sha256=digest(log))


def compare(runs):
    # A missing middle case must not shift all later comparisons. Some upstream
    # scripts reuse assertion names, so match occurrences within each name.
    indexed = {}
    for mode, run in runs.items():
        counts = Counter()
        indexed[mode] = {}
        for name, result in run["cases"]:
            counts[name] += 1
            indexed[mode][name, counts[name]] = result
    groups = Counter()
    for key, original in indexed["original"].items():
        control = indexed["control"].get(key)
        model = indexed["model"].get(key)
        if original != "pass":
            groups["reference_failure"] += 1
        elif control != "pass":
            groups["control_gap"] += 1
        elif model in (None, "unfinished"):
            groups["not_completed"] += 1
        elif model == "fail":
            groups["model_failure"] += 1
        else:
            groups["matched"] += 1
    for mode in ("control", "model"):
        extra = indexed[mode].keys() - indexed["original"].keys()
        if extra:
            groups[mode + "_extra"] += len(extra)
    clean = (bool(groups) and set(groups) == {"matched"}
             and all(r["status"] == "finished" and not r["omitted"] and r["returncode"] == 0
                     for r in runs.values())
             and all(r["cases"] == runs["original"]["cases"] for r in runs.values()))
    return dict(groups), clean


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--sqlite-directory", type=Path, required=True)
    parser.add_argument("--library", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("files", nargs="+")
    args = parser.parse_args()
    if not (Path("/.dockerenv").exists() or Path("/run/.containerenv").exists()):
        parser.error("run the Tcl tests in the build container")
    if args.jobs < 1 or args.timeout < 1 or len(set(args.files)) != len(args.files):
        parser.error("use positive jobs and timeout and distinct filenames")
    if any(not re.fullmatch(r"[\w.-]+\.test", f) for f in args.files):
        parser.error("specify basenames of upstream .test files")
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    cache = args.cache.resolve()
    sqlite = args.sqlite_directory.resolve()
    library = args.library.resolve(strict=True)
    output = args.output.resolve()
    verify_reference(sqlite, sqlite / "libsqlite3.so")
    src, fixture, tclsh, config = prepare(cache)
    available = sorted(p.name for p in (src / "test").glob("*.test"))
    if set(args.files) - set(available):
        parser.error(f"unknown test files: {sorted(set(args.files) - set(available))}")
    output.mkdir()
    tests = [src / "test" / f for f in args.files]
    inputs = [Path(__file__), DRIVER, BINDING, HERE / "prepare_sqlite_tcl.py",
              cache / "source.zip", fixture, config, tclsh, library, sqlite / "libsqlite3.so",
              sqlite / "sqlite3.h", *tests]
    hashes = {str(p): digest(p) for p in inputs}
    report = dict(source_id=PIN["source_id"], inputs=hashes, available=available,
                  selection=args.files, timeout_seconds=args.timeout, files={}, passed=False)
    manifest = output / "manifest.json"
    manifest.write_text(json.dumps(report, indent=2) + "\n")
    with tempfile.TemporaryDirectory(dir=cache) as tmp:
        work = Path(tmp)
        work.chmod(0o755)
        make_bindings(work, src, fixture, config, sqlite, library)
        shutil.copyfile(work / "options.tcl", output / "options.tcl")

        def check(test):
            runs = {mode: execute(work, output, test, mode,
                                  fixture if mode == "original" else tclsh, args.timeout)
                    for mode in MODES}
            counts, clean = compare(runs)
            print(test.name, counts, {m: r["status"] for m, r in runs.items()}, flush=True)
            return test.name, dict(runs=runs, counts=counts, passed=clean)

        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            report["files"] = dict(pool.map(check, tests))
    report["inputs_unchanged"] = all(digest(Path(p)) == sha for p, sha in hashes.items())
    report["passed"] = report["inputs_unchanged"] and all(
        f["passed"] for f in report["files"].values())
    manifest.write_text(json.dumps(report, indent=2) + "\n")
    return int(not report["passed"])


if __name__ == "__main__":
    raise SystemExit(main())
