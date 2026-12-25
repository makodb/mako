"""Retryable write prose 4 and 5 on an isolated pair of real routers."""

from dataclasses import replace

from . import bulk_client, retry_writes, server_faults, server_routers, stable_client
from .client import Call, Client
from .terms import Bind, Contains, DifferentFrom, Kind, Labels, Metric, Number, OneOf, Ref, ok

SUITE = "retryable-writes/prose/mongos"
ACTOR = "client.fault_retry_router_actor"
CONTROL = "client.fault_retry_router_control"
SAME = "client.fault_retry_router_same"
LABELLED = "client.fault_retry_router_labelled"
OTHER = "client.fault_retry_router_other"
BULK = "client.fault_retry_router_bulk"
LABEL = "RetryableWriteError"
OBSERVE = {"observeAttempts": True, "observeServerReplies": True, "observeAttemptErrors": True,
           "observeAttemptPorts": True}
PORTS = (Ref("routerOne", Kind.POSITIVE), Ref("routerTwo"))


def actor(slot):
    request = {"api": "mongoc_client_new", "clientSlot": slot, "routerController": True}
    kind = Kind.POSITIVE if slot == 1 else DifferentFrom(PORTS[0])
    reply = {"success": True, "events": [], "port": Bind(PORTS[slot-1].name, kind)}
    return Call((ACTOR,), None, request, Contains(reply, ("error",)))


def control(slot, point):
    baseline = f"entries{slot}"
    delta = Metric(Ref(baseline, Kind.NONNEGATIVE), 1)
    count = Bind(baseline, Kind.NONNEGATIVE) if point else delta
    call = server_faults.control(point or server_faults.OFF, count, shared=True)
    return replace(call, rules=(CONTROL,), request={**call.request, "clientSlot": slot})


def attempts(command, order, *, single=False, close=False):
    callbacks = []
    for i, port in enumerate(order):
        base = {"commandName": command, "port": port}
        request = "attempt" + str(i)
        callbacks.append({**base, "phase": "started", "requestId": Bind(request, Kind.INT64)})
        event = {**base, "requestId": Ref(request)}
        if single and i == 1:
            event.update(phase="succeeded", reply=ok(n=Number(1, True)))
        else:
            error = {} if close else {"ok": Number(0), "code": 6, "errmsg": Kind.NONEMPTY,
                                       "errorLabels": Labels((LABEL,))}
            event.update(phase="failed", streamSocket=close, failure=Contains(error))
        callbacks.append(event)
    return callbacks


def callbacks(command, single, close=False):
    if single:
        return attempts(command, (PORTS[0], PORTS[0]), single=True, close=close)
    return OneOf((attempts(command, PORTS), attempts(command, PORTS[::-1])))


def application(c, single, bulk, close):
    doc = {"_id": 1, "x": 1}
    if bulk:
        ns = "contract." + c.collection
        models = [{"insertOne": {"namespace": ns, "document": doc}}]
        call, _ = bulk_client.execute({ns: c.data}, {"models": models})
    else:
        c.insert([doc])
        call = c.calls.pop()
        if not single:
            c.data.clear()
    start, = call.expect.fields["events"]
    events = [retry_writes.attempt(start), retry_writes.attempt(start, True)]
    fields = {"events": events, "success": single, "attemptEvents": callbacks(call.command, single, close)}
    issue = {"domain": "server", "code": 6, "message": Kind.NONEMPTY}
    labels = Labels((LABEL,))
    if single:
        fields["reply"] = call.expect.fields["reply"]
        absent = ("error",)
    elif bulk:
        fields["exception"] = Contains({**issue, "topLevelError": True, "invalidArgument": False,
                                       "errorReply": Contains({"code": 6, "errorLabels": labels}),
                                       "writeErrors": {}, "writeConcernErrors": {}})
        absent = ("result", "error")
    else:
        fields.update(error=Contains(issue), reply=Contains({"errorLabels": labels}, ("insertedId",)))
        absent = ()
    rule = (SAME if close else LABELLED) if single else (BULK if bulk else OTHER)
    return replace(call, rules=(rule, "client.monitor"), request={**call.request, **OBSERVE},
                   expect=Contains(fields, absent))


def history(single, *, bulk=False, close=False):
    suffix = ("same" if close else "labelled") if single else ("bulk" if bulk else "other")
    c = Client("retry_router_" + suffix)
    call = application(c, single, bulk, close)
    slots = (1,) if single else (1, 2)
    data = {"failCommands": [call.command], "errorCode": 6, "errorLabels": [LABEL]}
    if close:
        data["closeConnection"] = True
    point = {"configureFailPoint": "failCommand", "mode": {"times": 1}, "data": data}
    c.calls.extend(actor(i) for i in slots)
    c.calls.extend(control(i, point) for i in slots)
    c.calls.append(call)
    c.calls.extend(control(i, None) for i in slots)
    c.find({}, sort={"_id": 1})
    plan, = stable_client.ordinary([c.finish()])
    return server_faults.Native("native-" + plan.name, plan.steps, server_routers.PROFILE, True, False,
                                SUITE, 5 if single else 4, int(bulk or close), "client")


def histories():
    yield history(False)
    yield history(False, bulk=True)
    yield history(True, close=True)
    yield history(True)


def selected(plan):
    return type(plan) is server_faults.Native and plan.suite == SUITE


def one_seed(plan):
    return selected(plan) and plan.index == 5
