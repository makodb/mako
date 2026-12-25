"""Session tests 4 through 6 on client, database and collection commands."""

from . import session_methods
from .client import Call
from .session_client import SessionClient
from .terms import Bind, Contains, DifferentFrom, Kind, Long, Number, Ref, ok, require, same_pattern


SUITE = "session-commands"
PREFIX = "driver-session_command_"
PAIR = "client.session_command_pair"
COMMANDS = ("raw_read", "raw_write", "read", "write", "read_write")
OWNERS = ("client", "database", "collection")
DB = "contract"


def api_name(owner, method):
    require(owner in OWNERS and method in COMMANDS, "command helper")
    prefix = "" if method.startswith("raw_") else method + "_"
    return "mongoc_" + owner + "_" + prefix + "command_with_opts"


def body(c, method, index):
    if method in ("read", "raw_read"):
        row = {"name": c.collection, "type": "collection"}
        cmd = {"listCollections": 1, "filter": {"name": c.collection}, "nameOnly": True}
        return cmd, ok(cursor=Contains({"id": Long(0), "firstBatch": [row]}))
    if method in ("write", "raw_write"):
        cmd = {"delete": c.collection, "deletes": [{"q": {"_id": index}, "limit": 1}]}
        c.data.pop(index)
        return cmd, ok(n=Number(1, True))
    output = c.collection + "_out_" + str(index)
    cmd = {"aggregate": c.collection, "cursor": {}, "pipeline": [{"$out": output}]}
    return cmd, ok(cursor=Contains({"id": Long(0), "firstBatch": []}))


def submit(c, owner, method, index):
    command, reply = body(c, method, index)
    api = api_name(owner, method)
    request = {"methodCommand": True, "api": api, "database": DB, "collection": c.collection, "command": command}
    handle = Ref(c.active.name, Kind.UUID4)
    if index == 1:
        request["opts"] = {"sessionId": session_methods.OPTION}
    value = handle if index == 1 else Bind("methodImplicit", DifferentFrom(handle))
    args = Contains({**command, "lsid": {"id": value}}, ("sessionId", "txnNumber", "autocommit"))
    name = next(iter(command))
    event = {"name": name, "database": DB, "command": args}
    expect = Contains({"events": [event], "success": True, "reply": reply}, ("error",))
    call = Call((PAIR, "client.monitor"), name, request, expect)
    c.calls.append(call)
    return call


def history(owner, method):
    c = SessionClient("session_command_" + owner + "_" + method)
    c.insert([{"_id": 1}, {"_id": 2}], many=True)
    session_methods.begin(c)
    explicit = submit(c, owner, method, 1)
    submit(c, owner, method, 2)
    c.calls.append(session_methods.rejected(explicit, True))
    c.end()
    c.calls.append(session_methods.rejected(explicit, False))
    c.find({}, sort={"_id": 1})
    if method == "read_write":
        original = c.collection
        for i in (1, 2):
            c.collection = original + "_out_" + str(i)
            c.find({}, sort={"_id": 1})
    return session_methods.finish(c.finish(), PAIR)


def histories():
    for owner in OWNERS:
        for method in COMMANDS:
            yield history(owner, method)


def registered(plan):
    for owner in OWNERS:
        for method in COMMANDS:
            if plan.name == PREFIX + owner + "_" + method:
                return same_pattern(history(owner, method), plan)
    return False
