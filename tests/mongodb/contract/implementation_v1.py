"""Verify one compatibility executable against core V1, using only contract inputs."""

from collections import Counter
import hashlib
import json
from pathlib import Path
import unittest

import contract
import contract_export
import core_v1
from core_v1 import require
import reference_report
import rule_evidence
import run
import sources


def source_id():
    """Bind implementation evidence to the adapter code, separately from its executable."""
    root = sources.HOME.parents[2] / "crates"
    files = [root / "Cargo.toml", root / "Cargo.lock"]
    for package in root.glob("mako-mongodb*"):
        files.extend(p for p in (package / "Cargo.toml", package / "build.rs") if p.is_file())
        for directory in ("src", "examples"):
            files.extend((package / directory).rglob("*.rs"))
    digest = hashlib.sha256()
    for path in sorted(files):
        digest.update(path.relative_to(root).as_posix().encode() + b"\0")
        digest.update(hashlib.sha256(path.read_bytes()).digest())
    return digest.hexdigest()


def selection(target, plans):
    require(target in ("memory", "durable"), "expected a compatibility-layer target")
    # Only histories that physically reopen the server require the durable backend.
    skipped = [p.name for p in plans if target == "memory" and
               any(getattr(s, "reopen_before", False) for s in p.steps)]
    return [p for p in plans if p.name not in skipped], skipped


def validate(report, target, plans, skipped, index):
    require(report["target"] == target and report["suite"] == "core-v1" and report["wholeSuite"] is True,
            "expected the complete implementation selection")
    require(report["inapplicable"] == skipped and report["historySHA256"] ==
            {p.name: index["historySHA256"][p.name] for p in plans}, "changed V1 selection")
    require(report["specSHA256"] == contract.contract_id() and report["harnessSHA256"] == contract.harness_id()
            and report["implementationSHA256"] == source_id(), "stale implementation evidence")
    core_v1.clean(report, index["comparisons"], skipped=skipped)
    require(all(reference_report.SHA.fullmatch(report[k]) for k in ("binarySHA256", "driverSHA256")),
            "missing binary or adapter identity")
    runtime, = contract.local_cases()[contract.driver_runtime.SUITE]
    observers = [{k: x[k] for k in ("version", "sha256")} for x in sources.ORIGINS["poolObserver"]]
    require(report["poolObserver"] == observers, "incorrect observer identity")
    tests = unittest.defaultTestLoader.discover(str(sources.HOME))
    require(report["offlineChecks"]["tests"] == tests.countTestCases()
            and report["offlineChecks"]["modules"] == sum(bool(m.countTestCases()) for m in tests),
            "incomplete offline checks")
    # The shared checker accounts for each copy of setup, each call and
    # every comparison. It receives no observations from any other target.
    hashes = {**index["historySHA256"], **contract_export.verify([(None, runtime, ())])}
    return reference_report.audit_one((target, "core-v1"), plans, report, contract.rulebook(), hashes,
                                      credits=rule_evidence.Credits(), skipped_histories=skipped)


def audit(path, target):
    full = run.selected("core-v1", None)
    index = core_v1.verify_index(full)
    plans, skipped = selection(target, full)
    report = core_v1.read(path)
    result = validate(report, target, plans, skipped, index)
    covered = Counter()
    pending = []
    for key, item in core_v1.obligations().items():
        if set(item["histories"]).intersection(skipped):
            pending.append(key)
        else:
            covered[key.partition(".")[0]] += 1
    return {"target": target, "verdict": "memory-only" if skipped else "passed",
            "passedBehaviors": dict(covered), "pendingDurable": pending, "excludedHistories": skipped,
            "profiles": core_v1.schedule(plans), "passedSteps": result["steps"]["passed"],
            "passedHistories": result["passed"], "comparisonVerdict": result["verdict"],
            "comparisons": result["probes"], "reportSHA256": sources.digest(path.read_bytes()),
            **{k: report[k] for k in ("binarySHA256", "driverSHA256", "implementationSHA256",
                                       "specSHA256", "harnessSHA256", "driverRuntime", "offlineChecks")}}


def main(path, target):
    print(json.dumps(audit(Path(path), target), sort_keys=True, indent=2))
