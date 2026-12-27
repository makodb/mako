"""Opening a failed watch and invalidating the resume token on iteration."""

from dataclasses import replace

from . import watch_programs as programs
from .terms import Kind, Labels, fail, require


ERRORS = "-errors"
INDEX = {ERRORS: (0, 1), programs.BASE: (11,)}
OPEN = "client.watch_open_error"
TOKEN = "client.watch_token_error"
REMOVE = [{"$project": {"_id": 0}}]
UNKNOWN = [{"$unsupported": "foo"}]


def status(c, rule, code):
    reply = fail(code)
    if code == 280:
        reply = replace(reply, fields={**reply.fields, "codeName": "ChangeStreamFatalError",
                                        "errorLabels": Labels(("NonResumableChangeStreamError",),
                                                              ("ResumableChangeStreamError",))})
    c.stream("change_stream_error_document", rule, hasError=True, code=code, domain="server",
             message=Kind.NONEMPTY, reply=reply)


def rejected(c, pipeline, standalone):
    require(pipeline == ([] if standalone else UNKNOWN), "rejected deployment or stage")
    c.offsets.append(len(c.calls))
    c.watch(pipeline, invalid=True)
    c.calls.pop()  # Require the concrete opening error below.
    call = c.calls.pop()
    original, = call.expect.fields["events"]
    cmd = original["command"]
    body = {**cmd.fields, "cursor": {}}
    if standalone:
        # A session is immaterial to rejection of this aggregate.
        del body["lsid"]
    events = [{**original, "command": replace(cmd, fields=body)}]
    outcome = replace(call.expect, fields={**call.expect.fields, "events": events})
    c.calls.append(replace(call, rules=(OPEN, "client.monitor"), request={**call.request, "opts": {}},
                           expect=outcome))
    status(c, OPEN, 40573 if standalone else 40324)


def fatal(c):
    c.offsets.append(len(c.calls))
    c.stream("change_stream_next", TOKEN, success=False, absent=("event",),
             commands=[c.continuation(c.cursor)])
    status(c, TOKEN, 280)
    c.check_token()


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "steps", "profile"}
            and type(row["testIndex"]) is int and row["testIndex"] in INDEX.get(row["suite"], ())
            and row["profile"] in ("standalone", "replica"), "reviewed stream error schedule")
    ops = row["steps"]
    require(ops and all(set(s) == {"name", "arguments"} for s in ops)
            and ops[0]["name"] == "createChangeStream" and set(ops[0]["arguments"]) == {"pipeline"},
            "watch only with a pipeline")
    c = programs.Program(row)
    pipeline = ops[0]["arguments"]["pipeline"]
    if row["profile"] == "standalone" or pipeline == UNKNOWN:
        require(len(ops) == 1, "failed open has no iteration")
        rejected(c, pipeline, row["profile"] == "standalone")
    else:
        require(pipeline == REMOVE and len(ops) == 3 and ops[1]["name"] == "insertOne"
                and set(ops[1]["arguments"]) == {"document"}
                and ops[2] == {"name": "iterateUntilDocumentOrError", "arguments": {}}, "lost event token")
        c.open(ops[0]["arguments"])
        c.offsets.append(len(c.calls))
        c.insert([ops[1]["arguments"]["document"]])
        fatal(c)
    return replace(c.finish(), profile=row["profile"]), c.offsets
