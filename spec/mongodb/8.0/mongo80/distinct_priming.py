"""Unified runner preparation before a transaction reads distinct values."""

from dataclasses import replace

from . import replica, stable_client, transaction_selection as selection
from .client import Call
from .terms import Bag, Bind, Contains, DifferentFrom, Kind, Ref, ok, require, same_pattern
from .transaction_client import TransactionClient


PREFIX = "driver-txn_distinct_prime_"
CONTROL = "client.distinct_prepare"
PRIME = "client.distinct_prime"
TXN = "client.distinct_txn"
RULES = {CONTROL, PRIME, TXN}
COMMAND = "mongoc_client_command_simple_with_server_id"


def targeted(command, index, *, first):
    request = {"api": COMMAND, "command": command, "database": "contract",
               "primeRouter": index, "observeTxnHost": True}
    identity = Bind("primeFirst", Kind.POSITIVE) if first else Bind(
        "primeSecond", DifferentFrom(Ref("primeFirst", Kind.POSITIVE)))
    expected = Contains({**command, "lsid": {"id": Kind.UUID4}}, ("txnNumber", "startTransaction", "autocommit"))
    event = {"database": "contract", "name": "distinct", "command": expected,
             "host": selection.ROUTERS[index], "server": identity}
    fields = {"success": True, "events": [event], "reply": ok(values=Bag([4, 8]))}
    return Call((PRIME, "client.monitor"), "distinct", request, Contains(fields, ("error",)))


def history(commit, reverse):
    require(type(commit) is bool and type(reverse) is bool, "decision and target order")
    label = ("commit" if commit else "abort") + ("_reverse" if reverse else "_forward")
    c = TransactionClient("distinct_prime_" + label, start=False)
    c.method("new", CONTROL)
    c.insert([{"_id": i, "x": x} for i, x in enumerate((4, 8, 4))], many=True)
    seed = c.calls[-1]
    c.calls[-1] = replace(seed, rules=tuple(CONTROL if k == "client.implicit" else k for k in seed.rules))
    selection.discover(c)
    release = c.calls.pop()
    command = {"distinct": c.collection, "key": "x", "query": {}}
    order = (1, 0) if reverse else (0, 1)
    for index in order:
        c.calls.append(targeted(command, index, first=index == order[0]))
    c.calls.append(release)
    # The runner's client owns the descriptions, sends both probes, then
    # releases the array. The test's separate client starts its session next.
    c.calls = [replace(step, request={**step.request, "clientSlot": 1}) for step in c.calls]
    c.start(causalConsistency=False)
    c.begin(w=None)
    query = {**command, "query": {"x": {"$gte": 8}}} if reverse else command
    c.call("command_with_opts", {"command": query}, (), [query],
           reply=ok(values=Bag([8] if reverse else [4, 8])))
    selection.placement(c, TXN, 0)
    selection.owner(c, "client.router_owner", True)
    c.complete(commit)
    selection.placement(c, TXN, 0, terminal=True)
    c.end()
    plan = replace(c.finish(), profile=replica.ROUTERS)
    return next(stable_client.ordinary([plan]))


def histories():
    return [history(commit, reverse) for commit in (True, False) for reverse in (False, True)]


def selected(plan):
    return plan.name.startswith(PREFIX) or any(
        "primeRouter" in s.request or RULES.intersection(s.rules) for s in plan.steps)


def registered(plan):
    return any(plan.name == ref.name and same_pattern(ref, plan) for ref in histories())
