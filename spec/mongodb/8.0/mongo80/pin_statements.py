"""Pre-dispatch interruptions of a second statement in a sharded transaction."""

from copy import deepcopy
from dataclasses import replace

from . import api_programs, pin_bulk, pin_faults, pinning, replica, retry_writes, routed_txn
from .atomic_client import AtomicClient
from .client import Client
from .commit_programs import replace_event
from .terms import Bind, Contains, IfPresent, Kind, Labels, Long, OneOf, Ref, require


SUITE = "mongos-pin-auto"
WRITES = ("insertOne", "insertMany", "updateOne", "updateMany", "replaceOne", "deleteOne", "deleteMany",
          "findOneAndDelete", "findOneAndUpdate", "findOneAndReplace")
READS = ("find", "aggregate", "countDocuments", "distinct", "runCommand")
BULKS = ("bulkWrite", "clientBulkWrite")
SUPPORTED = WRITES + READS + BULKS
STATEMENT = "client.router_statement"
SOCKET = "client.router_network"
COMMAND = "client.router_interrupted"
RESELECT = "client.router_abort_selection"
READ = "client.router_read_fault"
SEED = [{"_id": 1}, {"_id": 2}]


def labels(transient):
    extra = (pin_faults.UNKNOWN, "RetryableWriteError")
    if transient:
        return Labels((pin_faults.TRANSIENT,), extra)
    return IfPresent(Labels((), (pin_faults.TRANSIENT, *extra)))


def request_shape(c, name, args):
    """Use a disposable copy for construction. The fault precedes execution."""
    if name == "bulkWrite":
        return pin_bulk.batch(c, args)
    if name == "clientBulkWrite":
        return pin_bulk.client(c, args)
    preview = AtomicClient(c.name)
    preview.data = deepcopy(c.data)
    if name == "find":
        preview.find(args["filter"])
    elif name == "countDocuments":
        preview.count(args["filter"])
    elif name == "aggregate":
        preview.aggregate(args["pipeline"])
    elif name == "distinct":
        api_programs.distinct(preview, args, None)
    elif name == "runCommand":
        require(args == {"commandName": "insert", "command": {"insert": "test", "documents": [{"_id": 1}]}},
                "published generic insert only")
        command = {**args["command"], "insert": c.collection}
        preview.call("write_command_with_opts", {"command": command}, (), [command])
        call, = preview.calls
        return replace(call, request={**call.request, "api": "mongoc_database_command_with_opts",
                                      "database": "contract"})
    elif name == "insertMany":
        require(set(args) == {"documents"}, "plain insertMany")
        preview.insert(args["documents"], many=True)
    else:
        require(name in WRITES, "known write shape")
        retry_writes.operation(preview, name, args)
    step, = preview.calls
    return step


def interrupt(c, op, fault):
    step = request_shape(c, op["name"], op["arguments"])
    action = pin_faults.action(fault, step.command)
    lost = action == "close"
    transient = lost or pin_faults.TRANSIENT in action["error"].get("errorLabels", [])
    base, = step.expect.fields["events"]
    shape = base["command"]
    fields = {**shape.fields, **c._fields()}
    if op["name"] in ("insertOne", "insertMany"):
        fields["ordered"] = True
    absent = (*shape.absent, "readConcern", "writeConcern", "startTransaction", "recoveryToken")
    event = {**base, "command": Contains(fields, absent)}
    request_id = Ref("routerRequest2", Kind.INT64)
    first = {"phase": "started", "server": routed_txn.SERVER, "commandName": step.command,
             "requestId": Bind(request_id.name, request_id.kind)}
    last = {"phase": "failed", "server": routed_txn.SERVER, "commandName": step.command,
            "requestId": request_id, "failure": Kind.DOCUMENT if lost else Contains(action["error"])}
    result = {"events": [event], "routerEvents": [first, Contains(last)], "routerApplied": [action]}
    error = {"message": Kind.NONEMPTY}
    if lost:
        error["streamSocket"] = True
    else:
        error.update(domain="server", code=action["error"]["code"])
    public = Contains({"errorLabels": labels(transient)})
    request = {**step.request, "observeRouter": True, "routerFault": action}
    if op["name"] != "bulkWrite":
        request["useSession"] = True
    rules = ("client.monitor", STATEMENT, SOCKET if lost else COMMAND)
    if op["name"] in BULKS:
        outcome, rule = pin_bulk.result(step, result, error, public, lost)
        c.calls.append(replace(step, request=request, rules=(*rules, rule), expect=outcome))
        return not transient
    result.update(error=Contains(error), success=False)
    if op["name"] in ("find", "aggregate"):
        result.update(errorReply=public, rows=[])
    else:
        result.update(reply=public)
        if op["name"] == "countDocuments":
            result.update(count=Long(-1))
    if op["name"] in READS:
        rules += (READ,)
    c.calls.append(replace(step, request=request, rules=rules, expect=Contains(result)))
    return not transient


