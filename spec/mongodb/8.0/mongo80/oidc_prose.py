"""OIDC machine examples. Tokens are fixed local labels and never leave the protocol fixture."""

from dataclasses import replace

from . import oidc as o, session_client, stable_client
from .client import Call
from .terms import Bag, Contains, TextIncludes


POOL = "client.oidc_pooled_callback"
NULL = "client.oidc_null"
CONFIG = "client.oidc_environment"
HOSTS = "client.oidc_hosts"
REFUSED = "client.oidc_refused"
OTHER = "client.oidc_other_code"
RECOVER = "client.oidc_recover"
REFRESH = "client.oidc_refuse_refresh"
SPECULATIVE = "client.oidc_speculative_refresh"
SESSION = "client.oidc_session"
URI = ("mongodb://localhost:27017/?retryReads=false&authMechanism=MONGODB-OIDC"
       "&authMechanismProperties=ENVIRONMENT:azure,ALLOWED_HOSTS:")


def hosts():
    step = o.new("mongoc_uri_new_with_error", success=False, invalidArgument=True, unsupported=True)
    return replace(step, rules=(HOSTS,), request={**step.request, "oidcUri": URI})


def failed(rule):
    wire, callbacks = ["hello"], []
    request = dict(o.operation(0).request)
    result = {}
    if rule == CONFIG:
        request["oidcEnvironment"] = "test"
        error = Contains({"clientAuthenticate": True, "message": TextIncludes(("Use one",))})
    elif rule == NULL:
        request["oidcNull"] = True
        info = o.callback(1)
        info["calls"] = {k: v for k, v in info["calls"].items() if k.startswith(o.PREFIX + "callback_")}
        callbacks.append(info)
        error = Contains({"clientAuthenticate": True, "message": TextIncludes(("OIDC callback failed",))})
    else:
        code = 20 if rule == OTHER else 18
        issue = o.control("saslStart")
        issue["data"]["errorCode"] = code
        request["oidcControl"] = issue
        wire.append("saslStart")
        callbacks.append(o.callback(1))
        error = Contains({"domain": "server", "code": code})
        result["control"] = {"installed": True, "activated": 1, "disabled": True}
    result.update(oidcWire=wire, oidcCallbacks=callbacks, events=[], oidcAttempts=[],
                  success=False, error=error, stored=[])
    rules = (rule, o.CONTROL) if "oidcControl" in request else (rule,)
    return stable_client.annotate(Call(rules, "find", request, Contains(result)), None)


def cached_read(*, stale=False):
    op = o.operation(0)
    wire = ["saslStart", "saslStart", "find"] if stale else ["saslStart", "find"]
    out = {**op.expect.fields, "oidcWire": wire, "oidcCallbacks": [o.callback(2)] if stale else []}
    req = dict(op.request)
    rules = [RECOVER if stale else OTHER, "client.api_omitted"]
    if stale:
        rules.append(o.CONTROL)
        req["oidcControl"] = o.control("saslStart")
        out["control"] = {"installed": True, "activated": 1, "disabled": True}
    return replace(op, rules=tuple(rules), request=req, expect=replace(op.expect, fields=out))


def refresh(*, read=False, speculative=False):
    op = o.operation(0 if read else 1)
    cmd = o.FIND if read else {"insert": o.COLL, "documents": [o.SECOND]}
    verb = next(iter(cmd))
    req = {**op.request, "oidcControl": o.control(verb)}
    if not read:
        req["document"] = o.SECOND
    trace = [verb, "saslStart"]
    outcomes = ["391"]
    if speculative:
        trace.append(verb)
        outcomes.append("ok")
    else:
        req["refuseRefresh"] = True
    out = {**o.events(cmd, outcomes, again=2 if speculative else 1),
           "oidcWire": trace, "oidcCallbacks": [o.callback(2)], "success": speculative,
           "control": {"installed": True, "activated": 1, "disabled": True},
           "stored": [] if read else [o.DOC]}
    if speculative:
        out["reply"] = Contains({"insertedCount": 1})
        out["stored"] = Bag([o.DOC, o.SECOND])
    else:
        out["error"] = Contains({"domain": "server", "code": 18})
    rule = SPECULATIVE if speculative else REFRESH
    result = Contains(out, ("error",) if speculative else ())
    return stable_client.annotate(Call((rule, o.CONTROL), verb, req, result), None)


def session():
    actor = session_client.SessionClient("oidc")
    actor.start()
    start, identifier = actor.calls
    session_id = actor.active
    actor.end()
    destroy = actor.calls[-1]
    info = {"oidcWire": ["hello"], "oidcCallbacks": [],
            "oidcAttempts": [], "stored": []}
    start = replace(start, rules=(SESSION,), request={**start.request, "oidcCheck": True},
                    expect=replace(start.expect, fields={**start.expect.fields, **info}))
    op = o.operation(2)
    out = {**op.expect.fields, "oidcWire": ["saslStart", "find", "saslStart", "find"]}
    out["events"] = [{**e, "command": replace(e["command"], fields={
        **e["command"].fields, "lsid": {"id": session_id}})} for e in out["events"]]
    op = replace(op, rules=(*op.rules, SESSION), request={**op.request, "useSession": True},
                 expect=replace(op.expect, fields=out))
    return start, identifier, op, destroy


def pooled_reads():
    result = o.new("mongoc_client_pool_new", oidcCallbacks=[o.callback(1)], reads=[100] * 10,
                   authenticatedConnections=10, finds=1000, stored=[])
    request = {**result.request, "oidcPooledReads": True, "threads": 10, "finds": 100,
               "database": o.DB, "command": o.FIND}
    return replace(result, request=request, rules=(POOL,))


def histories():
    examples = {
        "1-2": (pooled_reads(),),
        "2-2": (*o.registration(0), failed(NULL)),
        "2-4": (*o.registration(0), failed(CONFIG)),
        "2-5": (hosts(),),
        "3-1": (*o.registration(0), failed(OTHER), cached_read(stale=True)),
        "3-2": (*o.registration(0), failed(REFUSED)),
        "3-3": (*o.registration(0), failed(OTHER), cached_read()),
        "4-2": (*o.registration(0), o.operation(0), refresh(read=True)),
        "4-3": (*o.registration(0), o.operation(1), refresh()),
        "4-4": (*o.program(4).steps, refresh(speculative=True)),
        "4-5": (*o.registration(0), *session()),
    }
    return [o.Program("oidc-prose-" + label, steps, o.PROFILE, index=o.COUNT + 3 + index)
            for index, (label, steps) in enumerate(examples.items())]
