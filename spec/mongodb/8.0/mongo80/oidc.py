"""MONGODB-OIDC machine flow at a private protocol peer.

The synthetic SASL replies exercise the public client contract. Only the
application commands, fail point installations and final state are MongoDB
Community observations. This profile cannot establish identity validation.
"""

from dataclasses import dataclass, replace

from . import stable_client
from .client import Call, ClientHistory
from .terms import Binary, Bind, Contains, Kind, Long, Number, Ref, TextIncludes, fail, require


SUITE = "oidc-protocol"
PROFILE = "oidc-local-peer"
APP = "mongodb-oidc-no-retry"
DB = "test"
COLL = "collName"
DOC = {"_id": 1, "x": 1}
SECOND = {"_id": 2, "x": 2}
LOGIN = "MONGODB-OIDC"
PREFIX = "mongoc_oidc_"
CLIENT = "mongoc_client_set_oidc_callback"
CALLBACK = "client.oidc_callback"
FLOW = "client.oidc_flow"
REAUTH = "client.oidc_reauthenticate"
CACHED = "client.oidc_cached"
UNCACHED = "client.oidc_uncached"
CONTROL = "client.oidc_control"
LIFETIME = "client.oidc_lifetime"
CANCEL = "client.oidc_cancel"
POOL = "mongoc_client_pool_set_oidc_callback"
COUNT = 6
INSERT = {"insert": COLL, "documents": [DOC]}
FIND = {"find": COLL, "filter": {}}
SASL = {"conversationId": 1, "payload": Binary(b""), "done": True, "ok": 1.0}
GREETING = {"ismaster": True, "isWritablePrimary": True, "minWireVersion": 0,
            "maxWireVersion": 25, "helloOk": True, "ok": 1.0}


@dataclass(frozen=True)
class Program(ClientHistory):
    index: int = 0


def new(api, **fields):
    request = {"api": api, "oidcCallback": True}
    result = Contains({"success": True, "events": [], **fields}, ("error",))
    return Call((CALLBACK,), None, request, result)


def registration(i):
    ctor = "callback_new" if i % 2 == 0 else "callback_new_with_user_data"
    yield new(PREFIX + ctor)
    yield new(PREFIX + "callback_get_fn", sameFunction=True)
    if i % 2 == 0:
        yield new(PREFIX + "callback_get_user_data", hasData=False)
        yield new(PREFIX + "callback_set_user_data")
    yield new(PREFIX + "callback_get_user_data", hasData=True)
    yield new(CLIENT)
    yield new(PREFIX + "callback_destroy")


def control(name, *, close=False):
    issue = {"closeConnection": True} if close else {"errorCode": 18 if name == "saslStart" else 391}
    return {"configureFailPoint": "failCommand", "mode": {"times": 1},
            "data": {"failCommands": [name], **issue, "appName": APP}}


def events(command, outcomes, *, again=False):
    name = next(iter(command))
    starts, phases = [], []
    for j, outcome in enumerate(outcomes):
        ident = Ref(f"attempt{j + int(again)}", Kind.INT64)
        starts.append({"name": name, "database": DB, "command": Contains(command)})
        phases.append(Contains({"commandName": name, "phase": "started",
                                "requestId": Bind(ident.name, ident.kind)}))
        result = {"commandName": name, "phase": "succeeded" if outcome == "ok" else "failed", "requestId": ident}
        if outcome == "391":
            result["failure"] = fail(391)
        if outcome == "close":
            result["streamSocket"] = True
        phases.append(Contains(result))
    return {"events": starts, "oidcAttempts": phases}


def callback(index, cancel=None):
    getters = {PREFIX + "callback_params_get_" + k: val for k, val in
               (("version", 1), ("user_data", True), ("username", False), ("timeout", True))}
    if cancel:
        getters[PREFIX + "callback_params_cancel_with_timeout"] = True
    if cancel != "stop":
        getters[PREFIX + "credential_get_access_token"] = True
        getters[PREFIX + "credential_get_expires_in"] = Long(60000) if index % 2 == 0 else None
    return {"index": index, "calls": getters}


