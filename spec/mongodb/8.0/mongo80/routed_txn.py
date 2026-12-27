"""Transaction ownership and opaque recovery documents on a config shard."""

from dataclasses import dataclass, replace

from . import commit_counts, replica, routing, stable_client, transactions
from .client import Client
from .commit_programs import Commits, replace_event
from .terms import Bind, Contains, Kind, Long, Ref, Step, require


TOKEN = "route.transaction_token"
SEND = "route.transaction_finish"
PIN = "client.router_pin"
OWNER = "client.router_owner"
SAVE = "client.router_token"
RELEASE = "client.router_finish"
RULES = frozenset((TOKEN, SEND, PIN, OWNER, SAVE, RELEASE))
SERVER = Ref("selectedRouter", Kind.POSITIVE)
RECOVER = "route.recover_elsewhere"
HANDOFF = "router-recovery"


@dataclass(frozen=True)
class SecondRouter(Step):
    """A fixed second endpoint of the same private cluster."""


def bootstrap():
    first = routing.bootstrap()
    extra = tuple(SecondRouter((*step.rules, "route.second"), step.request, step.expect)
                  for step in (routing.hello(), routing.listing()))
    return replace(first, name=replica.ROUTERS_INIT, profile=replica.ROUTERS, steps=first.steps + extra)


def wire(commit, read_first, *, label=""):
    """One nonempty transaction, tracking each returned token in order."""
    suffix = label + ("publish" if commit else "discard") + ("_read" if read_first else "_write")
    m = transactions.Transactions("route_" + suffix)
    name = "route_txn_" + suffix
    m.issue({"insert": name, "documents": [{"_id": 1}]})
    owner = m.session()
    m.begin(owner)
    operations = [{"insert": name, "documents": [{"_id": 2}]},
                  {"update": name, "updates": [{"q": {"_id": 2}, "u": {"$set": {"v": 3}}}]},
                  transactions.read(name)]
    if read_first:
        operations.insert(0, transactions.read(name))
    for i, request in enumerate(operations):
        m.issue(request, owner)
        step = m.steps[-1]
        token = Ref("routeToken" + str(i), Kind.DOCUMENT)
        fields = {**step.expect.fields, "recoveryToken": Bind(token.name, token.kind)}
        m.steps[-1] = replace(step, rules=(*step.rules, TOKEN), expect=replace(step.expect, fields=fields))
    m.end(owner, commit)
    last = m.steps[-1]
    m.steps[-1] = replace(last, request={**last.request, "recoveryToken": token}, rules=(*last.rules, SEND))
    m.issue(transactions.read(name))
    return replace(m.finish(), profile=replica.ROUTER)


def histories():
    return tuple(wire(commit, read_first) for commit in (True, False) for read_first in (True, False))


def recovery(second, read_first):
    """Only a repeated commit changes routers. Check both sets of counters."""
    require(type(second) is bool and type(read_first) is bool, "router and opening statement")
    plan = wire(True, read_first, label="recover_" + ("second_" if second else "first_"))
    *body, commit, read, end = plan.steps
    require(commit.command == "commitTransaction" and read.command == "find"
            and end.command == "endSessions", "acknowledged transaction with outside read")
    request = {**commit.request, "writeConcern": {"w": "majority", "wtimeout": 10000}}
    retry = replace(commit, request=request, rules=(*commit.rules, RECOVER))

    def at(step, other=False):
        return SecondRouter(**vars(step)) if second != other else step

    steps = [at(s) for s in (*body, commit, read, commit_counts.recovery(True, original=True))]
    steps.extend(at(s, True) for s in (commit_counts.recovery(True), retry, commit_counts.recovery(False), read))
    steps.extend((at(commit_counts.recovery(False, original=True)), at(end, True)))
    return replace(plan, steps=tuple(steps), profile=replica.ROUTERS)


def recoveries():
    return tuple(recovery(second, read) for second in (False, True) for read in (False, True))


def owner(c, pinned):
    c.method("session_get_server_id", OWNER, value=SERVER if pinned else Long(0))


def observe(step, index, first=False, *, token=None, use=None):
    event, = step.expect.fields["events"]
    terminal = step.command in ("commitTransaction", "abortTransaction")
    require((token is not None) != (use is not None) and terminal == (use is not None),
            "save a body token or use it on completion")
    req = Ref("routerRequest" + str(index), Kind.INT64)
    started = {"phase": "started", "commandName": step.command, "requestId": Bind(req.name, req.kind),
               "server": Bind(SERVER.name, SERVER.kind) if first else SERVER}
    ended = {"phase": "succeeded", "commandName": step.command, "requestId": req, "server": SERVER}
    cmd = event["command"]
    if terminal:
        cmd = Contains({**cmd.fields, "recoveryToken": use}, cmd.absent)
    else:
        ended["recoveryToken"] = Bind(token.name, token.kind)
        cmd = Contains(cmd.fields, (*cmd.absent, "recoveryToken"))
    step = replace_event(step, cmd, PIN, RELEASE if terminal else SAVE)
    outcome = replace(step.expect, fields={**step.expect.fields, "routerEvents": [started, Contains(ended)]})
    return replace(step, request={**step.request, "observeRouter": True}, expect=outcome)


def client(commit, pair=False, *, strict=False, level=None, numbered=False):
    require(not (pair and strict), "strict recovery uses one router")
    require(level is None or strict, "explicit level requires the strict recovery profile")
    require(type(numbered) is bool and (not numbered or level), "statement control requires a read level")
    prefix = "stable_router" if strict else "paired_router" if pair else "router"
    if level:
        prefix += "_" + level
    if numbered:
        prefix += "_statement"
    c = Commits(1 if commit else 0, True, prefix=prefix)
    owner(c, False)
    c.begin(w=None, level=level)
    c.inspect()
    owner(c, False)
    c.insert([{"_id": 1}])
    first = Ref("firstRecovery", Kind.DOCUMENT)
    c.calls[-1] = observe(c.calls[-1], 1, True, token=first)
    owner(c, True)
    c.find({})
    if level:
        read = c.calls[-1]
        command = read.expect.fields["events"][0]["command"]
        require(read.request["opts"] == {} and "stmtId" not in command.fields, "unadorned read")
        if numbered:
            read = replace(read, request={**read.request, "opts": {"stmtId": 1}})
            command = replace(command, fields={**command.fields, "stmtId": 1})
        else:
            command = replace(command, absent=(*command.absent, "stmtId"))
        c.calls[-1] = replace_event(read, command, "client.stable_statement")
    latest = Ref("lastRecovery", Kind.DOCUMENT)
    c.calls[-1] = observe(c.calls[-1], 2, token=latest)
    owner(c, True)
    c.terminal(commit)
    c.calls[-1] = observe(c.calls[-1], 3, use=latest)
    c.inspect()
    owner(c, commit)
    c.end()
    reader = Client(c.name)
    reader.data = c.data
    reader.find({}, sort={"_id": 1})
    c.calls.extend(reader.calls)
    return replace(c.finish(), profile=replica.ROUTERS if pair else replica.ROUTER,
                   retry_writes=True, retry_reads=True)


def clients(pair=False):
    return tuple(stable_client.ordinary(client(commit, pair) for commit in (True, False)))
