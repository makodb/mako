"""Administrative changes on a disposable one-member replica with little data."""

from dataclasses import dataclass, replace

from . import replica
from .model import Model
from .terms import Bind, Contains, History, Kind, Long, Number, OneOf, Ref, SourceReview, Step, TimeFloor
from .terms import fail, ok, require


WIRE = ("wire.frame", "wire.body")
OPLOG = "oplog.rs"
MIB = 1024 * 1024


@dataclass(frozen=True)
class CleanRestart(Step):
    shutdown_signal: str = "SIGTERM"
    exit_code: int = 0
    startup_mb: int | None = None


def size_reply(megabytes, scale):
    require(type(megabytes) is int and scale in (1, MIB), "integral megabyte capacity")
    return ok(ns="local.oplog.rs", capped=True, maxSize=Number(megabytes * MIB // scale, True))


def capacity(value, *, scale=MIB, rule="oplog.capacity"):
    command = {"collStats": OPLOG, "scale": scale, "$db": "local"}
    return Step((*WIRE, rule), command, size_reply(value, scale))


def resize(*, size=None, hours=None, db="admin"):
    require(size is not None or hours is not None, "supply size, retention, or both")
    require(size is None or type(size) is float and size in (989.0, 990.0, 1024.0, 1100.0), "bounded resize")
    require(hours is None or type(hours) is float and -1 <= hours <= 3, "small retention period")
    cmd = {"replSetResizeOplog": 1}
    if size is not None:
        cmd["size"] = size
    if hours is not None:
        cmd["minRetentionHours"] = hours
    rules = []
    if db != "admin":
        rules.append("oplog.admin")
    elif size is not None and size < 990:
        rules.append("oplog.minimum")
    elif hours is not None and hours < 0:
        rules.append("oplog.nonnegative")
    if rules:
        expected = fail() if db != "admin" else fail(2)
    else:
        if size is not None:
            rules.append("oplog.resize")
        if hours is not None:
            rules.append("oplog.retention")
        expected = ok()
    return Step((*WIRE, *rules), {**cmd, "$db": db}, expected)


def retention(value):
    return Step((*WIRE, "oplog.retention_status"), {"serverStatus": 1, "$db": "admin"},
                ok(oplogTruncation=Contains({"oplogMinRetentionHours": Number(value)})))


def boundary():
    change = resize(size=990.0)
    read = capacity(990)
    exact = ("oplog.edge", "oplog.inclusive")
    steps = (capacity(replica.OPLOG_MB), replace(change, rules=(*change.rules, *exact)),
             replace(read, rules=(*read.rules, *exact)), resize(size=989.0), read)
    return History("oplog_edge", steps, "replica")


def recovery(*, flush=False):
    restart = replace(replica.bootstrap().steps[1], reopen_before=True)
    target = capacity(1024, rule="oplog.reopen")
    restored = replace(target, expect=OneOf((target.expect, size_reply(replica.OPLOG_MB, MIB))),
                       review=SourceReview("oplog.persist", target.expect))
    steps = [resize(size=1024.0), capacity(1024)]
    if flush:
        steps.append(Step((*WIRE, "storage.flush"), {"fsync": 1, "$db": "admin"}, ok()))
    steps.extend((restart, restored))
    return History("oplog_flush_restart" if flush else "oplog_restart", tuple(steps), "replica")


def orderly():
    """Separate clean shutdown from persistence after forced interruption."""
    primary = replica.bootstrap().steps[1]
    for label, size in (("original", replica.OPLOG_MB), ("omitted", None), ("updated", 1024)):
        wait = CleanRestart((*primary.rules, "oplog.graceful"), primary.request, primary.expect,
                            pending=primary.pending, reopen_before=True, startup_mb=size)
        steps = (capacity(replica.OPLOG_MB), resize(size=1024.0), capacity(1024),
                 Step((*WIRE, "storage.flush"), {"fsync": 1, "$db": "admin"}, ok()),
                 wait, capacity(1024, rule="oplog.restored"), capacity(1024, scale=1, rule="oplog.restored"))
        yield History("oplog_clean_" + label, steps, "replica")


def note(marker, data, db="admin"):
    require(type(data) is dict and type(marker) in (int, str), "distinct marker and payload")
    if db != "admin":
        rule, expected = "oplog.admin", fail()
    else:
        rule, expected = "oplog.append", ok()
    return Step((*WIRE, rule), {"appendOplogNote": marker, "data": data, "$db": db}, expected)


def lookup(data, label=None, prior=None):
    request = {"find": OPLOG, "filter": {"o.msg": data["msg"]}, "$db": "local"}
    rows = []
    if label:
        kind = TimeFloor(Ref(prior)) if prior else Kind.LOGICAL_TIME
        rows.append(Contains({"op": "n", "ns": "", "o": data, "ts": Bind(label, kind, fresh=True),
                              "t": Kind.NONNEGATIVE, "wall": Kind.WALL_TIME}))
    return Step((*WIRE, "oplog.entry" if label else "oplog.absent"), request,
                ok(cursor=Contains({"id": Long(0), "ns": "local.oplog.rs", "firstBatch": rows})))


def notes():
    m = Model("oplog_notes", "unchanged", "oplog_app", profile="replica")
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "saved": True}]})
    prior = None
    for i, marker in enumerate([1, "advance"]):
        label = "tick" + str(i)
        body = {"msg": "oplog_contract_" + label, "payload": {"batch": [i, i + 1]}}
        m.steps.extend([lookup(body), note(marker, body), lookup(body, label, prior)])
        prior = label
    m.issue({"find": m.collection})
    return m.finish()


def histories():
    yield notes()
    denied = {"msg": "oplog_contract_rejected"}
    yield History("oplog_wrong_db", (note(1, denied, "contract"), lookup(denied),
                  resize(size=1024.0, db="contract"), capacity(replica.OPLOG_MB)), "replica")
    yield History("oplog_size", (capacity(replica.OPLOG_MB), resize(size=1024.0),
                  capacity(1024), capacity(1024, scale=1), resize(size=989.0),
                  capacity(1024), resize(size=1100.0), capacity(1100)), "replica")
    yield boundary()
    yield History("oplog_hours", (resize(hours=1.5), retention(1.5), resize(hours=-0.25),
                  retention(1.5), resize(hours=2.0, size=1024.0), retention(2.0),
                  capacity(1024), resize(hours=0.0), capacity(1024)), "replica")


def clients():
    yield replica.simple_admin("oplog", "client.oplog", (
        note(1, {"msg": "driver_note"}), resize(hours=1.5, size=1024.0), retention(1.5)))
