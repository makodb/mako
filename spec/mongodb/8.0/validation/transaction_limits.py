"""Verify the public 120-second deadline and record paired backoff observations."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import redirect_stdout
from dataclasses import replace
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from unittest.mock import patch

import contract
import contract_export
import driver
from mongo80 import callback_client, client_commit, replica, server_faults, transaction_backoff, transaction_timeout
from mongo80.terms import Kind, check
import run
import sources
import targets


SPEC = "1becebf27a6dac3c1cda6ad9e558bb7b6003c5a6c38185951d851769b93d65c5"
HARNESS = "00828f4937e0d5f56a60de8ab0ac324a56d2b9d1db9b271e987facbb4174d87d"
SECOND = 1000000
BEFORE = 118
AFTER = 121
PAIRS = 5
SLEEP = """
    if (program->count == 1) {
        int64_t seconds = 0;
        if (getenv("CONTRACT_BEFORE")) seconds = 118;
        if (getenv("CONTRACT_AFTER")) seconds = 121;
        if (seconds != 118 && seconds != 121) exit(2);
        struct timespec wait = {.tv_sec = seconds};
        while (nanosleep(&wait, &wait) != 0) {
            if (errno != EINTR) exit(2);
        }
    }
"""
START = """
    if (session->with_txn_timeout_ms != 0 || shortened || program.empty_document) exit(2);
    int64_t public_begin = bson_get_monotonic_time();
"""
END = """
    BSON_APPEND_INT64(out, "publicDurationUS", bson_get_monotonic_time() - public_begin);
