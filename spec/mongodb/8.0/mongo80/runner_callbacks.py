"""Resolve the origin of transaction options separately from their effective values."""

from dataclasses import dataclass, replace

from . import callback_client, client_txn_opts as handles, stable_client
from .client import Call, Client, ClientHistory
from .terms import Contains, ok, require
from .transaction_client import TransactionClient


RULE = "client.runner_callback"
ORIGINS = ("none", "client", "session", "call")


@dataclass(frozen=True)
class Program(ClientHistory):
    client_defaults: bool = False


def start(c, origin):
    if origin != "session":
        c.start()
        return
    session = handles.Session(c.calls)
    defaults = handles.Transaction(c.calls)
    defaults.set(handles.READ, "majority")
    defaults.set(handles.WRITE, 1)
    session.install(defaults)
    defaults.destroy()
    session.start(c)
    session.destroy()


def history(origin):
    require(origin in ORIGINS, "unknown transaction settings source")
    c = TransactionClient("runner_callback_" + origin, start=False)
    create = {"create": c.collection}
    Client.call(c, "write_command_with_opts", {"command": create}, ("client.write_command",), [create], reply=ok())
    start(c, origin)
    level = {"none": None, "client": "local", "session": "majority", "call": "majority"}[origin]
    offset = len(c.calls)
    c.begin(level=level, w=1 if level else None)
    c.insert([{"_id": 1}])
    c.complete(True)
    _, body, commit = c.calls[offset:]
    del c.calls[offset:]
    insert, = body.expect.fields["events"]
    finish, = commit.expect.fields["events"]
    cmd = insert["command"]
    insert = {**insert, "command": replace(cmd, fields={**cmd.fields, "ordered": True})}
    if not level:
        cmd = finish["command"]
        fields = {k: v for k, v in cmd.fields.items() if k != "writeConcern"}
        finish = {**finish, "command": Contains(fields, (*cmd.absent, "writeConcern"))}
    # The helper performs exactly one insert on the callback's session and
    # returns control to with_transaction for the commit.
    request = {"api": callback_client.API, "collection": c.collection, "actions": ["return"], "inspectInsert": True}
    if origin == "call":
        request.update(level=level, w=1)
    expected = {"events": [insert, finish], "success": True, "attempts": 1, "sessionMatches": True,
                "reply": ok(), "insertReply": body.expect.fields["reply"]}
    c.calls.append(Call(("client.callback", "client.monitor", RULE), "insert", request, Contains(expected, ("error",))))
    c.inspect()
    c.end()
    c.find({}, sort={"_id": 1})
    plan = c.finish()
    return Program(plan.name, plan.steps, profile=plan.profile, client_defaults=origin == "client")


def histories():
    return list(stable_client.ordinary(history(origin) for origin in ORIGINS))
