"""Authenticated retry windows from the two pinned handshakeError suites."""

from dataclasses import replace

from . import pool_events, replica
from .terms import Bag, Number, require

SUITE = "authenticated-retries"
PROFILE = replica.AUTH_REPLICA
INIT = replica.SETUPS[PROFILE]
READ = "retryable_reads/unified/handshakeError"
WRITE = "retryable_writes/unified/handshakeError"
NETWORK = "client.fault_auth_network"
SHUTDOWN = "client.fault_auth_shutdown"
CHECKOUT = "connectionCheckOutStartedEvent"
START, PASS, FAIL = "commandStartedEvent", "commandSucceededEvent", "commandFailedEvent"
EVENTS = [CHECKOUT, START, PASS, FAIL]
CLIENT, DB, COLL = "client", "database", "collection"
NAMES = {READ: "retryable-reads-handshake-tests", WRITE: "retryable-writes-handshake-tests"}
APP = {READ: "retryableReadHandshakeTest", WRITE: "retryableWriteHandshakeTest"}
DOCS = [{"_id": n, "x": 11 * n} for n in (1, 2, 3)]
BULK = {"_id": 8, "x": 88}
LOOKUP = {"filter": {}}
PIPE = {"pipeline": []}
CHANGE = {"$set": {"x": 22}}
OPERATIONS = {
    READ: (
        (CLIENT, "listDatabases", "listDatabases", LOOKUP),
        (CLIENT, "listDatabaseNames", "listDatabases", None),
        (CLIENT, "createChangeStream", "aggregate", PIPE),
        (DB, "aggregate", "aggregate", {"pipeline": [{"$listLocalSessions": {}}, {"$limit": 1}]}),
        (DB, "listCollections", "listCollections", LOOKUP),
        (DB, "listCollectionNames", "listCollections", LOOKUP),
        (DB, "createChangeStream", "aggregate", PIPE),
        (COLL, "aggregate", "aggregate", PIPE),
        (COLL, "countDocuments", "aggregate", LOOKUP),
        (COLL, "estimatedDocumentCount", "count", None),
        (COLL, "distinct", "distinct", {"fieldName": "x", **LOOKUP}),
        (COLL, "find", "find", LOOKUP),
        (COLL, "findOne", "find", LOOKUP),
        (COLL, "listIndexes", "listIndexes", None),
        (COLL, "listIndexNames", "listIndexes", None),
        (COLL, "createChangeStream", "aggregate", PIPE),
    ),
    WRITE: (
        (CLIENT, "clientBulkWrite", "bulkWrite",
         {"models": [{"insertOne": {"namespace": NAMES[WRITE] + ".coll", "document": BULK}}]}),
        (COLL, "insertOne", "insert", {"document": DOCS[1]}),
        (COLL, "insertMany", "insert", {"documents": [DOCS[1]]}),
        (COLL, "deleteOne", "delete", LOOKUP),
        (COLL, "replaceOne", "update", {**LOOKUP, "replacement": {"x": 22}}),
        (COLL, "updateOne", "update", {**LOOKUP, "update": CHANGE}),
        (COLL, "findOneAndDelete", "findAndModify", LOOKUP),
        (COLL, "findOneAndReplace", "findAndModify", {**LOOKUP, "replacement": {"x": 22}}),
        (COLL, "findOneAndUpdate", "findAndModify", {**LOOKUP, "update": CHANGE}),
        (COLL, "bulkWrite", "insert", {"requests": [{"insertOne": {"document": DOCS[1]}}]}),
    ),
}


def bootstrap():
    return replace(replica.secure_bootstrap(), name=INIT, profile=PROFILE)


def initial(suite):
    return DOCS if suite == READ else DOCS[:1]


def resulting(suite, op):
    if suite == READ:
        return DOCS
    if op == "clientBulkWrite":
        return [DOCS[0], BULK]
    if op in ("insertOne", "insertMany", "bulkWrite"):
        return DOCS[:2]
    if op in ("deleteOne", "findOneAndDelete"):
        return []
    return [{"_id": 1, "x": 22}]


def operation(suite, index):
    require(type(index) is int and 0 <= index < 2 * len(OPERATIONS[suite]), "handshake index")
    scope, name, command, args = OPERATIONS[suite][index // 2]
    op = {"name": name, "object": scope}
    if args is not None:
        op["arguments"] = args
    if name == "createChangeStream":
        op["saveResultAsEntity"] = "changeStream"
    return op, command


def sequences(db, command):
    cmap = [{CHECKOUT: {}} for _ in range(4)]
    calls = [{START: {"command": {"ping": 1}, "databaseName": db}},
             {FAIL: {"commandName": "ping"}}, {START: {"commandName": command}},
             {PASS: {"commandName": command}}]
    return cmap, calls


def program(suite, index, *, shutdown=False):
    # Both published titles actually supply closeConnection. A second,
    # independent family exercises the documented server error code.
    require(type(shutdown) is bool and (not shutdown or not index % 2), "one shutdown control per operation")
    op, cmd = operation(suite, index)
    db = NAMES[suite]
    fault = {"errorCode": 91} if shutdown else {"closeConnection": True}
    if shutdown and suite == WRITE:
        fault["errorLabels"] = ["RetryableWriteError"]
    data = {"failCommands": ["ping", "saslContinue"], **fault, "appName": APP[suite]}
    timing = {"serverSelectionTimeoutMS": 30000}
    if shutdown:
        timing["heartbeatFrequencyMS"] = 1000
    req = {"database": db, "collection": "coll", "initial": initial(suite),
           "appName": APP[suite], "observe": EVENTS, "timing": timing,
           "control": {"configureFailPoint": "failCommand", "mode": {"times": 2}, "data": data},
           "ping": {"ping": 1}, "operation": op,
           "disable": {"configureFailPoint": "failCommand", "mode": "off"}}
    cmap, events = sequences(db, cmd)
    expect = {"enabled": True, "pingError": 91 if shutdown else "network", "success": True,
              "disabled": True, "faults": Number(2, True), "checkout": cmap, "events": events,
              "after": Bag(resulting(suite, op["name"]))}
    kind = "shutdown" if shutdown else "published"
    name = f"auth-retry-{kind}-{suite.split('/')[0]}-{index}"
    step = pool_events.Check(cmd, req, (SHUTDOWN if shutdown else NETWORK,), expect)
    return pool_events.Program(name, (step,), PROFILE, suite, index)


def published():
    return [program(s, i) for s, cases in OPERATIONS.items() for i in range(2 * len(cases))]


def histories():
    return published() + [program(s, 2 * i, shutdown=True)
                          for s, cases in OPERATIONS.items() for i in range(len(cases))]
