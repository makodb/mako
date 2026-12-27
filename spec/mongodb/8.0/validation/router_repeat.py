"""Repeat one token-based commit on fresh mongos pairs and retain both counter windows."""

import argparse
from contextlib import redirect_stdout
from datetime import datetime, timezone
import json
from pathlib import Path
import sys
from unittest.mock import patch

import contract
import contract_export
import run
import targets
import wire
from mongo80 import commit_counts, routed_txn
from mongo80.terms import Long, Violation, check


REVISION = "098fe121ee1eadf585d1b848f0b60acb09b7d0bc"
N = 10
KEYS = ("initiated", "successful", "successfulDurationMicros")


def identity(group):
    spec, harness = contract.contract_id(), contract.harness_id()
    if (spec != "50b9f3b6902b40b68d4b1865e6122f29f773211b97a2ac979b6ef620f9e88180"
            or harness != "ff89e898c67f3d84e47c9decc468a5d31189e7c4665b5ea1262852e1c87ac2db"):
        raise ValueError(f"run with source and harness from {REVISION}")
    digests = contract_export.verify([(None, p, ()) for p in group])
    return {"revision": REVISION, "specSHA256": spec, "harnessSHA256": harness,
            "histories": digests, "categories": list(commit_counts.CATEGORIES), "counters": list(KEYS)}


def capture(reply):
    data = reply["transactions"]["commitTypes"]
    values = [data[category][key] for category in commit_counts.CATEGORIES for key in KEYS]
    if not all(type(v) is Long and v >= 0 for v in values):
        raise ValueError("expected nonnegative BSON int64 counters")
    return [int(v) for v in values]


def failures(plan, windows):
    # Replay the same formal predicates, including duration and unrelated categories.
    env, failed = {}, []
    roles = ("originalBefore", "replacementBefore", "replacementAfter", "originalAfter")
    if type(windows) is not dict or set(windows) != set(roles):
        raise ValueError("four counter windows required")
    steps = [(i, s) for i, s in enumerate(plan.steps, 1) if commit_counts.RECOVER in s.rules]
    for (index, step), role in zip(steps, roles, strict=True):
        if isinstance(step, routed_txn.SecondRouter) != role.startswith("original"):
            raise ValueError("counter window on wrong router")
        values = windows[role]
        if (type(values) is not list or len(values) != len(commit_counts.CATEGORIES) * len(KEYS)
                or not all(type(x) is int and 0 <= x < 2**63 for x in values)):
            raise ValueError("invalid commit counters")
        it = iter(values)
        data = {name: {k: Long(next(it)) for k in KEYS} for name in commit_counts.CATEGORIES}
        try:
            check(step.expect, {"ok": 1.0, "transactions": {"commitTypes": data}}, env)
        except Violation:
            failed.append(index)
    return failed


def verify(group, data):
    samples = data["samples"]
    if data != {**identity(group), "samples": samples} or type(samples) is not list or len(samples) != N:
        raise ValueError("wrong revision, histories or sample count")
    previous, passed = None, 0
    for sample in samples:
        if set(sample) != {"startUTC", "failedSteps", "windows"}:
            raise ValueError("wrong sample fields")
        instant = datetime.fromisoformat(sample["startUTC"])
        if instant.tzinfo != timezone.utc or previous is not None and instant <= previous:
            raise ValueError("expected increasing UTC timestamps")
        previous = instant
        failed = failures(group[-1], sample["windows"])
        if failed != sample["failedSteps"] or not all(type(n) is int for n in sample["failedSteps"]):
            raise ValueError("counter verdict does not match the recorded windows")
        passed += int(not failed)
    return passed


def repeat(group):
    data = {**identity(group), "samples": []}
    binary = targets.mongodb_binary(True)
    observe = wire.observe
    for _ in range(N):
        windows = {}

        def record(connection, number, step, env):
            result = observe(connection, number, step, env)
            if commit_counts.RECOVER in step.rules:
                owner = "original" if isinstance(step, routed_txn.SecondRouter) else "replacement"
                key = owner + ("After" if owner + "Before" in windows else "Before")
                if key in windows:
                    raise ValueError("unexpected additional sample")
                windows[key] = capture(result)
            return result

        report = run.empty_counts()
        start = datetime.now(timezone.utc).isoformat()
        with patch.object(wire, "observe", record):
            run.run_group("mongodb", binary, group[-1].profile, group, report, None)
        if (report["blocked"] or report["passedSteps"] + len(report["failures"]) != sum(len(p.steps) for p in group)
                or any(f["history"] != group[-1].name or f["type"] != "violation"
                       or f["command"] != "serverStatus" for f in report["failures"])):
            raise ValueError("incomplete sample or unrelated failure")
        data["samples"].append({"startUTC": start, "windows": windows,
                                "failedSteps": [f["step"] for f in report["failures"]]})
    verify(group, data)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--verify", type=Path)
    mode.add_argument("--repeat", action="store_true")
    args = parser.parse_args()
    group = [routed_txn.bootstrap(), routed_txn.recovery(True, False)]
    if args.verify:
        print("Matched all windows", verify(group, json.loads(args.verify.read_text())), "of", N)
    else:
        with redirect_stdout(sys.stderr):
            data = repeat(group)
        print(json.dumps(data, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
