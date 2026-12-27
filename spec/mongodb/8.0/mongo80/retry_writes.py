"""Retryable writes on one replica set with no client-side operation timeout."""

from copy import deepcopy
from dataclasses import replace

from .atomic_client import AtomicClient
from .terms import Bind, Contains, IfPresent, Kind, Labels, Number, Ref, WriteNumber, ok, require


PREFIX = "retryable_writes/unified/"
DATABASE = "retryable-writes-tests"
SINGLE = ("insertOne", "insertMany", "updateOne", "replaceOne", "deleteOne",
          "findOneAndUpdate", "findOneAndDelete", "findOneAndReplace")
MULTI = ("updateMany", "deleteMany")
OUTPUT = "aggregate-out-merge"
SILENT = "unacknowledged-write-concern"
SUITES = (*SINGLE, *MULTI, OUTPUT, SILENT)
ATTEMPT = "client.write_attempt"
BEFORE = "client.write_before"
AFTER = "client.write_after"
EXHAUSTED = "client.write_exhausted"
OMIT = "client.write_multi"
OUT = "client.write_out"
ZERO = "client.write_zero"
RULES = frozenset((ATTEMPT, BEFORE, AFTER, EXHAUSTED, OMIT, OUT, ZERO))


def schedule(fault):
    """Translate only the documented external effects of the test fixture."""
    require(fault["configureFailPoint"] == "onPrimaryTransactionalWrite", "unknown retry fixture")
    if fault["mode"] == "alwaysOn":
        require(len(fault) == 3 and fault["data"] == {"failBeforeCommitExceptionCode": 1},
                "permanent precommit exception")
        return ["close", "close"]  # No timeout configured, so exactly one retry is allowed.
    count = fault["mode"]["times"]
    require(type(count) is int and count in (1, 2) and fault["mode"] == {"times": count},
            "one or two transaction interruptions")
    if "data" in fault:
        require(len(fault) == 3 and fault["data"] == {"failBeforeCommitExceptionCode": 1},
                "precommit exception")
        return ["close"] * count
    require(len(fault) == 2 and count == 1, "one successful write whose response was lost")
    return ["lose"]


def attempt(event, reference=False, *, numbered=True, acknowledged=True, suffix="", prior=()):
    command = event["command"]
    fields = dict(command.fields)
    absent = [k for k in command.absent if k != "txnNumber"] + ["autocommit", "startTransaction"]

    def variable(name, kind):
        return Ref(name + suffix, kind) if reference else Bind(name + suffix, kind)

    if acknowledged:
        fields["lsid"] = {"id": variable("writeSession", Kind.UUID4)}
    else:
        absent.append("lsid")
        fields["writeConcern"] = {"w": 0}
    if numbered:
        if prior:
            current = Ref("writeSession" + suffix, Kind.UUID4)
            key = "writeNumber" + suffix
            fields["txnNumber"] = Ref(key) if reference else Bind(key, WriteNumber(current, tuple(prior)))
        else:
            fields["txnNumber"] = variable("writeNumber", Kind.TXN_NUMBER)
    else:
        absent.append("txnNumber")
    return {**event, "command": Contains(fields, tuple(absent))}


def receipt(command, reply):
    """Oblige the hidden reply independently of the result visible through C."""
    if command == "findAndModify":
        return reply
    result = reply.fields
    if command == "update":
        n = result["matchedCount"] + result["upsertedCount"]
        extra = {"nModified": Number(result["modifiedCount"], True)}
        if result["upsertedCount"]:
            extra["upserted"] = [Contains({"index": Number(0, True), "_id": result["upsertedId"]})]
        return ok(n=Number(n, True), **extra)
    key = {"insert": "insertedCount", "delete": "deletedCount"}[command]
    return ok(n=Number(result[key], True))


