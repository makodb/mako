"""Published collection batches and labeled write errors on a replica set."""

from copy import deepcopy
from dataclasses import replace

from . import collection_bulk as bulk, retry_writes as single
from .client import Client, event
from .terms import Bind, Contains, Kind, Labels, Long, Number, Ref, ok, require


BULK = "bulkWrite"
CONCERN = "bulkWrite-serverErrors"
INSERT = "insertOne-serverErrors"
NONE = "insertOne-noWritesPerformedError"
SUITES = (BULK, CONCERN, INSERT, NONE)
GROUP = "client.retry_groups"
STOP = "client.retry_group_stop"
ACK = "client.retry_ack"
NO_WRITES = "client.retry_none"
RULES = frozenset((GROUP, STOP, ACK, NO_WRITES))
LABEL = "RetryableWriteError"
NOT_SENT = "NoWritesPerformed"
EMPTY = "no-writes-performed-collection"


def fault_reply(fault):
    data = fault["data"]
    times = fault["mode"]["times"]
    require(fault == {"configureFailPoint": "failCommand", "mode": {"times": times}, "data": data}
            and data["failCommands"] == ["insert"], "insert failCommand fixture")
    if "writeConcernError" in data:
        error = data["writeConcernError"]
        require(times == 1 and len(data) == 3 and data["errorLabels"] == [LABEL]
                and error == {"code": 91, "errmsg": "Replication is being shut down"},
                "one retryable acknowledgment error")
        return {"append": {"writeConcernError": error, "errorLabels": [LABEL]}}
    require(times == 2 and len(data) == 3 and data["errorLabels"] == [NOT_SENT, LABEL]
            and data["errorCode"] == 64, "two no-write errors")
    return {"error": {"ok": 0, "code": 64, "errmsg": "injected write failure", "errorLabels": [NOT_SENT, LABEL]}}


def insert(row):
    c = Client("published_retry_" + ("ack" if row["suite"] == INSERT else "none"))
    doc = row["arguments"]["document"]
    action = fault_reply(row["fault"])
    if row["suite"] == INSERT:
        require("append" in action and row["documents"], "acknowledged insert setup")
        c.insert(deepcopy(row["documents"]), many=True)
        c.insert([doc])
        call = c.calls[-1]
        sent, = call.expect.fields["events"]
        results = {**call.expect.fields, "lostWriteReplies": [single.receipt("insert", call.expect.fields["reply"])]}
        steps = [action]
        results.update(events=[single.attempt(sent), single.attempt(sent, True)], writeFaultsApplied=steps)
        c.calls[-1] = replace(call, rules=(*call.rules, ACK), request={**call.request, "writeFaults": steps},
                              expect=Contains(results, call.expect.absent))
    else:
        require("error" in action and not row["documents"] and "_id" not in doc, "two failures and an implicit id")
        actions = [action, action]
        events = []
        for retry in (False, True):
            identifier = Ref("inserted", Kind.OBJECT_ID) if retry else Bind("inserted", Kind.OBJECT_ID)
            cmd = {"insert": c.collection, "documents": [{"_id": identifier, **doc}]}
            events.append(single.attempt(event(cmd), retry))
        c.call("insert_one", {"document": doc, "writeFaults": actions}, (NO_WRITES,),
               [events[0]["command"].fields], success=False, writeFaultsApplied=actions, lostWriteReplies=[],
               error=Contains({"domain": "server", "code": 64, "message": Kind.NONEMPTY}),
               reply=Contains({"errorLabels": Labels((NOT_SENT, LABEL))}, ("insertedId",)))
        call = c.calls[-1]
        c.calls[-1] = replace(call, expect=Contains({**call.expect.fields, "events": events}))
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica", retry_writes=True)


def group_info(start):
    name = start["name"]
    ops = start["command"].fields[bulk.ARRAYS[name]]
    enabled = name == "insert" or all(not op["multi"] if name == "update" else op["limit"] == 1 for op in ops)
    return enabled, len(ops)


def schedule(fault, starts):
    """Project the published interruption on a bounded sequence of whole commands."""
    if not fault:
        require(all(not group_info(start)[0] for start in starts), "uninterrupted multi-write controls")
        return [[] for _ in starts]
    if fault["configureFailPoint"] == "failCommand":
        action = fault_reply(fault)
        require("append" in action and starts[0]["name"] == "insert", "first batch acknowledgment")
        return [[action]] + [[] for _ in starts[1:]]
    require(fault["configureFailPoint"] == "onPrimaryTransactionalWrite", "transactional statement fault")
    mode, before = fault["mode"], "data" in fault
    require(not before or fault["data"] == {"failBeforeCommitExceptionCode": 1}, "precommit failure")
    key, = mode
    budget = mode[key]
    require(type(budget) is int and 1 <= budget <= 7 and key in ("times", "skip"), "bounded batch fault")
    portions = []
    for start in starts:
        enabled, size = group_info(start)
        if not enabled or key == "times" and not budget:
            portions.append([])
        elif key == "skip" and budget >= size:
            portions.append([])
            budget -= size
        elif before:
            require(size == 1 and (budget == 0 if key == "skip" else budget <= 2), "single statement loss")
            remaining = 2 if key == "skip" else budget
            portions.append(["close"] * remaining)
            budget = 0
            if remaining == 2:
                break
        else:
            # Each affected command loses one complete reply. Internal per-statement
            # interruption remains a partial claim and does not feed another attempt.
            portions.append(["lose"])
            if key == "skip":
                require(start is starts[-1] and budget == size - 1, "last statement of the final group")
                budget = 0
            else:
                budget -= 1
    require(budget == 0 and any(portions), "unused write fault")
    return portions


