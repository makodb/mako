"""Fifty read placements after a commit on one session and two mongoses."""

from dataclasses import replace

from . import descriptions, replica, stable_client
from .client import Call
from .terms import Bag, Bind, Contains, DifferentFrom, Kind, Long, Ref, require, same_pattern
from .transaction_client import TransactionClient


PREFIX = "driver-txn_placement_sample_"
SUITE = "transaction-selection"
DISCOVER = "client.transaction_two_routers"
NEW = "client.transaction_select_new"
OUTSIDE = "client.transaction_select_plain"
ROUTERS = (Ref("firstMongos", Kind.NONEMPTY), Ref("secondMongos"))
SAMPLES = 50


def discover(c):
    c.calls.extend(descriptions.select_id(write=True))
    a, b = ROUTERS
    targets = [{"host": Bind(a.name, a.kind), "type": "Mongos"},
               {"host": Bind(b.name, DifferentFrom(a)), "type": "Mongos"}]
    for method, extra, result in (("list", {"sampleRouters": True}, {"count": 2, "routers": targets}),
                                  ("release", {}, {})):
        c.calls.append(Call((DISCOVER,), None, {"api": descriptions.APIS[method], **extra},
                            Contains({"success": True, "events": [], **result}, ("error",))))


def placement(c, rule, index, *, clock=None, terminal=False):
    step = c.calls.pop()
    event, = step.expect.fields["events"]
    cmd = event["command"]
    if clock is not None:
        absent = tuple(k for k in cmd.absent if k != "readConcern")
        if rule == OUTSIDE:
            absent += ("autocommit", "startTransaction")
        cmd = Contains({**cmd.fields, "readConcern": {"afterClusterTime": clock}}, absent)
    tag = Ref if terminal else Bind
    enriched = {**event, "command": cmd, "host": tag("host" + str(index), Kind.NONEMPTY),
                "server": tag("endpoint" + str(index), Kind.POSITIVE)}
    expected = replace(step.expect, fields={**step.expect.fields, "events": [enriched]})
    c.calls.append(replace(step, request={**step.request, "observeTxnHost": True},
                           rules=(*step.rules, rule), expect=expected))


def owner(c, rule, pinned):
    c.method("session_get_server_id", rule, value=Kind.POSITIVE if pinned else Long(0))


def history(transact):
    require(type(transact) is bool, "new transaction or ordinary read")
    rule = NEW if transact else OUTSIDE
    c = TransactionClient("placement_sample_" + ("new" if transact else "plain"), start=False)
    discover(c)
    c.insert([{"_id": 1}])
    seed = c.calls[-1]
    rules = tuple("client.transaction_seed_router" if k == "client.implicit" else k for k in seed.rules)
    c.calls[-1] = replace(seed, rules=rules)
    c.start()
    c.begin(w=None)
    c.insert([{"_id": 2}])
    placement(c, rule, 0)
    c.complete(True)
    placement(c, rule, 0, terminal=True)
    owner(c, rule, True)
    for i in range(1, SAMPLES + 1):
        clock = Ref("beforeRead" + str(i), Kind.LOGICAL_TIME)
        c.method("session_get_operation_time", "client.operation_time", operationTime=Bind(clock.name, clock.kind))
        if transact:
            c.begin(w=None)
            owner(c, rule, False)
        c.find({}, sort={"_id": 1})
        placement(c, rule, i, clock=clock)
        if transact:
            c.complete(True)
            placement(c, rule, i, terminal=True)
        owner(c, rule, transact)
    c.end()
    closed = c.calls[-1]
    fields = {**closed.expect.fields, "readHosts": Bag(list(ROUTERS)), "reads": SAMPLES}
    c.calls[-1] = replace(closed, rules=(*closed.rules, rule), expect=replace(closed.expect, fields=fields))
    plan = replace(c.finish(), profile=replica.ROUTERS)
    return next(stable_client.ordinary([plan]))


def histories():
    return [history(True), history(False)]


def registered(plan):
    return any(plan.name == ref.name and same_pattern(ref, plan) for ref in histories())
