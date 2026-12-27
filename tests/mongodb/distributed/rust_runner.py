"""Run MongoDB's Rust unified tests without editing the runner or its inputs."""

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
from queue import Empty, Queue
import re
import subprocess
import tempfile
import time

from mongo80 import replica
import rust_build
import rust_inventory
import voter_target


# Pinned to this unauthenticated, three-voter profile. A change in the
# identity or reason of even one skipped case requires explicit review.
SKIP_SHA256 = "f3caa4f872a4d3b14fa37270cf81724af0455e0e57e42902464e5a751637c485"


def prepare(offline):
    source, binary, provenance = rust_build.build(offline)
    files = rust_inventory.inventory(source)
    listing = subprocess.check_output([binary, "--list"], text=True)
    rust_inventory.check_runners(files, listing)
    return source, binary, provenance, files


def _receipts(file, selected, path, title, log, success):
    """Read the driver's own log_uncaptured stream in the order of the JSON array."""
    lines = [line for line in log.splitlines() if line and line != "------------"]
    if not lines:
        raise ValueError("missing Rust file receipt")
    header, *lines = lines
    identity = f'{title} ("{path}")'
    prefix = f"Skipping {identity}: client topology not compatible with test "
    if header == f'Skipping deserializing "{path}"' or header.startswith(prefix):
        if lines or not success:
            raise ValueError("conflicting Rust file skip")
        reason = ("driver skip_files" if header.startswith("Skipping deserializing")
                  else header.removeprefix(prefix))
        # Only the unmet requirements belong in the report. The driver
        # also prints the entire current getParameter response.
        if ", actual Document(" in reason:
            reason = reason.split(", actual Document(", 1)[0] + ")"
        if not reason:
            raise ValueError("empty Rust file skip")
        return [dict(case, status="skipped", reason=reason) for case in selected]
    if header != "Running tests from " + identity or not lines or len(lines) > len(selected):
        raise ValueError(f"unexpected Rust receipts for {file['path']}")
    rows = []
    for case, line in zip(selected, lines):
        description = case["description"]
        skip = f"Skipping test case {description}: "
        if line.startswith(skip) and line.removeprefix(skip):
            rows.append(dict(case, status="skipped", reason=line.removeprefix(skip)))
        elif line == f"Executing {description}":
            rows.append(dict(case, status="passed"))
        else:
            raise ValueError(f"unexpected Rust case receipt {line!r}")
    if success:
        if len(rows) != len(selected):
            raise ValueError("incomplete Rust execution")
    else:
        # In test_runner.rs the next iteration starts only after event checks,
        # failpoint cleanup and outcome assertions. The interrupted iteration
        # itself must never count as a pass.
        if rows[-1]["status"] != "passed":
            raise ValueError("Rust failure outside a running case")
        rows[-1]["status"] = "failed"
    return rows


def _diagnostic(stderr):
    # Preserve the panic location and assertion, omitting raw BSON dumps.
    message = stderr.split("panicked at ", 1)[-1].split("note: run with", 1)[0]
    message = re.split(r"server[ _]response: Some\(RawDocumentBuf", message, maxsplit=1)[0]
    return " ".join(message.split())[:650]


def _verdict(file, selected, path, title, log, code, stdout, stderr):
    runner = file["runner"]
    if code == 0:
        expected = f"test {runner} ... ok"
        if (stdout.splitlines().count(expected) != 1 or
                stdout.splitlines().count("running 1 test") != 1 or
                not re.search(r"^test result: ok\. 1 passed; 0 failed; 0 ignored;", stdout, re.M) or
                "panicked at " in stderr or "failed disabling failpoint:" in stderr):
            raise ValueError("Rust libtest did not confirm a clean run of the requested test")
    elif code is not None and (code != 101 or f"test {runner} ... FAILED" not in stdout.splitlines()
                               or "panicked at " not in stderr):
        raise ValueError(f"unexpected Rust test process status {code}")
    rows = _receipts(file, selected, path, title, log, code == 0)
    if code != 0:
        rows[-1]["reason"] = "runner timeout" if code is None else _diagnostic(stderr)
    return rows


def invoke(tools, file, seeds, only=None):
    source, binary, _, _ = tools
    manifest = source / "driver"
    path = manifest / ".." / "spec" / file["path"]
    raw = path.read_bytes()
    if hashlib.sha256(raw).hexdigest() != file["sha256"]:
        raise ValueError(f"changed Rust test input {path}")
    title = json.loads(raw)["description"]
    selected = file["cases"]
    # The upstream default URI can be overridden by several unrelated CI
    # variables. Supply a clean environment with only our disposable seeds.
    # One Tokio worker per native test process avoids a race between
    # background pool work and multi-thread runtime shutdown.
    env = {"PATH": os.environ["PATH"], "CARGO_MANIFEST_DIR": str(manifest),
           "MONGODB_URI": f"mongodb://{','.join(seeds)}/?replicaSet={replica.SET_NAME}",
           "TEST_FILE": path.name, "TOKIO_WORKER_THREADS": "1"}
    if only is not None:
        # TEST_DESCRIPTION is a case-insensitive substring, not an exact name.
        desc = selected[only]["description"]
        env["TEST_DESCRIPTION"] = desc
        selected = [case for case in selected if desc.lower() in case["description"].lower()]
    command = [binary, "--exact", file["runner"], "--test-threads=1", "--nocapture"]
    with tempfile.NamedTemporaryFile() as receipt:
        env["LOG_UNCAPTURED"] = receipt.name
        try:
            result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=180)
            code, stdout, stderr = result.returncode, result.stdout, result.stderr
        except subprocess.TimeoutExpired as error:
            code, stdout, stderr = None, "", (error.stderr or b"").decode(errors="replace")
        log = receipt.read().decode()
    try:
        return _verdict(file, selected, path, title, log, code, stdout, stderr)
    except ValueError as error:
        raise ValueError(f"{file['path']}: {error} ({_diagnostic(stderr)})") from error