"""


def timing_source():
    text = (driver.HOME / "driver_callback.c").read_text()
    for key, before, after in (
        ('#include "driver.h"', "#include <errno.h>\n#include <time.h>\n", ""),
        ("    program->count++;", "", SLEEP),
        ("    bool ok = mongoc_client_session_with_transaction(session, body, opts, &program, &reply, &error);",
         START, END),
    ):
        if text.count(key) != 1:
            raise ValueError("unrecognized callback observer")
        text = text.replace(key, before + key + after)
    return text


def timed_adapter(tmp):
    root = Path(tmp) / "observer"
    root.mkdir()
    for pattern in ("*.h", "*.c"):
        for f in driver.HOME.glob(pattern):
            shutil.copyfile(f, root / f.name)
    (root / "driver_callback.c").write_text(timing_source())
    with patch.object(driver, "HOME", root):
        return driver.compile_adapter(tmp, True)


def public_case(original):
    # Remove only the short fixture and its two timing fields. Keep the
    # original commands, counters, callback, errors, labels and readback.
    steps = []
    for step in original.steps:
        if "shortTransactionLimit" in step.request:
            request = dict(step.request)
            fields = dict(step.expect.fields)
            if request.pop("shortTransactionLimit") is not True:
                raise ValueError("expected the upstream timer fixture")
            del fields["limitMS"], fields["elapsedMS"]
            step = replace(step, request=request, expect=replace(step.expect, fields=fields))
        steps.append(step)
    return replace(original, steps=tuple(steps))


def measured_cases():
    callback, = (p for p in contract.compile_plans("callbacks") if p.name == "driver-txn_callback_retry_return")
    expired = contract.compile_plans("transaction-timeout")
    paired, = contract.compile_plans("transaction-backoff")
    if expired != transaction_timeout.histories() or paired != transaction_backoff.pair():
        raise ValueError("unexpected timing schedules")
    return [callback, *expired, paired]


def preamble(program):
    return server_faults.bootstrap() if program.profile == server_faults.PROFILE else replica.bootstrap()


def observe(original, binary, adapter):
    plan = public_case(original)
    jitter = transaction_backoff.selected(plan)
    native = type(plan) is server_faults.Native
    bootstrap = preamble(original)
    with tempfile.TemporaryDirectory() as work:
        with targets.Deployment("mongodb", binary, Path(work), plan.profile) as deployment:
            report = run.empty_counts()
            run.execute("mongodb", [bootstrap], deployment, report, adapter)
            if report["blocked"] or report["failures"] or report["passedSteps"] != len(bootstrap.steps):
                raise ValueError("bootstrap failed")
            if jitter:
                replies = driver.invoke(adapter, deployment.port, plan)
            else:
                uri = driver.connection_string(deployment.port, original, None)
                env = driver.adapter_env(adapter)
                for name in ("CONTRACT_BEFORE", "CONTRACT_AFTER"):
                    env.pop(name, None)
                env["CONTRACT_AFTER" if native else "CONTRACT_BEFORE"] = "1"
                output = subprocess.run([adapter, uri], env=env, input=b"".join(driver.inputs(plan)),
                                        capture_output=True, timeout=170, check=True)
                replies = driver.decode_results(output.stdout, len(plan.steps))
                replies = driver.project_observations(plan, plan.steps, replies)
            if native and not run.controls_disabled(plan, replies):
                raise ValueError("fault cleanup failed")
            bindings = {}
            rows = []
            for step, actual in zip(plan.steps, replies, strict=True):
                check(step.expect, actual, bindings)
                if step.request["api"] != callback_client.API:
                    continue
                row = {"attempts": actual["attempts"], "success": actual["success"],
                       "labels": actual["reply"].get("errorLabels", [])}
                if jitter:
                    row.update(jitter=step.request["sessionJitter"], draws=actual["draws"],
                               durationUS=int(actual["elapsedMicros"]))
                else:
                    check(Kind.POSITIVE_INT64, actual["publicDurationUS"], {})
                    row.update(waitSeconds=AFTER if native else BEFORE, durationUS=int(actual["publicDurationUS"]))
                rows.append(row)
            return rows


def metadata(cases):
    if contract.contract_id() != SPEC or contract.harness_id() != HARNESS:
        raise ValueError("use the pinned timing checkout")
    plans = [replica.bootstrap(), server_faults.bootstrap(), *cases]
    return dict(specSHA256=SPEC, harnessSHA256=HARNESS, driverArchiveSHA256=sources.C_DRIVER["sha256"],
                callbackSourceSHA256=hashlib.sha256(timing_source().encode()).hexdigest(),
                serverSHA256=targets.binary_id(targets.mongodb_binary(True)),
                histories=contract_export.verify([(None, p, ()) for p in plans]),
                order=[p.name for p in cases], steps=[len(p.steps) + len(preamble(p).steps) for p in cases])


def verify(meta, data):
    def matches(x, y):
        return json.dumps(x, sort_keys=True, allow_nan=False) == json.dumps(y, sort_keys=True, allow_nan=False)

    keys = {"deadlines", "backoff", "startUTC"}
    if set(data) != set(meta) | keys or not matches(meta, {k: data[k] for k in meta}):
        raise ValueError("wrong timing inputs")
    if datetime.fromisoformat(data["startUTC"]).tzinfo is None:
        raise ValueError("missing timezone")
    expected = (None, client_commit.TRANSIENT, client_commit.UNCERTAIN, client_commit.TRANSIENT)
    for row, label in zip(data["deadlines"], expected, strict=True):
        wait = AFTER if label else BEFORE
        us = row["durationUS"]
        if not matches(row, dict(waitSeconds=wait, durationUS=us, success=not label,
                                 attempts=1 if label else 2, labels=[label] if label else [])):
            raise ValueError("changed callback result or labels")
        if type(us) is not int or us < wait * SECOND or (not label and us >= 120 * SECOND):
            raise ValueError("inconclusive wall interval")
    if len(data["backoff"]) != PAIRS:
        raise ValueError("missing jitter pairs")
    for pair in data["backoff"]:
        for row, sample in zip(pair, (0, 1), strict=True):
            us = row["durationUS"]
            if (type(us) is not int or us <= 0 or
                    not matches(row, dict(durationUS=us, success=True, draws=13, attempts=14, labels=[], jitter=sample))):
                raise ValueError("changed jitter sample")
        if abs(pair[1]["durationUS"] - pair[0]["durationUS"] - 2300000) >= 500000:
            raise ValueError("out of range jitter difference")


def measure(cases, meta):
    data = dict(meta, startUTC=datetime.now(timezone.utc).isoformat())
    binary = targets.mongodb_binary(True)
    with tempfile.TemporaryDirectory() as app, tempfile.TemporaryDirectory() as test:
        adapter = timed_adapter(app)
        timing = driver.compile_adapter(test, True)
        with ThreadPoolExecutor(max_workers=4) as executor:
            jobs = [executor.submit(observe, p, binary, adapter) for p in cases[:-1]]
            data["backoff"] = [observe(cases[-1], binary, timing) for _ in range(PAIRS)]
            data["deadlines"] = []
            for job in jobs:
                row, = job.result()
                data["deadlines"].append(row)
    verify(meta, data)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--measure", action="store_true")
    action.add_argument("--verify", type=Path)
    args = parser.parse_args()
    with redirect_stdout(sys.stderr):
        cases = measured_cases()
        meta = metadata(cases)
        if args.measure:
            data = measure(cases, meta)
        else:
            verify(meta, json.loads(args.verify.read_text()))
    if args.measure:
        print(json.dumps(data, indent=2, sort_keys=True))
    else:
        print("Verified four deadlines and five paired retry intervals")


if __name__ == "__main__":
    main()
