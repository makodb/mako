"""Supplemental interruption evidence for the private paired durable store.

Only the initial coordinator has a test hook. Kill the selected processes
at a verified barrier and reopen them with the ordinary server. Feed
every public operation through a locked transfer history.
"""

from datetime import datetime, timezone
from pathlib import Path
import selectors
import tempfile
import time

import contract
import contract_export
import run as runner
import targets
from mongo80 import owners, replica, routing, transfer_restart as model
from mongo80.terms import Violation


def release(proc):
    if proc.stdin.write(b"+") != 1:
        raise targets.StartupError("failed to release the commit barrier")
    proc.stdin.flush()


def wait_for_stage(proc, requested, *, after=()):
    if (requested not in model.BOUNDARIES or after != model.BOUNDARIES[:len(after)]
            or len(after) > model.BOUNDARIES.index(requested)):
        raise ValueError("unknown or out-of-order commit stage")
    seen = []
    with selectors.DefaultSelector() as selector:
        selector.register(proc.stdout, selectors.EVENT_READ)
        for stage in model.BOUNDARIES[len(after):]:
            if not selector.select(15):
                raise targets.StartupError("private coordinator did not reach the commit barrier")
            if proc.stdout.readline(64) != f"MAKO_COMMIT_BOUNDARY={stage}\n".encode("ascii"):
                raise targets.StartupError("missing or out-of-order commit barrier")
            seen.append(stage)
            if stage == requested:
                return tuple(seen)
            release(proc)
    raise targets.StartupError("missing commit barrier")


class Pair(targets.Deployment):
    def __init__(self, standard, instrumented, directory, stage):
        super().__init__("durable", standard, directory, replica.SHARDS)
        if stage not in model.BOUNDARIES or standard == instrumented:
            raise ValueError("expected a known barrier on a distinct private test binary")
        self.instrumented = instrumented
        self.requested = stage
        self.observed = ()
        self.resumed = ()

    def _config_program(self, replica_port):
        return self.instrumented if replica_port is None else self.binary

    def reopen(self, *, interrupting_commit=False):
        if not interrupting_commit or self.observed:
            raise ValueError("expected exactly one controlled interruption")
        self.observed = wait_for_stage(self.endpoint.proc, self.requested)
        super().reopen(interrupting_commit=True)

    def reopen_member(self, member):
        if member not in model.MEMBERS or self.observed:
            raise ValueError("expected one private member interruption")
        proc = self.endpoint.proc
        self.observed = wait_for_stage(proc, self.requested)
        super().reopen_member(member)
        if member == "data":
            # Only the data member died. Keep the original coordinator
            # paused until the replacement is listening on the same port.
            release(proc)
            if self.observed != model.BOUNDARIES:
                self.resumed = wait_for_stage(proc, "confirmed", after=self.observed)
                release(proc)


def check(stage, plan, observed, results, resumed=()):
    member = model.barrier_member(plan)
    expected = model.expected_after(observed, member, resumed)
    record = {"history": plan.name, "delayMS": 0, "outcome": expected}
    if member != "both":
        record["restartedMember"] = member
    if observed[-1] != stage or results != [record]:
        raise Violation(f"expected the {stage} barrier and one {expected} recovery snapshot")
    return expected


def evaluate(standard, instrumented, setup, plan, stage):
    counts = runner.empty_counts()
    record = {"history": plan.name, "requested": stage, "interrupted": model.barrier_member(plan), "passed": False}
    with tempfile.TemporaryDirectory(prefix="mongo-decision-") as tmp:
        pair = Pair(standard, instrumented, Path(tmp), stage)
        try:
            with pair:
                runner.execute("durable", [setup, plan], pair, counts, None)
            if counts["failures"] or counts["blocked"] or counts["passedHistories"] != 2:
                raise Violation("public transfer checks did not complete")
            record["outcome"] = check(stage, plan, pair.observed, counts["interruptedCommits"], pair.resumed)
            record["passed"] = True
        except (Violation, ValueError, OSError, RuntimeError) as error:
            record["reason"] = str(error)[:300]
        record.update(observed=pair.observed, resumed=pair.resumed,
                      passedSteps=counts["passedSteps"], failures=counts["failures"])
    return record


def locked_plans():
    setup = owners.bootstrap()
    cases = [model.interrupted(shard, 0, member) for member in ("both", *model.MEMBERS)
             for shard in (routing.SHARD, owners.SHARD)]
    plans = [setup, *cases]
    # compile_plans validates the complete registry before selecting this
    # suite. A single experiment cannot witness unrelated obligations.
    permitted = [*contract.compile_plans(model.SUITE), *contract.compile_plans(model.SINGLE)]
    if any(plan not in permitted for plan in plans):
        raise ValueError("commit barriers require the locked zero-delay transfers")
    hashes = contract_export.verify((None, plan, ()) for plan in plans)
    return setup, cases, hashes, contract.mandatory_reviews(plans, contract.rulebook())


def run(args):
    before = contract.contract_id(), contract.harness_id()
    setup, cases, hashes, reviews = locked_plans()
    report = {
        "target": "durable-boundaries", "suite": "commit-boundaries",
        "offlineChecks": args.offline_checks, "timeUTC": datetime.now(timezone.utc).isoformat(),
        "specSHA256": before[0], "harnessSHA256": before[1], "historySHA256": hashes,
        "mandatoryReviews": reviews, "schedules": [],
    }
    with tempfile.TemporaryDirectory(prefix="mongo-test-programs-") as tools:
        durable = targets.freeze_executable(targets.build_mako(False, args.offline), Path(tools))
        initial = targets.freeze_executable(targets.build_mako(False, args.offline, boundaries=True), Path(tools))
        report["binarySHA256"] = targets.binary_id(durable)
        report["initialCoordinatorSHA256"] = targets.binary_id(initial)
        if report["binarySHA256"] == report["initialCoordinatorSHA256"]:
            raise ValueError("expected a separate test coordinator")
        start = time.monotonic()
        for plan in cases:
            for stage in model.BOUNDARIES:
                item = evaluate(durable, initial, setup, plan, stage)
                report["schedules"].append(item)
                print(plan.name, stage, item.get("outcome", item.get("reason")), flush=True)
    if before != (contract.contract_id(), contract.harness_id()):
        raise RuntimeError("specification or harness changed during the experiment")
    report["secondsIncludingStartup"] = round(time.monotonic() - start, 3)
    passed = sum(item["passed"] for item in report["schedules"])
    total = len(cases) * len(model.BOUNDARIES)
    report["verdict"] = "failed" if passed != total else "source-review" if reviews else "passed"
    print(f"commit-boundaries {passed}/{total} schedules in {report['secondsIncludingStartup']} s")
    runner.record(report)
    if passed != total or reviews:
        raise SystemExit(1 if passed != total else 3)
