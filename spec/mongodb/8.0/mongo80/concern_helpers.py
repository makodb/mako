"""Default omission, inheritance and explicit overrides in collection helpers."""

from dataclasses import replace

from . import estimated
from .atomic_client import AtomicClient
from .client import ComparedCall
from .terms import Contains, Kind, require

SUITE = "concern-helpers"
READS = ("find", "aggregate", "count", "estimate")
WRITES = ("insert_one", "insert_many", "update_one", "update_many", "replace_one",
          "delete_one", "delete_many", "find_one_and_delete", "find_one_and_replace",
          "find_one_and_update")
ROWS = [{"_id": n, "v": 0} for n in (1, 2, 3)]
LOCAL = {"level": "local"}
AVAILABLE = {"level": "available"}
ONE = {"w": 1}
MAJORITY = {"w": "majority"}


def modes(read):
    standard, other = (LOCAL, AVAILABLE) if read else (ONE, MAJORITY)
    return {"implicit": (None, None), "empty_owner": ({}, None), "empty_call": (None, {}),
            "set_owner": (standard, None), "set_call": (None, standard), "inherit": (other, None),
            "replace": (other, standard), "reset": (other, {})}


def predicate(original, field, sent, acknowledged):
    events = []
    for event in original.fields["events"]:
        cmd = event["command"]
        other = "readConcern" if field == "writeConcern" else "writeConcern"
        absent = tuple(dict.fromkeys((*cmd.absent, other)))
        if sent is None or event["name"] == "getMore":
            checked = Contains(cmd.fields, (*absent, field))
        else:
            checked = Contains({**cmd.fields, field: sent}, absent)
        events.append({**event, "command": checked})
    fields = {**original.fields, "events": events}
    if acknowledged:
        fields["acknowledged"] = True
    return Contains(fields, original.absent)


def configure(call, read, mode):
    owner, explicit = modes(read)[mode]
    field = "readConcern" if read else "writeConcern"
    req = dict(call.request)
    if owner is not None:
        if read:
            if owner:
                req["collectionReadConcern"] = owner["level"]
            else:
                req["defaultCollectionReadConcern"] = True
        else:
            req["collectionWriteConcern"] = owner
    if explicit is not None:
        req["opts"] = {**req.get("opts", {}), field: explicit}
    selected = owner if explicit is None else explicit
    sent = selected or None
    if read and mode == "reset":
        # Explicit server default overrides a non-default collection setting.
        sent = {}
    rule = "client.concern_" + ("reader" if read else "writer")
    if read and mode == "reset":
        rule = "client.concern_read_reset"
    issued = replace(call, request=req, rules=(*call.rules, rule),
                     expect=predicate(call.expect, field, sent, not read and owner is not None))
    if not read or explicit != {}:
        return issued
    if req["api"] in ("mongoc_collection_find_with_opts", "mongoc_collection_aggregate"):
        error = Contains({"domain": "command", "invalidArgument": True, "message": Kind.NONEMPTY})
        local = Contains({"success": False, "rows": [], "events": [], "error": error})
        c_rule = "client.concern_cursor_reset" if owner else "client.concern_cursor_empty"
        return ComparedCall.alongside(issued, c_rule, local)
    if owner:
        return ComparedCall.alongside(issued, "client.concern_count_reset",
                                      predicate(call.expect, field, owner, False))
    return issued


def program(method, mode):
    read = method in READS
    require((read or method in WRITES) and mode in modes(read), "concern test plan")
    c = AtomicClient(f"concern_{method}_{mode}")
    if method not in ("insert_one", "insert_many"):
        c.insert(ROWS, many=True)
    selector = {"_id": 1}
    modifier = {"$set": {"v": 1}}
    replacement = {"_id": 1, "changed": True}
    if method == "find":
        c.find({}, sort={"_id": 1}, batchSize=2)
    elif method == "aggregate":
        c.aggregate([{"$sort": {"_id": 1}}], batchSize=2)
    elif method == "count":
        c.count({"v": 0})
    elif method == "estimate":
        c.calls.append(estimated.estimate(c.collection, {}, len(c.data)))
    elif method == "insert_one":
        c.insert(ROWS[:1])
    elif method == "insert_many":
        c.insert(ROWS, many=True)
    elif method == "replace_one":
        c.update(selector, replacement, replace=True)
    elif method in ("update_one", "update_many"):
        many = method == "update_many"
        c.update({} if many else selector, modifier, many=many)
    elif method in ("delete_one", "delete_many"):
        many = method == "delete_many"
        c.delete({} if many else selector, many=many)
    elif method == "find_one_and_delete":
        c.modify("findOneAndDelete", {"filter": selector})
    elif method == "find_one_and_replace":
        c.modify("findOneAndReplace", {"filter": selector, "replacement": replacement, "returnDocument": "After"})
    else:
        c.modify("findOneAndUpdate", {"filter": selector, "update": modifier, "returnDocument": "After"})
    c.calls[-1] = configure(c.calls[-1], read, mode)
    if not read:
        c.find({}, sort={"_id": 1})
    return c.finish()


def clients():
    for method in (*READS, *WRITES):
        for mode in modes(method in READS):
            yield program(method, mode)
