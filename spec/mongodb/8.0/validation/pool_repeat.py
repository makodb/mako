"""Verify or repeat the MongoDB 8.0.38 pool observation at the stated revision."""

import argparse
from collections import Counter
from contextlib import redirect_stdout
from datetime import datetime, timezone
import json
from pathlib import Path
import sys

import contract
import contract_export
import pool_observations
from mongo80 import pool_recovery


REVISION = "7b71156746a20578ba09e7b9e704b4298bddbe91"
N = 10


def identity(plan):
    digest = contract_export.verify([(None, plan, ())])[plan.name]
    spec, harness = contract.contract_id(), contract.harness_id()
    if (spec != "a4a0cce8876fef40ea922610affd0b6f59fd327a0a0678f4e69045082957446c"
            or harness != "94814a2a5480b56c8da0c6ba921f6cd5d5b9f1272495eafe4547f9637c61e39b"):
        raise ValueError(f"run with the source and harness from {REVISION}")
    return {"revision": REVISION, "specSHA256": spec, "harnessSHA256": harness, "historySHA256": digest,
            "history": plan.name, "suite": "pool-faults"}


def verify(plan, data):
    samples = data.get("samples")
    if (type(samples) is not list or len(samples) != N or data != {**identity(plan), "samples": samples}):
        raise ValueError("wrong revision, plan, harness or repeat count")
    previous = None
    deltas = Counter()
    for sample in samples:
        if set(sample) != {"startUTC", "passed", "recoveryCounts"} or type(sample["passed"]) is not bool:
            raise ValueError("invalid sample")
        moment = datetime.fromisoformat(sample["startUTC"])
        if moment.tzinfo != timezone.utc or (previous is not None and moment <= previous):
            raise ValueError("expected increasing UTC timestamps")
        previous = moment
        counts = sample["recoveryCounts"]
        pool_observations.validate(plan.steps[0], plan.name, counts, mismatch=not sample["passed"])
        deltas[counts["end"] - counts["start"]] += 1
    return dict(sorted(deltas.items()))


def repeat(plan):
    import pool_target
    import run
    import targets

    data = {**identity(plan), "samples": []}
    binary = targets.mongodb_binary(True)
    pool_target.prepare(True)
    for _ in range(N):
        report = run.empty_counts()
        start = datetime.now(timezone.utc).isoformat()
        run.run_group("mongodb", binary, plan.profile, [plan], report, None)
        if report["blocked"] or report["passedSteps"] + len(report["failures"]) != 1:
            raise ValueError("incomplete execution")
        if report["failures"]:
            failure, = report["failures"]
            if failure["type"] != "pool-counter-mismatch":
                raise ValueError(failure)
            counts = failure["recoveryCounts"]
        else:
            counts, = report["recoveryCounts"]
        data["samples"].append({"startUTC": start, "passed": not report["failures"], "recoveryCounts": counts})
    verify(plan, data)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--verify", type=Path, help="check an existing sample file offline")
    mode.add_argument("--repeat", action="store_true", help="run ten fresh local deployments")
    args = parser.parse_args()
    plan = pool_recovery.compile_program("hello-network-error", 1)
    if args.verify:
        print("Server entry deltas and frequencies", verify(plan, json.loads(args.verify.read_text())))
    else:
        with redirect_stdout(sys.stderr):
            data = repeat(plan)
        print(json.dumps(data, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
