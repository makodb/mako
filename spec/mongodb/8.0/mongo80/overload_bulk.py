"""Single-insert overload failures at the collection and client bulk APIs."""

from copy import deepcopy
from dataclasses import replace

from . import bulk_client, collection_bulk, retry_writes
from .terms import Contains, Kind, Labels, Long, require


CLIENT = "client.overload_bulk"
COLLECTION = "client.overload_group"
NAMES = ("clientBulkWrite", "bulkWrite")


def compile_batch(c, row, schedule, notifications, rules):
    name, args = row["operation"], deepcopy(row["arguments"])
    enabled = row["options"].get("retryWrites", True)
    client = name == "clientBulkWrite"
    rule = CLIENT if client else COLLECTION
    ns = "contract." + c.collection
    initial = deepcopy(c.data)
    # Every nonempty fixture is interrupted before any insert can execute.
    require(not initial or row["fault"]["mode"] == "alwaysOn", "no unmodelled write effects")
    if client:
        require(row["scope"] == "client" and set(args) == {"models"}, "client insert group")
        item, = args["models"]
        op = item["insertOne"]
        require(op["namespace"] == "retryable-writes-tests.coll", "reviewed bulk namespace")
        op["namespace"] = ns
        step, state = bulk_client.execute({ns: {}}, args)
        after = state[ns]
        trailing = []
    else:
        require(row["scope"] == "collection" and set(args) == {"requests"}, "collection insert group")
        item, = args["requests"]
        require(list(item) == ["insertOne"] and list(item["insertOne"]) == ["document"], "one insert")
        batch = collection_bulk.CollectionBulk(c.name)
        require(batch.collection == c.collection, "one mapped namespace")
        batch.append("insert", doc=item["insertOne"]["document"], opts={})
        calls = list(batch.submit().steps)
        index, = (i for i, s in enumerate(calls) if s.request["api"] == collection_bulk.PREFIX + "execute")
        c.calls.extend(calls[:index])
        step = calls[index]
        after = batch.data
        trailing = calls[index + 1:-1]  # The caller performs readback even after errors.
    source, = step.expect.fields["events"]
    actions, success = schedule(row["fault"], step.command, enabled)
    events = [retry_writes.attempt(source, i != 0, numbered=enabled)
              for i in range(len(actions) + int(success))]
    req = {**step.request, "observeAttempts": True, "overloadFaults": actions}
    checks = {"events": events, "attemptEvents": notifications(events, actions), "overloadApplied": actions}
    if success:
        outcome = Contains({**step.expect.fields, **checks}, step.expect.absent)
        base = step.rules
        c.data = after
    else:
        error = actions[-1]["error"]
        detail = {"domain": "server", "code": error["code"], "message": Kind.NONEMPTY}
        if client:
            exc = Contains({**detail, "topLevelError": True, "errorReply": Contains(error),
                            "writeErrors": {}, "writeConcernErrors": {}})
            outcome = Contains({**checks, "success": False, "exception": exc}, ("result",))
        else:
            reply = Contains({**dict.fromkeys(collection_bulk.COUNTS.values(), 0), "writeErrors": [],
                              "errorLabels": Labels(tuple(error["errorLabels"]))}, ("writeConcernErrors", "upserted"))
            outcome = Contains({**checks, **detail, "server": Long(0), "reply": reply})
        base = ("client.monitor",)
        c.data = initial
    c.calls.append(replace(step, request=req, expect=outcome, rules=(*base, *rules, rule)))
    c.calls.extend(trailing)