def finish(c, commit, pinned):
    require(pinned or not commit, "only abort after a transient error")
    c.terminal(commit)
    step = routed_txn.observe(c.calls[-1], 3, use=pinning.TOKEN)
    if pinned:
        c.calls[-1] = step
        return
    # An unpinned abort can select either router. The public API ignores
    # command errors. Keep the matching request and server IDs observable.
    started, ended = step.expect.fields["routerEvents"]
    route = Ref("afterRelease", Kind.POSITIVE)
    first = {**started, "server": Bind(route.name, route.kind)}
    last = {**ended.fields, "server": route}
    success = Contains(last, ("failure",))
    failure = Contains({**last, "phase": "failed", "failure": Kind.DOCUMENT})
    observations = [first, OneOf((success, failure))]
    rules = tuple(r for r in step.rules if r not in (routed_txn.PIN, "client.txn_abort")) + (RESELECT,)
    outcome = replace(step.expect, fields={**step.expect.fields, "routerEvents": observations})
    c.calls[-1] = replace(step, rules=rules, expect=outcome)


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "documents", "steps", "fault"} and row["suite"] == SUITE
            and type(row["testIndex"]) is int and 0 <= row["testIndex"] < 59 and row["documents"] == SEED,
            "published router statement program")
    begin, first, second, sample, end = row["steps"]
    require(begin == {"name": "startTransaction", "arguments": {}}
            and first == {"name": "insertOne", "arguments": {"document": {"_id": 3}}}
            and set(second) == {"name", "arguments"} and second["name"] in SUPPORTED
            and sample == {"name": pinning.SAMPLE, "arguments": {}}
            and end in ({"name": "abortTransaction", "arguments": {}},
                        {"name": "commitTransaction", "arguments": {}}), "pinned statement sequence")
    c = pinning.Pins(row)
    seed = Client(c.name)
    seed.insert(deepcopy(row["documents"]), many=True)
    c.calls.extend(seed.calls)
    c.data = seed.data
    c.begin(w=None)
    offsets = [len(c.calls) - 1]
    c.insert([first["arguments"]["document"]])
    original = c.calls[-1].expect.fields["events"][0]["command"]
    ordered = replace(original, fields={**original.fields, "ordered": True})
    c.calls[-1] = routed_txn.observe(replace_event(c.calls[-1], ordered), 1, True, token=pinning.TOKEN)
    offsets.append(len(c.calls) - 1)
    routed_txn.owner(c, True)
    pinned = interrupt(c, second, row["fault"])
    offsets.append(len(c.calls) - 1)
    if second["name"] == "bulkWrite":
        pin_bulk.destroy(c)
    routed_txn.owner(c, pinned)
    offsets.append(len(c.calls) - 1)
    commit = end["name"] == "commitTransaction"
    finish(c, commit, pinned)
    offsets.append(len(c.calls) - 1)
    routed_txn.owner(c, commit)
    c.end()
    reader = Client(c.name)
    reader.data = c.data
    reader.find({}, sort={"_id": 1})
    c.calls.extend(reader.calls)
    return replace(c.finish(), profile=replica.ROUTERS, retry_writes=True, retry_reads=True), offsets
