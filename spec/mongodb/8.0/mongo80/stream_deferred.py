"""The watch helper forwards open options. The server decides which are legal."""

from dataclasses import replace

from . import stable_client
from .stream_client import WatchClient
from .terms import Bind, Contains, Kind, Number, Ref, require, same_pattern


SUITE = "stream-deferred"
PREFIX = "driver-stream_deferred_"
MODE = "client.stream_future_mode"
CONCERN = "client.stream_concern"
ERROR = "client.stream_open_reply"
RULES = frozenset((MODE, CONCERN, ERROR))
SCOPES = ("collection", "database", "client")
IMAGES = ("fullDocument", "fullDocumentBeforeChange")
MODES = (("futureMode", "off"), ("futureMode", "updateLookup"))
LEVELS = ("majority", "local", "linearizable")
SETTING = "watchConcern"


def opening(c, index, rule, *, stage=None, inherited=None, override=None):
    call = c.calls[index]
    original, = call.expect.fields["events"]
    command = original["command"]
    inputs = dict(call.request)
    opts = dict(inputs["opts"])
    expected = dict(command.fields)
    if stage:
        # The driver's pipeline is empty. The option belongs in the prepended stage.
        opts.update(stage)
        first, = expected["pipeline"]
        expected["pipeline"] = [{"$changeStream": {**first["$changeStream"], **stage}}]
    if inherited:
        inputs[SETTING] = inherited
    if override:
        opts["readConcern"] = {"level": override}
    if inherited or override:
        expected["readConcern"] = {"level": override or inherited}
    inputs["opts"] = opts
    event = {**original, "command": replace(command, fields=expected)}
    result = replace(call.expect, fields={**call.expect.fields, "events": [event]})
    rules = ("client.monitor",) if "client.stream_bad_stage" in call.rules else call.rules
    c.calls[index] = replace(call, request=inputs, rules=(rule, *rules), expect=result)


def rejected(c, code=None, *, rule=ERROR):
    c.calls.pop()  # Replace the generic failure check with a linked server reply.
    reply = Contains({"ok": Number(0), "code": Ref("rejectedCode") if code is None else code,
                      "errmsg": Kind.NONEMPTY})
    c.stream("change_stream_error_document", rule, hasError=True,
             code=Bind("rejectedCode", Kind.POSITIVE) if code is None else code,
             domain="server", message=Bind("openingMessage", Kind.NONEMPTY), reply=Bind("openingReply", reply))
    c.stream("change_stream_next", rule, success=False, absent=("event",))
    c.stream("change_stream_error_document", rule, hasError=True,
             code=Ref("rejectedCode") if code is None else code,
             domain="server", message=Ref("openingMessage"), reply=Ref("openingReply"))


def invalid_image(scope, field, value):
    require(scope in SCOPES and field in IMAGES and value in MODES[IMAGES.index(field)],
            "unrecognized image mode for this option")
    c = WatchClient(f"deferred_{scope}_{field}_{value}")
    index = len(c.calls)
    c.watch(scope=scope, invalid=True)
    opening(c, index, MODE, stage={field: value})
    rejected(c)
    return c.finish()


def concern(scope, level, override=None):
    require(scope in SCOPES and level in LEVELS and (override is None or
            override in LEVELS and override != level), "one base level and optional override")
    c = WatchClient(f"deferred_{scope}_{level}_{override or 'inherited'}")
    invalid = (override or level) != "majority"
    index = len(c.calls)
    c.watch(scope=scope, invalid=invalid)
    opening(c, index, CONCERN, inherited=level, override=override)
    if invalid:
        rejected(c, 72)
    else:
        c.next()
    return c.finish()


def histories():
    plans = [invalid_image(scope, field, value)
             for scope in SCOPES for field, values in zip(IMAGES, MODES) for value in values]
    for scope in SCOPES:
        plans.extend(concern(scope, level) for level in LEVELS)
        plans.append(concern(scope, "majority", "local"))
        plans.append(concern(scope, "local", "majority"))
    return list(stable_client.ordinary(plans))


def registered(plan):
    return plan.name.startswith(PREFIX) and any(p.name == plan.name and same_pattern(p, plan) for p in histories())
