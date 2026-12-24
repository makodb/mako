"""One wrong BSON type at a time in shared read and clock metadata."""

from dataclasses import replace

from . import replica, request_metadata as shared
from .declared_catalog import rejected
from .option_pairs import monitored
from .terms import History, Number, ok


SUITE = "declaration-metadata"
PREFIX = "typed_metadata_"
CLOCK = ("$clusterTime", "$clusterTime.clusterTime", "$clusterTime.signature",
         "$clusterTime.signature.hash", "$clusterTime.signature.keyId")
FLAGS = ("$_allowTransactionTableSnapshot", "$_waitLastStableRecoveryTimestamp")
KEY = "clientOperationKey"
HEDGE = "$readPreference.hedge.enabled"


def name(path):
    return PREFIX + path.replace("$", "").replace(".", "_")


def clocks():
    for path in CLOCK:
        label = name(path)
        base = shared.clocks("replica", db=label)
        seed, read = base.steps
        bad = rejected(read, path, "declaration.clock_type")
        if path.endswith(".hash"):
            # The signature hash itself has a generic binary declaration.
            bad.request["$clusterTime"]["signature"]["hash"] = "wrong"
        plain = shared.wire(label, "find.read", *shared.reading(label))
        yield replace(base, steps=(seed, bad, plain, read))


def terms():
    for command in ("find", "getMore"):
        label = name(command + "_term")
        base = shared.await_data(db=label)
        steps = list(base.steps)
        i = next(i for i, step in enumerate(steps) if step.command == command)
        steps.insert(i, rejected(steps[i], "term", "declaration.term_type"))
        yield replace(base, steps=tuple(steps))


def hedge():
    db = name(HEDGE)
    pref = {"mode": "nearest", "hedge": {"enabled": True}}
    body = {"count": shared.COLL, "query": {"x": {"$gt": 0}}, "$readPreference": pref}
    read = shared.wire(db, "shared.preference", body, ok(n=Number(2, True)))
    bad = rejected(read, HEDGE, "declaration.hedge_type")
    plain = shared.wire(db, "find.read", *shared.reading(db))
    return History(db, (shared.seed(db), bad, read, plain), replica.ROUTER)


def direct(path, *, driver):
    label = name(path)
    db = ("c_" if driver else "w_") + label
    cmd, rows = shared.reading(db)
    if path == KEY:
        args = {KEY: shared.KEY}
    else:
        level = {"level": "majority", path.split(".")[1]: False}
        args = {"readConcern": level, "maxTimeMS": 5000}
    read = shared.wire(db, "declaration.read_metadata", {**cmd, **args}, rows)
    bad = rejected(read, path, "declaration.metadata_type")
    plain = shared.wire(db, "find.read", cmd, rows)
    return History(label, (shared.seed(db), bad, read, plain), "replica")


def independent(plan, index):
    # A term test also needs a valid status and the original live cursor.
    return not plan.name.endswith("_term")


def histories(*, driver):
    for path in (KEY, *("readConcern." + flag for flag in FLAGS)):
        plan = direct(path, driver=driver)
        yield monitored(plan, "client.declared_metadata") if driver else plan
    if not driver:
        yield from clocks()
        yield from terms()
        yield hedge()
