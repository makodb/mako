"""Change the server clock outside the application client before a failed find."""

from dataclasses import replace

from . import retry_clocks, server_faults, server_writes, session_heartbeat, stable_client
from .causal import cluster
from .client import Call, ClientHistory, ComparedCall
from .terms import Bind, Contains, DifferentFrom, Kind, LaterTime, Long, Ref, ok, require, same_pattern


SUITE = "retry-clock-faults"
PRIME = "client.fault_clock_prime"
ADVANCE = "client.fault_clock_write"
PUBLIC = "client.fault_clock_refresh"
RETAIN = "client.fault_clock_261"
CASES = tuple((mode, level) for mode in retry_clocks.FORMS for level in (False, True))
DOCUMENT = {"_id": 1, "advance": "$clusterTime"}
POINT = {"configureFailPoint": "failCommand", "mode": {"times": 1},
         "data": {"failCommands": ["find"], "errorCode": 134}}


def prediction(collection, mode, level, *, retain):
    """Each interpretation binds its own times to the very same observation."""
    causal = mode == "causal"
    old = Ref("firstReadClock", Kind.LOGICAL_TIME)
    latest = LaterTime(old)
    failure = {"code": 134}
    if retain:
        again = Ref("readGossip")
        failure["$clusterTime"] = cluster(latest)
    else:
        again = Bind("errorGossip", cluster(Bind("errorTime", latest)))
        failure["$clusterTime"] = Ref("errorGossip")
    failure["operationTime"] = Ref("afterError") if causal and not retain else Kind.LOGICAL_TIME

    events = []
    for attempt in range(2):
        gossip = again if attempt else Bind("readGossip", cluster(Bind(old.name, old.kind)))
        sid = Ref("readSession") if attempt else Bind("readSession", Kind.UUID4)
        body = {"find": collection, "filter": {"_id": 1}, "$clusterTime": gossip, "lsid": {"id": sid}}
        concern = {"level": "majority"} if level else {}
        if causal and attempt and not retain:
            concern["afterClusterTime"] = Bind("afterError", Kind.LOGICAL_TIME)
        absent = ("txnNumber", "autocommit", "startTransaction")
        if concern:
            body["readConcern"] = concern
        else:
            absent += ("readConcern",)
        events.append({"name": "find", "database": "contract", "command": Contains(body, absent)})
    attempts = server_writes.callbacks(events, [{"error": failure}, "send"], [])
    first = Ref(attempts[0]["requestId"].name, Kind.INT64)
    attempts[2]["requestId"] = Bind(attempts[2]["requestId"].name, DifferentFrom(first))
    cursor = {"ns": "contract." + collection, "firstBatch": [DOCUMENT], "id": Long(0)}
    attempts[-1]["reply"] = ok(cursor=Contains(cursor))
    fields = {"success": True, "events": events, "attemptEvents": attempts, "rows": [DOCUMENT]}
    return Contains(fields, ("error", "errorReply"))


def history(mode, level):
    require((mode, level) in CASES and type(level) is bool, "retry clock case")
    position = CASES.index((mode, level))
    name = "retry_clock_" + mode + ("_majority" if level else "_default")
    first = replace(session_heartbeat.ping(False, True), rules=(PRIME, "client.monitor"))
    write = session_heartbeat.advance(name)
    write = replace(write, rules=(ADVANCE, "client.monitor"), request={**write.request, "clientSlot": 1})
    steps = [server_faults.actor(), first, write]
    coll = write.request["collection"]
    request = {"api": retry_clocks.FIND, "collection": coll, "filter": {"_id": 1},
               "observeAttempts": True, "observeServerReplies": True}
    local = Contains({"success": True, "events": []}, ("error",))
    if mode != "implicit":
        steps.append(Call(("client.session_start",), None,
                          {"api": retry_clocks.START, "causalConsistency": mode == "causal"}, local))
        request["useSession"] = True
    if level:
        request["collectionReadConcern"] = "majority"
    index = len(steps)
    expected = prediction(coll, mode, level, retain=False)
    call = Call((PUBLIC, "client.monitor"), "find", request, expected)
    steps.append(ComparedCall.alongside(call, RETAIN, prediction(coll, mode, level, retain=True)))
    if mode != "implicit":
        steps.append(Call(("client.session_end",), None, {"api": retry_clocks.END}, local))
    plan = ClientHistory("driver-" + name, tuple(steps), profile="replica", retry_reads=True)
    plan, = stable_client.ordinary([plan])
    return server_faults.with_control(plan, SUITE, 0, position, POINT, index, index + 1, 1,
                                      shared=False, owner="client")


def histories():
    return [history(*case) for case in CASES]


def independent(plan, index):
    # Only the application result may disagree. The controller already owns
    # the disable count and an explicit session handle predates the attempt.
    return (type(plan) is server_faults.Native and plan.suite == SUITE and type(index) is int
            and 1 <= index < len(plan.steps) and PUBLIC in plan.steps[index - 1].rules
            and any(p.name == plan.name and same_pattern(p, plan) for p in histories()))
