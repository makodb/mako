"""Supplement public C operations with individual helpers exposed by another driver."""

from dataclasses import dataclass

from . import grid_retries as grid, server_faults, server_retries
from .pool_events import Check
from .terms import Bind, Binary, Contains, Kind, Metric, Ref, ok, require

SUITE = "driver-helpers"
DOWNLOAD = "client.helper_download"
DISABLED = "client.helper_no_retry"
GRID_DB = "retryable-reads-tests"


@dataclass(frozen=True)
class Program:
    name: str
    steps: tuple[Check, ...]
    profile: str
    suite: str
    index: int


def grid_cases():
    return [c for c in grid.cases() if c.named or not c.enabled]


def download(case):
    require(case in grid_cases(), "published public download helper")
    named = case.named
    req = {"database": GRID_DB, "seed": dict(zip(("fs.files", "fs.chunks"),
           grid.documents(grid.FILES[:1]), strict=True)), "options": {} if case.enabled else {"retryReads": False}}
    req.update({"filename": grid.FIRST.filename} if named else {"id": grid.FIRST.id})
    success = case.count < 1 + int(case.enabled)
    selector = {"filename": req["filename"]} if named else {"_id": {"$eq": req["id"]}}
    metadata = {"databaseName": GRID_DB, "command": Contains({"find": "fs.files", "filter": selector})}
    started = [metadata] * (1 + int(bool(case.count) and case.enabled))
    if success:
        started.append({"databaseName": GRID_DB, "command": Contains({"find": "fs.chunks"})})
    expect = {"clients": [True] if case.enabled else [True, False], "events": started,
              "bytes": Binary(grid.FIRST.data if success else b""),
              "result": "success" if success else {"code": case.code} if case.code else "network"}
    if case.count:
        data = {"errorCode": case.code} if case.code else {"closeConnection": True}
        req.update(install=server_retries.fail("find", case.count, **data), off=server_faults.OFF)
        baseline = Bind("entries", Kind.NONNEGATIVE)
        count = Metric(Ref(baseline.name, baseline.kind), case.count)
        expect.update(install=ok(count=baseline), off=ok(count=count))
    rules = ((DOWNLOAD,) if named else ()) + (() if case.enabled else (DISABLED,))
    profile = server_faults.PROFILE if case.count else "replica"
    return Program("helper-" + case.name, (Check("find", req, rules, expect),),
                   profile, case.suite, case.index)


def histories():
    return [download(case) for case in grid_cases()]
