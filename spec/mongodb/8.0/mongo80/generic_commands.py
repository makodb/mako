"""Generic database commands and their cursor continuations in the driver specification."""

from . import fail_points, replica, server_faults, server_retries, server_routers
from .driver_helpers import Program
from .pool_events import Check
from .terms import Bind, Contains, Distance, IfPresent, Kind, Long, Ref, ok

SUITE = "generic-commands"
ROOT = "drivers/run-command/tests/unified/"
DATABASE = "db"
COLLECTION = "collection"
ROWS = [{"_id": i, "x": i * 11} for i in range(1, 6)]
COMMANDS = ("implicit", "gossip", "explicit", "nearest", "standalone", "primary",
            "default_read", "default_write", "network", "transaction", "stable")
CURSORS = ("metadata", "missing", "implicit", "explicit", "exhaust", "close", "batch", "time", "comment", "tail")


def command(name, index):
    standalone = name == "standalone"
    profile = fail_points.PROFILE if standalone else server_faults.PROFILE
    db = {"default_read": "dbWithRC", "default_write": "dbWithWC", "stable": "dbWithStableApi"}.get(name, DATABASE)
    req = {"api": "mongoc_database_command_with_opts", "genericProbe": True, "database": db, "command": {"ping": 1}}
    out = {"success": True, "unchanged": True, "replies": [ok()]}
    txn = name in ("transaction", "snapshot")
    fields = {"$db": db, "lsid": {"id": Kind.UUID4}}
    absent = ["$readPreference", "txnNumber", "autocommit", "startTransaction", "readConcern", "writeConcern"]
    if name in ("explicit", "transaction", "snapshot"):
        req["session"] = "session"
        out["explicit"] = {"id": Bind("session", Kind.UUID4)}
        fields["lsid"] = {"id": Ref("session", Kind.UUID4)}
    if name in ("nearest", "standalone", "primary"):
        req["mode"] = "primary" if name == "primary" else "nearest"
        if name == "nearest":
            absent.remove("$readPreference")
            fields["$readPreference"] = {"mode": "nearest"}
    if name in ("default_read", "body_read"):
        req["readDefault"] = "local"
        req["command"] = {"aggregate": COLLECTION, "pipeline": [], "cursor": {}}
        if name == "body_read":
            absent.remove("readConcern")
            req["command"]["readConcern"] = {"level": "majority"}
        out["replies"] = [ok(cursor=Contains({"firstBatch": [], "id": Long(0)}))]
    if name in ("default_write", "body_write") or txn:
        docs = [{"foo": "transaction" if txn else "bar"}]
        req["command"] = {"insert": COLLECTION, "documents": docs, "ordered": True}
        out.update(stored=docs, replies=[ok(n=1, insertedId=IfPresent(1))])
        if not txn:
            req["writeDefault"] = 0
        if name == "body_write":
            absent.remove("writeConcern")
            req["command"]["writeConcern"] = {"w": "majority"}
    if name == "network":
        req.update(install=server_retries.fail("ping", closeConnection=True), off=server_faults.OFF)
        out.update(success=False, socket=True, entries=1)
        del out["replies"]
    if txn:
        req["transaction"] = True
        out["transactionReply"] = ok()
        absent = ["$readPreference", "readConcern", "writeConcern"]
        fields.update(txnNumber=Long(1), autocommit=False, startTransaction=True)
        if name == "snapshot":
            req["transactionRead"] = "snapshot"
            fields["readConcern"] = {"level": "snapshot"}
            absent.remove("readConcern")
    if name == "stable":
        req["serverApi"] = {"version": "1", "strict": True}
        fields.update(apiVersion="1", apiStrict=True, apiDeprecationErrors=IfPresent(False))
    cmd = next(iter(req["command"]))
    events = [{"name": cmd, "database": db, "command": Contains({**req["command"], **fields}, tuple(absent))}]
    if name == "gossip":
        req["repeat"] = True
        out.update(replies=[ok(), ok()], firstUnchanged=True)
        events.append({"name": cmd, "database": db, "command": Contains(
            {**req["command"], **fields, "$clusterTime": Contains({"clusterTime": Kind.LOGICAL_TIME})}, tuple(absent))})
    if txn:
        commit = {"commitTransaction": 1, "$db": "admin", "lsid": fields["lsid"],
                  "txnNumber": Long(1), "autocommit": False}
        events.append({"name": "commitTransaction", "database": "admin", "command":
                       Contains(commit, ("startTransaction", "readConcern", "writeConcern"))})
    out["events"] = events
    step = Check(cmd, req, ("client.generic_" + name,), Contains(out))
    return Program("generic_command_" + name, (step,), profile, SUITE, index)


def commands():
    return [command(name, i) for i, name in enumerate((*COMMANDS, "body_read", "body_write", "snapshot"))]


