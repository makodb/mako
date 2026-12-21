"""Retryability and error channels of one client-level bulkWrite command."""

from copy import deepcopy
from dataclasses import replace

from . import bulk, bulk_client
from .client import Client
from .retry_writes import DATABASE, attempt
from .terms import Bag, Contains, Kind, Labels, Long, Number, ok, require


NETWORK = "client-bulkWrite-clientErrors"
SERVER = "client-bulkWrite-serverErrors"
SUITES = NETWORK, SERVER
RETRY = "client.bulk_retry"
TOP = "client.bulk_retry_top"
CONCERN = "client.bulk_retry_ack"
RULES = frozenset((RETRY, TOP, CONCERN))
LABEL = "RetryableWriteError"
ACK = {"code": 91, "errmsg": "Replication is being shut down"}
REJECT = {"ok": 0, "code": 189, "errmsg": "injected role change", "errorLabels": [LABEL]}


def schedule(row):
    fault = row["fault"]
    count = fault["mode"]["times"]
    data = fault["data"]
    require(type(count) is int and count in (1, 2)
            and fault == {"configureFailPoint": "failCommand", "mode": {"times": count}, "data": data}
            and data["failCommands"] == ["bulkWrite"], "bounded client bulk fault")
    if row["suite"] == NETWORK:
        require(data == {"failCommands": ["bulkWrite"], "closeConnection": True}, "lost bulk request")
        return ["close"] * count
    require(count == 1 and len(data) == 3 and data["errorLabels"] == [LABEL], "labeled error")
    if "errorCode" in data:
        require(data["errorCode"] == REJECT["code"], "role change")
        return [{"error": deepcopy(REJECT)}]
    require(data["writeConcernError"] == ACK, "labeled write concern")
    return [{"append": {"writeConcernError": deepcopy(ACK), "errorLabels": [LABEL]}}]


def receipt(data, command):
    _, counts, items = bulk.transition({0: data}, 1, command["ops"], True, set())
    require(counts["nErrors"] == 0, "successful underlying writes")
    cursor = Contains({"id": Long(0), "ns": "admin.$cmd.bulkWrite",
                       "firstBatch": [] if command["errorsOnly"] else Bag(items)})
    return ok(cursor=cursor, **{key: Number(value, True) for key, value in counts.items()})


def exception(network):
    labels = Labels((LABEL,))
    detail = {"domain": "other", "streamSocket": True, "code": Kind.POSITIVE,
              "errorReply": Contains({"errorLabels": labels})} if network else {
                  "domain": "server", "code": REJECT["code"], "errorReply": Contains({**REJECT, "errorLabels": labels})}
    return Contains({"topLevelError": True, "message": Kind.NONEMPTY, "invalidArgument": False,
                     "writeErrors": {}, "writeConcernErrors": {}, **detail})


def compile_program(row):
    require(row["suite"] in SUITES and type(row["retryWrites"]) is bool, "client bulk configuration")
    group = "network" if row["suite"] == NETWORK else "server"
    c = Client(f"published_retry_client_{group}_{row['testIndex']}")
    c.insert(deepcopy(row["documents"]), many=True)
    ns = "contract." + c.collection
    args = deepcopy(row["arguments"])
    require(set(args) <= {"models", "verboseResults"} and 1 <= len(args["models"]) <= 4, "single ordered group")
    for item in args["models"]:
        op, = item.values()
        require(op["namespace"] == DATABASE + ".coll0", "one known namespace")
        op["namespace"] = ns
    step, state = bulk_client.execute({ns: c.data}, args)
    require(step.expect.fields["success"], "valid bulk models")
    event, = step.expect.fields["events"]
    command = event["command"].fields
    eligible = row["retryWrites"] and not any(op.get("multi") for op in command["ops"])
    actions = schedule(row)
    events = [attempt(event, numbered=eligible)]
    if eligible:
        events.append(attempt(event, True))
    require(len(actions) <= len(events), "eligible retry required")
    appended = type(actions[0]) is dict and "append" in actions[0]
    received = [receipt(c.data, command)] if appended else []
    request = {**step.request, "writeFaults": actions}
    success = len(actions) < len(events)
    fields = {"events": events, "writeFaultsApplied": actions, "lostWriteReplies": received, "success": success}
    if success or appended:
        c.data = state[ns]
        fields["result"] = step.expect.fields["result"]
        absent = ("exception",)
        rules = (*step.rules, RETRY)
        if appended:
            rules += (CONCERN,)
        if not success:
            issue = {"code": ACK["code"], "message": ACK["errmsg"], "details": {}}
            fields["exception"] = {"topLevelError": False, "writeErrors": {}, "writeConcernErrors": {"0": issue}}
            absent = ()
    else:
        fields["exception"] = exception(row["suite"] == NETWORK)
        absent = ("result",)
        rules = ("client.monitor", "client.bulk_models", RETRY, TOP)
    c.calls.append(replace(step, rules=rules, request=request, expect=Contains(fields, absent)))
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), profile="replica", retry_writes=row["retryWrites"])