def operation(i, *, again=False):
    read = i in (0, 2)
    command = FIND if read else INSERT
    name = next(iter(command))
    req = {"api": "mongoc_collection_find_with_opts" if read else "mongoc_collection_insert_one",
           "database": DB, "collection": COLL, "oidcCheck": True,
           **({"filter": {}} if read else {"document": DOC})}
    outcomes = ["ok"]
    wire = ["hello", "saslStart", name]
    callbacks = [callback(1)]
    rule = FLOW
    issue, count = None, 1
    if i in (2, 3):
        rule = REAUTH
        issue = control(name)
        wire += ["saslStart", name]
        callbacks.append(callback(2))
        outcomes = ["391", "ok"]
    elif i == 4:
        rule = CACHED
        if again:
            issue = control("saslStart")
            count = 0
            wire = ["speculative", name]
            callbacks = []
        else:
            issue = control(name, close=True)
            outcomes = ["close"]
    elif i == 5:
        rule = UNCACHED
        issue = control("saslStart")
        wire = ["hello", "saslStart"]
        outcomes = []
    replies = {"oidcWire": wire, "oidcCallbacks": callbacks, **events(command, outcomes, again=again)}
    rules = [rule]
    if issue:
        req["oidcControl"] = issue
        rules.append(CONTROL)
        replies["control"] = {"activated": count, "installed": True, "disabled": True}
    if not outcomes:
        replies.update(success=False, error=Contains({"code": 18}))
    elif outcomes[-1] == "close":
        replies.update(success=False, error=Contains({"streamSocket": True}))
    elif read:
        replies.update(success=True, rows=[])
    else:
        replies.update(success=True, reply=Contains({"insertedCount": Number(1, True)}))
    replies["stored"] = [] if read or not replies["success"] else [DOC]
    pattern = Contains(replies, ("error",) if replies["success"] else ())
    return stable_client.annotate(Call(tuple(rules), name, req, pattern), None)


def program(i):
    require(type(i) is int and 0 <= i < COUNT, "OIDC no-retry source index")
    steps = [*registration(i), operation(i)]
    if i == 4:
        steps.append(operation(i, again=True))
    return Program(f"oidc-machine-{i}", tuple(steps), PROFILE, index=i)


def lifetime():
    def step(api, args=None, **fields):
        op = new(api, **fields)
        return replace(op, rules=(LIFETIME,), request={**op.request, **(args or {})})

    steps = [step(PREFIX + "callback_new"), step(CLIENT), step(CLIENT, success=False, loggedError=True),
             step("mongoc_client_pool_new"), step(POOL), step(POOL, success=False, loggedError=True),
             step(PREFIX + "callback_destroy"), step("mongoc_client_pool_destroy")]
    for expires in (None, 0, 123, -1):
        if expires is None:
            steps.append(step(PREFIX + "credential_new"))
        else:
            steps.append(step(PREFIX + "credential_new_with_expires_in", {"expires": expires},
                              success=expires >= 0))
        if expires != -1:
            steps.extend([step(PREFIX + "credential_get_access_token", sameValue=True),
                          step(PREFIX + "credential_get_expires_in", expires=None if expires is None else Long(expires)),
                          step(PREFIX + "credential_destroy")])
    return Program("oidc-lifetime", tuple(steps), PROFILE, index=COUNT)


def cancellation(stop):
    mode = "stop" if stop else "continue"
    step = operation(0)
    fields = {**step.expect.fields, "oidcCallbacks": [callback(1, mode)]}
    absent = step.expect.absent
    if stop:
        fields.update(success=False, oidcWire=["hello"], events=[], oidcAttempts=[],
                      error=Contains({"clientAuthenticate": True, "message": TextIncludes(("timeout",))}))
        absent = ()
    step = replace(step, rules=(CANCEL,) if stop else (*step.rules, CANCEL),
                   request={**step.request, "oidcCancel": mode}, expect=Contains(fields, absent))
    return Program("oidc-callback-" + mode, (*registration(0), step), PROFILE, index=COUNT + 1 + int(stop))


def applies(plan):
    return (plan.profile == PROFILE or isinstance(plan, Program)
            or any({"oidcCallback", "oidcCheck", "oidcControl", "oidcCancel"}.intersection(s.request) or
                   s.request.get("api") in (CLIENT, POOL) or s.request.get("api", "").startswith(PREFIX)
                   for s in plan.steps))


def published():
    return [program(i) for i in range(COUNT)]


def histories():
    from . import oidc_prose
    return [*published(), lifetime(), cancellation(True), cancellation(False), *oidc_prose.histories()]
