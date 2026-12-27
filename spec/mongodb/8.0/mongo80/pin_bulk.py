"""Single-model bulk failures under an existing transaction and router pin."""

from copy import deepcopy

from . import bulk_client, collection_bulk as group
from .client import Call, event
from .terms import Contains, Kind, Long, require


CLIENT = "client.router_client_bulk"
GROUP = "client.router_collection_bulk"
HANDLE = "client.router_bulk_session"


def local(c, api, args=None, **result):
    request = {"api": api, **(args or {})}
    out = Contains({"events": [], **result}, ("error", "message", "invalidArgument"))
    c.calls.append(Call((HANDLE,), None, request, out))


def batch(c, args):
    require(set(args) == {"requests"} and len(args["requests"]) == 1, "one collection bulk model")
    item, = args["requests"]
    name, = item
    data = item[name]
    match = data.get("filter")
    if name == "insertOne":
        require(set(data) == {"document"} and "_id" in data["document"], "identified insert")
        method, op = "insert", data["document"]
        append = {"document": op}
    elif name == "updateOne":
        require(set(data) == {"filter", "update"}, "single update")
        method = "update_one"
        op = {"q": match, "u": data["update"], "multi": False, "upsert": False}
        append = {"selector": match, "document": data["update"]}
    else:
        require(name == "deleteOne" and set(data) == {"filter"}, "single delete")
        method, op, append = "remove_one", {"q": match, "limit": 1}, {"selector": match}
    command = group.METHODS[method]
    local(c, group.CREATE, {"collection": c.collection, "opts": {}, "useSession": True}, created=True)
    local(c, group.PREFIX + method + "_with_opts", {"opts": {}, **append}, queued=True)
    cmd = {command: c.collection, group.ARRAYS[command]: [op], "ordered": True}
    return Call((GROUP,), command, {"api": group.PREFIX + "execute"}, Contains({"events": [event(cmd)]}))


def client(c, args):
    payload = deepcopy(args)
    require(set(payload) == {"models"} and len(payload["models"]) == 1, "one client bulk model")
    item, = payload["models"]
    require(set(item) == {"insertOne"} and item["insertOne"]["namespace"] == "database0.collection0",
            "one published client bulk namespace")
    ns = "contract." + c.collection
    item["insertOne"]["namespace"] = ns
    call, _ = bulk_client.execute({ns: deepcopy(c.data)}, payload)
    return call


def result(step, fields, error, reply, lost):
    if step.command == "bulkWrite":
        exception = Contains({"topLevelError": True, "invalidArgument": False, "errorReply": reply,
                              "writeErrors": {}, "writeConcernErrors": {}, **error})
        return Contains({**fields, "success": False, "exception": exception}, ("result",)), CLIENT
    details = {**fields, "server": Long(0), "reply": reply, "invalidArgument": False, **error}
    if lost:
        details.update(domain="other", code=Kind.POSITIVE)
    return Contains(details, ("error",)), GROUP


def destroy(c):
    local(c, group.PREFIX + "destroy")