def cursor(name, index):
    profile = fail_points.PROFILE
    req = {"observer": "node", "genericCommand": True, "database": DATABASE, "seed": ROWS,
           "command": {"find": COLLECTION, "batchSize": 2}, "options": {}}
    out = {"unchanged": True, "result": "ok"}
    if name == "metadata":
        profile = server_routers.PROFILE
        req.update(command={"checkMetadataConsistency": 1}, sharded=True)
    elif name in ("missing", "deadline"):
        req.update(command={"ping": 1})
        if name == "missing":
            out.update(result="client")
        else:
            req.update(options={"timeoutMS": 8000}, single=True)
            out.update(ok=1)
    elif name in ("exhaust", "close"):
        profile = replica.BALANCED
        req.update(balanced=True, closeEarly=name == "close")
        if name == "exhaust":
            req["more"] = {"batchSize": 2}
        out.update(available=True, checkouts=[1, 0],
                   pool=["connectionReady", "connectionCheckedOut", "connectionCheckedIn"])
    elif name in ("batch", "comment", "time", "mutable"):
        req["command"]["batchSize"] = 1
        if name == "batch":
            req["more"] = {"batchSize": 5}
        elif name == "time":
            req["command"]["maxTimeMS"] = 200
            req["more"] = {"maxTimeMS": 300}
            del out["result"]  # The published case constrains events and ignores the result or error.
        elif name == "comment":
            req["command"]["comment"] = {"hello": "find"}
            req["more"] = {"comment": {"hello": "getMore"}}
        else:
            req.update(more={"comment": "first", "batchSize": 2}, changeAfter=2,
                       update={"comment": "second", "batchSize": 5})
    elif name == "tail":
        req.update(command={"find": "cappedCollection", "tailable": True}, options={"tailable": True},
                   capped={"name": "cappedCollection", "options": {"capped": True, "size": 4096, "max": 3},
                           "documents": ROWS[:2]}, more={"batchSize": 2})
        out.update(rows=[*ROWS[:2], None], closedAfterEmpty=False)
    elif name in ("lifetime", "iteration"):
        req["options"] = {"timeoutMS": 8000, "timeoutMode": "cursorLifetime" if name == "lifetime" else "iteration"}
    elif name in ("nearest", "nearest_string"):
        profile = server_faults.PROFILE
        req.update(options={"readPreference": "nearest"}, replica=replica.SET_NAME,
                   preferenceObject=name == "nearest")
    if name in ("explicit", "exhaust"):
        req["session"] = "session"
    cmd = next(iter(req["command"]))
    events = []
    if name == "tail":
        for op in ("drop", "create", "insert"):
            events.append(Contains({"name": op, "db": DATABASE, "command": Contains({op: "cappedCollection"})}))

    def event(operation, fields, absent=()):
        facts = {"name": operation, "db": DATABASE, "session": True, "server": True,
                 "command": Contains({**fields, "$db": DATABASE}, tuple(absent))}
        if profile == replica.BALANCED:
            facts["pinned"] = True
        if operation in ("getMore", "killCursors"):
            facts["link"] = True
        return Contains(facts)

    initial = dict(req["command"])
    if name in ("deadline", "lifetime"):
        initial["maxTimeMS"] = Distance(1, 8000)
    if name in ("nearest", "nearest_string"):
        initial["$readPreference"] = {"mode": "nearest"}
    events.append(event(cmd, initial, ("maxTimeMS",) if name == "iteration" else ()))
    if cmd == "find":
        collection = req["command"]["find"]
        sizes = {"exhaust": [2, 2, 1], "close": [2], "tail": [2, 0], "mutable": [1, 2, 2],
                 "time": [1, None]}.get(name, [req["command"].get("batchSize", 2)])
        if len(sizes) == 1 and name != "close":
            sizes.append(len(ROWS) - sizes[0])
        for i in range(1, len(sizes)):
            more = req["update"] if "update" in req and i > 1 else req.get("more", {})
            absent = ("maxTimeMS",) if name in ("lifetime", "iteration") else ()
            events.append(event("getMore", {"collection": collection, **more}, absent))
        if name in ("close", "tail"):
            events.append(event("killCursors", {"killCursors": collection}))
        elif name != "time":
            out.update(rows=ROWS, ended=[False] * len(ROWS) if "session" in req else
                       [False] * sum(sizes[:-1]) + [True] * sizes[-1])
        if name != "time":
            # With unread buffered rows verify the kill, session and check-in directly.
            if name == "close":
                out.update(killed=True, rows=[])
            else:
                out["closed"] = True
            out.update(sessionEnded="session" not in req,
                       batches=[{"namespace": f"{DATABASE}.{collection}", "size": size,
                                 "exhausted": i == len(sizes) - 1 and name not in ("close", "tail")}
                                for i, size in enumerate(sizes)])
    out["initialPair" if name == "time" else "events"] = events
    step = Check(cmd, req, ("client.command_cursor_" + name,), Contains(out))
    return Program("generic_cursor_" + name, (step,), profile, SUITE, index)


def cursors():
    extra = ("mutable", "nearest", "deadline", "lifetime", "iteration", "nearest_string")
    return [cursor(name, i) for i, name in enumerate((*CURSORS, *extra))]


def histories():
    return [*commands(), *cursors()]