def build(row):
    args = row["arguments"]
    require(set(args) <= {"ordered", "requests"}, "bounded collection batch")
    b = bulk.CollectionBulk("retry_" + row["suite"].split("-")[0].lower() + "_" + str(row["testIndex"])
                            + ("_ack" if row["suite"] == CONCERN else ""), ordered=args.get("ordered", True))
    seed = Client(b.name)
    seed.insert(deepcopy(row["documents"]), many=True)
    b.data = seed.data
    b.calls.extend(seed.calls)
    for req in args["requests"]:
        (method, operands), = req.items()
        opts = dict(operands)
        selector = opts.pop("filter", None)
        doc = opts.pop({"insertOne": "document", "replaceOne": "replacement"}.get(method, "update"), None)
        require(not opts or method == "updateOne" and opts == {"upsert": True}, "bounded model options")
        b.append(bulk.ACTIONS[method], selector, doc, opts)
    require(len(b.operations) == len(args["requests"]), "all models queued")
    trace = []
    return b.submit(trace=trace), trace


def batch(row):
    plan, trace = build(row)
    calls = list(plan.steps)
    index, = (i for i, call in enumerate(calls) if call.request["api"] == bulk.PREFIX + "execute")
    call = calls[index]
    fields = dict(call.expect.fields)
    require("error" in call.expect.absent and "code" not in fields and not fields["reply"].fields["writeErrors"],
            "logical batch success")
    starts = fields["events"]
    portions = schedule(row.get("fault"), starts)
    actions, events, receipts, prior = [], [], [], []
    failure = False
    for i, section in enumerate(portions):
        sent = starts[i]
        enabled, _ = group_info(sent)
        suffix = str(i)
        events.append(single.attempt(sent, numbered=enabled, suffix=suffix, prior=prior))
        if section:
            require(enabled, "interrupt only an eligible command")
            events.append(single.attempt(sent, True, suffix=suffix, prior=prior))
            if section[0] != "close":
                result = trace[i][0]
                receipts.append(ok(**{k: result[k] for k in ("n", "nModified", "upserted") if k in result}))
            actions.append(section[0])
        failure = len(section) == 2
        actions.append(section[1] if failure else "send")
        if enabled:
            prior.append((Ref("writeSession" + suffix, Kind.UUID4), Ref("writeNumber" + suffix)))
    request = dict(call.request)
    fields["events"] = events
    if "fault" in row:
        request["writeFaults"] = actions
        fields.update(writeFaultsApplied=actions, lostWriteReplies=receipts)
    rules = (*call.rules, GROUP)
    if row["suite"] == CONCERN:
        rules += (ACK,)
    absent = call.expect.absent
    if failure:
        require(row["arguments"]["ordered"], "ordered failure stops the batch")
        if len(portions) == 1:
            totals, inserted = dict.fromkeys(bulk.COUNTS.values(), 0), []
            state = {doc["_id"]: doc for doc in row["documents"]}
        else:
            _, totals, inserted, state = trace[len(portions) - 2]
        reply = {**totals, "writeErrors": [], "errorLabels": Labels((LABEL,))}
        if inserted:
            reply["upserted"] = inserted
        absent = ("error",)
        fields.update(server=Long(0), message=Kind.NONEMPTY, code=Kind.POSITIVE,
                      reply=Contains(reply, ("writeConcernErrors",) + (() if inserted else ("upserted",))))
        reader = Client("prefix")
        reader.collection = calls[-1].request["collection"]
        reader.data = state
        reader.find({}, sort={"_id": 1})
        calls[-1] = reader.calls[-1]
        rules += (STOP,)
    calls[index] = replace(call, request=request, expect=Contains(fields, absent), rules=rules)
    return replace(plan, name="driver-published_" + plan.name.removeprefix("driver-cb_"),
                   steps=tuple(calls), profile="replica", retry_writes=True)


def compile_program(row):
    require(row["suite"] in SUITES, "unknown retry suite")
    if row["suite"] in (INSERT, NONE):
        require(row["operation"] == "insertOne", "single insert")
        return insert(row)
    require(row["operation"] == BULK and (row["suite"] == CONCERN) == (
        row.get("fault", {}).get("configureFailPoint") == "failCommand"), "collection bulk fixture")
    return batch(row)
