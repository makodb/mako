"""Measure the pinned driver's retry paths independently of public event verdicts."""

import argparse
from contextlib import redirect_stdout
from datetime import datetime, timezone
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from unittest.mock import patch

import build_driver
import contract
import contract_export
import driver
import run
import sources
import targets
from mongo80 import retry_members, retry_sequences, router_retries

REVISION = "58e6cd54d8a4f42abae4dc4acfeac847e00d045e"
SPEC = "354e7c6777882b5e5ca6a0bd9aae1e58c97fbea03e51fa11bdfa0dea524b6f67"
HARNESS = "2a0e714f85382642bd37deeae4a9a46dae6404f050bb53554102d98cf83ab1f4"
SITES = {
    "mongoc-retryable-cmd.c": {
        113: ("add", "mongoc_deprioritized_servers_add("),
        119: ("backoff", "mlib_sleep_for("),
        121: ("skip", "_mongoc_retry_backoff_generator_skip("),
        124: ("reselect", "server_description = cmd->select_retry_server("),
    },
    "mongoc-topology-description.c": {
        533: ("candidate", "if (!mongoc_deprioritized_servers_contains("),
        535: ("retained", "_mongoc_array_append_val("),
        951: ("secondaryFilter", "_mongoc_filter_deprioritized_servers("),
        1081: ("filter", "_mongoc_filter_deprioritized_servers("),
        1085: ("fallback", "return retry_without_deprioritization;"),
    },
}


def instrumented(root):
    # Reuse the validated archive, never the release build tree or its installation.
    source = sources.driver_source(root, True)
    target, install = root / "build", root / "prefix"
    commands = [
        ["cmake", "-S", source, "-B", target, "-DCMAKE_BUILD_TYPE=Debug", "-DCMAKE_C_COMPILER=gcc",
         "-DCMAKE_C_FLAGS=--coverage -O0", "-DCMAKE_SHARED_LINKER_FLAGS=--coverage",
         f"-DCMAKE_INSTALL_PREFIX={install}", "-DCMAKE_INSTALL_LIBDIR=lib",
         "-DENABLE_SHARED=ON", "-DENABLE_STATIC=OFF", "-DENABLE_TESTS=OFF",
         "-DENABLE_EXAMPLES=OFF", "-DENABLE_SASL=OFF", "-DENABLE_SSL=OPENSSL",
         "-DENABLE_CLIENT_SIDE_ENCRYPTION=OFF", "-DENABLE_ZSTD=ON",
         "-DENABLE_SNAPPY=ON", "-DENABLE_ZLIB=SYSTEM"],
        ["cmake", "--build", target, "-j", "4"],
        ["cmake", "--install", target],
    ]
    for command in commands:
        result = subprocess.run(command, capture_output=True, text=True)
        if result.returncode:
            raise RuntimeError(result.stdout[-1200:] + result.stderr[-2000:])
    notes = {}
    for name in SITES:
        notes[name], = target.rglob(name + ".gcno")
    return install, notes


def hits(notes):
    found = {}
    for name, sites in SITES.items():
        if not notes[name].with_suffix(".gcda").exists():
            found.update({key: 0 for key, _ in sites.values()})
            continue
        output = subprocess.check_output(["gcov", "-t", notes[name]], text=True)
        relevant = False
        for line in output.splitlines():
            parts = line.split(":", 2)
            if len(parts) != 3 or not parts[1].strip().isdigit():
                continue
            raw, number, source = parts
            if source.startswith("Source:"):
                relevant = source.endswith("/" + name)
            if not relevant or int(number) not in sites:
                continue
            key, prefix = sites[int(number)]
            if key in found or not source.strip().startswith(prefix):
                raise ValueError(f"unexpected coverage site {name} {number}")
            count = raw.strip().rstrip("*")
            found[key] = 0 if count in ("#####", "=====") else int(count)
    if len(found) != sum(map(len, SITES.values())):
        raise ValueError(f"missing coverage records {found}")
    return found


def identity(groups):
    group = [p for batch in groups for p in batch]
    spec, harness = contract.contract_id(), contract.harness_id()
    if spec != SPEC or harness != HARNESS:
        raise ValueError(f"run with source and harness from {REVISION}, got {spec} {harness}")
    return {"revision": REVISION, "specSHA256": spec, "harnessSHA256": harness,
            "archiveSHA256": sources.C_DRIVER["sha256"],
            "histories": contract_export.verify([(None, p, ()) for p in group]),
            "sites": {name: {k: n for n, (k, _) in v.items()} for name, v in SITES.items()},
            "steps": sum(len(p.steps) for p in group)}


