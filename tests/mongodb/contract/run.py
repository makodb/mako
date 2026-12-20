"""One target, a precompiled plan and a verdict with no reusable replies."""

from collections import Counter
from contextlib import ExitStack
from datetime import datetime, timezone
import json
from pathlib import Path
import tempfile
import time
import uuid

import contract
import driver
from mongo80.terms import Violation, check
from sources import CACHE
import targets
import wire


def record(report):
    path = CACHE / "reports" / report["target"] / f"{uuid.uuid4().hex}.json"
    path.parent.mkdir(exist_ok=True, parents=True)
    with path.open("x") as f:
        json.dump(report, f, indent=2, sort_keys=True)
        f.write("\n")
    print(f"Report {path}", flush=True)


def execute(target, plans, deployment, report, adapter):
    passed = Counter()
    failures = report["failures"]
    for plan in plans:
        env = {}
        step = plan.steps[0]
        index = 0
        try:
            if "api" in step.request:
                observations = driver.observe(adapter, deployment.port, plan.steps)
                for index, (step, actual) in enumerate(zip(plan.steps, observations, strict=True), 1):
                    check(step.expect, actual, env, "libmongoc")
                    passed.update(step.rules)
                    report["passedSteps"] += 1
            else:
                with ExitStack() as sockets:
                    connection = sockets.enter_context(wire.connect(deployment.port))
                    for index, step in enumerate(plan.steps, 1):
                        if step.reopen_before:
                            sockets.close()
                            deployment.reopen()
                            env.clear()
                            connection = sockets.enter_context(wire.connect(deployment.port))
                        wire.exchange(connection, index, step, env)
                        passed.update(step.rules)
                        report["passedSteps"] += 1
            report["passedHistories"] += 1
        except (Violation, OSError, ValueError) as error:
            failure = {"history": plan.name, "step": index, "command": step.command,
                       "obligations": list(step.rules), "reason": str(error)[:600],
                       "type": "violation" if isinstance(error, Violation) else "adapter-or-transport"}
            failures.append(failure)
            print(f"{target} {plan.name} step {index} {step.command} {error}", flush=True)
    report["passingWitnesses"] = dict(passed)


def run(args):
    plans = contract.compile_plans(args.suite)
    version = contract.contract_id()
    if args.case:
        plans = [h for h in plans if h.name == args.case]
    if not plans:
        raise ValueError(f"no such history {args.case}")
    excluded = []
    if args.target == "memory":
        excluded = [p.name for p in plans if any(getattr(s, "reopen_before", False) for s in p.steps)]
        plans = [p for p in plans if p.name not in excluded]
        if not plans:
            raise ValueError("recovery histories require a persistent target")
    binary = targets.binary_for(args.target, args.offline)
    report = {
        "target": args.target, "suite": args.suite, "binarySHA256": targets.binary_id(binary),
        "specSHA256": version, "timeUTC": datetime.now(timezone.utc).isoformat(),
        "histories": len(plans), "steps": sum(len(h.steps) for h in plans),
        "passedHistories": 0, "passedSteps": 0, "failures": [], "inapplicable": excluded,
    }
    with tempfile.TemporaryDirectory(prefix="mongo-contract-") as tmp, \
            tempfile.TemporaryDirectory(prefix="mongo-driver-") as tools:
        adapter = None
        if any("api" in h.steps[0].request for h in plans):
            adapter = driver.compile_adapter(tools, args.offline)
            report["driverSHA256"] = targets.binary_id(adapter)
        start = time.monotonic()
        with targets.Deployment(args.target, binary, Path(tmp)) as deployment:
            execute(args.target, plans, deployment, report, adapter)
    report["secondsIncludingStartup"] = round(time.monotonic() - start, 3)
    if version != contract.contract_id():
        raise RuntimeError("specification changed during the run")
    print(f"{args.target} {report['passedHistories']}/{len(plans)} histories, "
          f"{report['passedSteps']}/{report['steps']} steps in {report['secondsIncludingStartup']} s")
    record(report)
    if report["failures"]:
        raise SystemExit(1)