def _run_file(tools, file, get_seeds, reset):
    remaining = {case["index"]: case for case in file["cases"]}
    results = {}
    calls = []
    while remaining:
        # Normally one invocation runs the entire file. A panic stops libtest.
        # Resume only the missing cases using the upstream description filter.
        index = next(iter(remaining))
        only = index if calls else None
        try:
            rows = invoke(tools, file, get_seeds(), only)
        except ValueError as error:
            reset()
            for i, case in remaining.items():
                results[i] = dict(case, status="blocked", reason=str(error))
            break
        calls.append({"filterIndex": only, "receipts": len(rows)})
        for row in rows:
            i = row["index"]
            if i in results:
                if row["status"] != results[i]["status"]:
                    results[i] = dict(row, status="failed", reason="inconsistent results under substring filter")
                continue
            results[i] = row
            del remaining[i]
        if rows[-1]["status"] == "failed":
            # A panic or timeout can leave sessions, locks and failpoints behind.
            reset()
        if index in remaining:
            results[index] = dict(remaining.pop(index), status="blocked",
                                  reason="an earlier failure also matches TEST_DESCRIPTION")
    file["cases"] = [results[i] for i in range(len(results))]
    file["invocations"] = calls


def _worker(tools, queue, start, bootstrap, worker):
    groups = []
    with ExitStack() as stack:
        seeds = []

        def reset():
            stack.close()
            seeds.clear()

        def get_seeds():
            if not seeds:
                directory = stack.enter_context(tempfile.TemporaryDirectory(prefix="mako-rust-spec-"))
                group = stack.enter_context(voter_target.Group("durable", start, Path(directory)))
                proof = bootstrap(group)
                primary = group.roles["primary"]
                groups.append({"id": f"{worker}.{len(groups)}", "bootstrap": proof, "primary": primary})
                seeds.extend(group.addresses)
                seeds.insert(0, seeds.pop(primary))
            file.setdefault("groups", []).append(groups[-1]["id"])
            return seeds

        while True:
            try:
                file = queue.get_nowait()
            except Empty:
                return groups
            _run_file(tools, file, get_seeds, reset)
            failed = [c for c in file["cases"] if c["status"] in ("failed", "blocked")]
            if failed:
                print(f"Rust {file['path']} {len(failed)} problems, first {failed[0]['reason']}", flush=True)
            # This test changes the primary. Retire its group even on success.
            if file["path"].endswith("/rediscover-quickly-after-step-down.json"):
                reset()


def summarize(files):
    totals = Counter(passed=0, skipped=0, failed=0, blocked=0, excluded=0, operationsInPassedCases=0)
    suites = {}
    skips = []
    for file in files:
        if file["reason"] is not None:
            totals["excluded"] += len(file["cases"])
            continue
        runner = file["runner"]
        counts = suites.setdefault(runner, Counter())
        counts["files"] += 1
        for case in file["cases"]:
            status = case["status"]
            if status not in ("passed", "skipped", "failed", "blocked"):
                raise ValueError(f"unknown Rust status {status}")
            counts[status] += 1
            totals[status] += 1
            if status == "skipped":
                skips.append([file["path"], case["index"], case["reason"]])
            if status == "passed":
                totals["operationsInPassedCases"] += case["operations"]
    digest = hashlib.sha256(json.dumps(skips, separators=(",", ":")).encode()).hexdigest()
    return {"totals": dict(totals), "suites": suites, "skipSHA256": digest}


def execute(tools, start, bootstrap, jobs):
    _, _, provenance, files = tools
    before = time.monotonic()
    queue = Queue()
    for file in sorted(files, key=lambda f: -len(f["cases"])):
        if file["reason"] is None:
            queue.put(file)
    selected = queue.qsize()
    print(f"Running {selected} Rust driver files on {jobs} independent three-voter groups", flush=True)
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        futures = [pool.submit(_worker, tools, queue, start, bootstrap, i) for i in range(jobs)]
        groups = [group for task in futures for group in task.result()]
    summary = summarize(files)
    totals = summary["totals"]
    clean = (summary["skipSHA256"] == SKIP_SHA256 and
             totals == {"passed": 1211, "operationsInPassedCases": 2780, "skipped": 511,
                        "excluded": 601, "failed": 0, "blocked": 0})
    print(f"Rust driver {totals}, skip digest {summary['skipSHA256']}", flush=True)
    if summary["skipSHA256"] != SKIP_SHA256:
        print("Rust skip list changed. Review case IDs and reasons in the report.", flush=True)
    return {**summary, "expectedSkipSHA256": SKIP_SHA256, "driver": provenance,
            "selectedFiles": selected, "inventory": files,
            "verdict": "passed" if clean else "failed", "groups": groups,
            "seconds": round(time.monotonic() - before, 3)}