def verify(groups, data):
    meta = identity(groups)
    if set(data) != set(meta) | {"startUTC", "samples", "comparisons"} or any(data[k] != v for k, v in meta.items()):
        raise ValueError("retry coverage metadata")
    if datetime.fromisoformat(data["startUTC"]).tzinfo is None:
        raise ValueError("timestamp")
    programs = [p for batch in groups for p in batch[1:]]
    if data["comparisons"] != comparisons(programs):
        raise ValueError("unexpected results of public and release checks")
    for p, sample in zip(programs, data["samples"], strict=True):
        if set(sample) != {"history", "hits"} or sample["history"] != p.name:
            raise ValueError("unexpected retry program")
        hits = sample["hits"]
        if (set(hits) != {k for sites in SITES.values() for k, _ in sites.values()}
                or any(type(x) is not int or x < 0 for x in hits.values())):
            raise ValueError("invalid counter vector")
        verify_path(p, hits)
    return len(data["samples"])


def comparisons(programs):
    return [{"history": p.name, "step": n, "primary": False, "matched": True, "rule": s.review.rule}
            for p in programs for n, s in enumerate(p.steps, 1) if getattr(s, "review", None)]


def verify_path(plan, hits):
    # The public suites define the number of attempts and which errors are
    # overloads. Measure backoff branches, never elapsed wall time.
    call, = (s for s in plan.steps if s.request.get("observeAttempts"))
    retries = len(call.expect.fields["events"]) - 1
    router = router_retries.selected(plan)
    backoff = 0
    if not router:
        for callback in call.expect.fields["attemptEvents"][1:-1:2]:
            if callback["phase"] == "failed":
                backoff += int(retry_sequences.BUSY in callback["failure"].fields["errorLabels"].required)
    retarget = retry_members.selected(plan) and retry_members.SECONDARY in call.rules
    expected = {"add": int(router or retarget), "skip": retries - backoff, "backoff": backoff, "reselect": retries,
                "secondaryFilter": int(retarget)}
    if any(hits[key] != value for key, value in expected.items()):
        raise ValueError(f"unexpected retry path for {plan.name} {hits}")
    if retarget:
        # primaryPreferred collects primary and secondary candidates
        # before dropping the one deprioritized member (C lines 426-432).
        selected = (not hits["filter"] and not hits["fallback"] and hits["retained"] > 0
                    and hits["candidate"] == hits["retained"] + 1)
    elif not router:
        selected = all(hits[k] == 0 for k in ("filter", "candidate", "retained", "fallback"))
    elif router_retries.one_seed(plan):
        # A disconnect can trigger additional topology scans. All filtered
        # lists must be empty and selection must use the fallback.
        selected = (hits["candidate"] > 0 and not hits["retained"]
                    and hits["filter"] == hits["fallback"] > 0)
    else:
        selected = (hits["filter"] > 0 and not hits["fallback"] and hits["retained"] > 0
                    and hits["candidate"] > hits["retained"])
    if not selected:
        raise ValueError(f"unexpected server selection for {plan.name} {hits}")


def measure(groups):
    data = identity(groups)
    data.update(samples=[], startUTC=datetime.now(timezone.utc).isoformat())
    with tempfile.TemporaryDirectory(dir=sources.CACHE) as tmp:
        adapter = driver.compile_adapter(tmp, True)
        prefix, notes = instrumented(Path(tmp))
        observe = driver.observe

        def measured(binary, port, plan):
            before = hits(notes)
            result = observe(binary, port, plan)
            after = hits(notes)
            counters = {k: after[k] - before[k] for k in before}
            data["samples"].append({"history": plan.name, "hits": counters})
            return result

        report = run.empty_counts()
        with patch.object(build_driver, "PREFIX", prefix), patch.object(driver, "observe", measured):
            build_driver.check_version()
            for group in groups:
                run.run_group("mongodb", targets.mongodb_binary(True), group[-1].profile, group, report, adapter)
    failed = [(f["history"], f["step"]) for f in report["failures"]]
    sites = [(s["history"], s["step"]) for s in report["sourceReviews"]]
    if (failed != sites or report["blocked"] or report["passedSteps"] + len(failed) != data["steps"]
            or any(f["type"] != "violation" or not f.get("continued") for f in report["failures"])):
        raise ValueError(f"unexpected public checks {failed} {sites}")
    data["comparisons"] = [dict(row, primary=False) for row in report["sourceReviews"]]
    verify(groups, data)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--verify", type=Path)
    mode.add_argument("--measure", action="store_true")
    args = parser.parse_args()
    groups = [run.selected(k, None) for k in ("retry-routers", "retry-sequences", "retry-members")]
    if args.verify:
        print("Verified retry coverage for", verify(groups, json.loads(args.verify.read_text())), "histories")
    else:
        with redirect_stdout(sys.stderr):
            data = measure(groups)
        print(json.dumps(data, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
