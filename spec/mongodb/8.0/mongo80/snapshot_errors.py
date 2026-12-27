"""A server rejection must follow a monitored command and leave the data intact."""

from copy import deepcopy
from dataclasses import replace

from . import apm, stable_client
from .atomic_client import AtomicClient
from .client import Call, Client, ClientHistory, event
from .session_client import SessionClient
from .terms import Bind, Contains, Kind, Long, Number, Ref, ok, require


STANDALONE = "snapshot-sessions-not-supported-server-error"
UNSUPPORTED = "snapshot-sessions-unsupported-ops"
PREFIX = "sessions/unified/"
SINGLE = ("find", "aggregate", "distinct")
REPLICA = ("insertOne", "insertMany", "deleteOne", "updateOne", "findOneAndUpdate",
           "listDatabases", "listCollections", "listIndexes", "runCommand")
CATALOG = {
    "listDatabases": ("mongoc_client_find_databases_with_opts", "admin"),
    "listCollections": ("mongoc_database_find_collections_with_opts", "contract"),
    "listIndexes": ("mongoc_collection_find_indexes_with_opts", "contract"),
    "runCommand": ("mongoc_database_command_with_opts", "contract"),
}
RULE = "client.snapshot_rejection"


def shape(c, method, args):
    """Use a private copy for command construction. No candidate write is committed."""
    target = deepcopy(c)
    if method == "find":
        require(args == {"filter": {}}, "published empty filter")
        target.find(args["filter"])
    elif method == "aggregate":
        require(args == {"pipeline": []}, "published empty pipeline")
        target.aggregate(args["pipeline"])
    elif method == "distinct":
        require(args == {"fieldName": "x", "filter": {}}, "published distinct")
        body = {"distinct": c.collection, "key": args["fieldName"], "query": args["filter"]}
        target.call("read_command_with_opts", {"command": body}, (), [body])
    elif method == "insertOne":
        require(set(args) == {"document"}, "insert document")
        target.insert([args["document"]])
    elif method == "insertMany":
        require(set(args) == {"documents"}, "insert batch")
        target.insert(args["documents"], many=True)
    elif method == "deleteOne":
        require(set(args) == {"filter"}, "delete selector")
        target.delete(args["filter"])
    elif method == "updateOne":
        require(set(args) == {"filter", "update"}, "update inputs")
        target.update(args["filter"], args["update"])
    elif method == "findOneAndUpdate":
        AtomicClient.modify(target, method, args)
    else:
        api, database = CATALOG[method]
        request = {"api": api, "collection": c.collection, "database": database, "useSession": True}
        if method == "runCommand":
            require(args == {"commandName": "listCollections", "command": {"listCollections": 1}},
                    "one private listCollections command")
            body = request["command"] = args["command"]
        else:
            require(not args, "no catalog options")
            body = {method: c.collection if method == "listIndexes" else 1}
        started = event({**body, "lsid": {"id": c.active}}, ("txnNumber",))
        return request, {**started, "database": database}
    step = target.calls[-1]
    started, = step.expect.fields["events"]
    return step.request, started


def rejected(c, method, args):
    request, started = shape(c, method, args)
    cmd = started["command"]
    cmd = replace(cmd, fields={**cmd.fields, "readConcern": {"level": "snapshot"}})
    started = {**started, "command": cmd}
    reply = Contains({"ok": Number(0), "code": Bind("snapshotCode", Kind.POSITIVE), "errmsg": Kind.NONEMPTY})
    issue = Contains({"domain": "server", "code": Ref("snapshotCode"), "message": Kind.NONEMPTY})
    expect = Contains({"events": [started], "success": False, "error": issue})
    step = Call((RULE, "client.explicit", "client.monitor"), started["name"], request, expect)
    return apm.observe(stable_client.annotate(step, None), 2, reply, failure=issue)


def program(item):
    require(set(item) == {"suite", "testIndex", "documents", "method", "arguments"}
            and item["suite"] in (STANDALONE, UNSUPPORTED), "published snapshot rejection inputs")
    method = item["method"]
    standalone = item["suite"] == STANDALONE
    methods = SINGLE if standalone else REPLICA
    require(type(item["testIndex"]) is int and method in methods and item["testIndex"] == methods.index(method),
            "snapshot rejection profile")
    args = dict(item["arguments"])
    require(args.pop("session", None) == "session0", "one explicit session")
    name = "snapshot_reject_" + method
    c = SessionClient(name)
    client = Client(name)
    require(len(item["documents"]) == 1, "one initial document")
    client.insert(item["documents"])
    initial = stable_client.annotate(client.calls[-1], None)
    before = apm.observe(initial, 1, ok(n=Number(1, True)))
    c.data = deepcopy(client.data)
    c.start(snapshot=True)
    c.calls.append(rejected(c, method, args))
    c.end()
    client.find({}, sort={"_id": 1})
    read = stable_client.annotate(client.calls[-1], None)
    cursor = Contains({"id": Long(0), "ns": "contract." + c.collection, "firstBatch": read.expect.fields["rows"]})
    after = apm.observe(read, 3, ok(cursor=cursor))
    return ClientHistory("driver-" + name, (*apm.start(), before, *c.calls, after),
                         "standalone" if standalone else "replica")