def transform(step, actions):
    event, = step.expect.fields["events"]
    retry = [attempt(event), attempt(event, reference=True)]
    request = {**step.request, "writeFaults": actions}
    effects = {"events": retry, "writeFaultsApplied": actions, "lostWriteReplies": []}
    rule = AFTER if actions == ["lose"] else BEFORE
    if len(actions) == 2:
        failure = Contains({"streamSocket": True, "message": Kind.NONEMPTY})
        reply = Contains({"errorLabels": Labels(("RetryableWriteError",))})
        outcome = Contains({**effects, "success": False, "error": failure, "reply": reply})
        rules = ("client.monitor", ATTEMPT, rule, EXHAUSTED)
    else:
        reply = step.expect.fields["reply"]
        if rule == AFTER:
            effects["lostWriteReplies"].append(receipt(step.command, reply))
        if step.request["api"].endswith("_insert_many"):
            ids = {str(i): d["_id"] for i, d in enumerate(request["documents"])}
            reply = Contains({**reply.fields, "insertedIds": IfPresent(ids)})
        outcome = Contains({**step.expect.fields, **effects, "reply": reply}, step.expect.absent)
        rules = (*step.rules, ATTEMPT, rule)
    return replace(step, request=request, expect=outcome, rules=rules)


def exclude(step, rule):
    event, = step.expect.fields["events"]
    silent = rule == ZERO
    event = attempt(event, numbered=False, acknowledged=not silent)
    request = dict(step.request)
    outcome = dict(step.expect.fields)
    rules = (*step.rules, rule)
    if silent:
        request["collectionWriteConcern"] = {"w": 0}
        outcome.update(acknowledged=False, reply={})
        rules = ("client.monitor", rule)
    outcome["events"] = [event]
    return replace(step, request=request, expect=Contains(outcome, step.expect.absent), rules=rules)


def operation(c, name, args):
    if name == "insertOne":
        c.insert([args["document"]])
    elif name == "insertMany":
        c.insert(args["documents"], many=True, ordered=args["ordered"])
    elif name in ("updateOne", "updateMany", "replaceOne"):
        change = args["replacement" if name == "replaceOne" else "update"]
        c.update(args["filter"], change, many=name == "updateMany", replace=name == "replaceOne",
                 upsert=args.get("upsert", False))
    elif name in ("deleteOne", "deleteMany"):
        c.delete(args["filter"], many=name == "deleteMany")
    else:
        c.modify(name, args)


def compile_program(row):
    suite, name = row["suite"], row["operation"]
    require(suite in SUITES and name == {OUTPUT: "aggregate", SILENT: "insertOne"}.get(suite, suite),
            "unknown write suite or method")
    c = AtomicClient(f"published_retry_{suite.lower().replace('-', '_')}_{row['testIndex']}")
    if row["documents"]:
        c.insert(deepcopy(row["documents"]), many=True)
    args = row["arguments"]
    if suite == OUTPUT:
        stages = args["pipeline"]
        sink = c.collection + "_sink"
        require(stages[:2] == [{"$sort": {"x": 1}}, {"$match": {"_id": {"$gt": 1}}}]
                and len(stages) == 3 and not c.data, "empty output source")
        end = stages[-1]
        require(end in ({"$out": "outCollection"}, {"$merge": {"into": "mergeCollection"}}),
                "named output collection")
        create = {"create": sink}
        c.call("write_command_with_opts", {"command": create}, ("client.write_command",), [create], reply=ok())
        last = {"$out": sink} if "$out" in end else {"$merge": {"into": sink}}
        pipeline = [*stages[:2], last]
        cmd = {"aggregate": c.collection, "pipeline": pipeline, "cursor": {}}
        c.call("aggregate", {"pipeline": pipeline, "opts": {}}, ("client.aggregate",), [cmd], rows=[])
        c.calls[-1] = exclude(c.calls[-1], OUT)
        c.collection = sink
    else:
        initial = deepcopy(c.data)
        operation(c, name, args)
        require(c.calls[-1].expect.fields["success"], "logical write must be valid")
        if suite in SINGLE:
            actions = schedule(row["fault"])
            c.calls[-1] = transform(c.calls[-1], actions)
            if len(actions) == 2:
                c.data = initial
        else:
            c.calls[-1] = exclude(c.calls[-1], ZERO if suite == SILENT else OMIT)
    require(("fault" in row) == (suite in SINGLE), "fault restricted to retryable operations")
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica", retry_writes=True)
