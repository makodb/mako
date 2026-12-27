"""Command logging prose. Limits refer to UTF-8 bytes before the ellipsis."""

from dataclasses import replace

from . import command_logs as log, stable_client
from . import log_output
from .client import Call, Client, event
from .terms import (AsciiLog, Bag, Bind, Contains, Kind, LogPrefix, Long, Number, Ref, TextIncludes, ok)


SUITE = "log-limits"
DEFAULT = "client.log_default"
FIVE = "client.log_five"
UNICODE = "client.log_unicode"
TEXT = "©\ufffd\U0010ffff"


def configure(c, rule, limit=None):
    options = log.install()
    # Do not even call the setter in the default-length example.
    size = 1000 if limit is None else limit
    set_length = log.local(log.OPTIONS + "set_max_document_length", length=size)
    get_length = log.local(log.OPTIONS + "get_max_document_length", {"length": Long(size)})
    options[5:7] = ([set_length] if limit is not None else []) + [get_length]
    c.calls.extend(replace(step, rules=(rule,)) for step in options)


def disable(c, rule):
    c.calls.append(replace(log.local(log.SET, clear=True), rules=(rule,)))


def capture(c, rule, command, reply, *, start=None, end=None):
    call = c.calls.pop()
    name = call.command
    database = call.expect.fields["events"][0]["database"]
    common = {"databaseName": database, "commandName": name}
    before = Contains({**common, "message": "Command started", "command": command}, ("reply", "failure"))
    after = Contains({**common, "message": "Command succeeded", "reply": reply}, ("command", "failure"))
    logs = [log.entry("started", before, Contains({}) if start is None else start),
            log.entry("succeeded", after, Contains({}) if end is None else end)]
    c.calls.append(replace(call, rules=(*call.rules, rule), request={**call.request, "observeLogs": True},
                           expect=replace(call.expect, fields={**call.expect.fields, "logs": logs})))


def default():
    c = Client("log_default")
    configure(c, DEFAULT)
    docs = [{"x": "y"} for _ in range(100)]
    keys = [Bind("generated" + str(i), Kind.OBJECT_ID, fresh=True) for i in range(100)]
    sent = [{"_id": key, **doc} for key, doc in zip(keys, docs)]
    c.call("insert_many", {"documents": docs}, ("client.batch",),
           [{"insert": c.collection, "documents": sent, "ordered": True}],
           reply=Contains({"insertedCount": 100}))
    capture(c, DEFAULT, AsciiLog(1000, True, '{ "insert"'), AsciiLog(1000, False),
            start={}, end={"reply": ok(n=Number(100, True))})
    rows = [{"_id": Ref(k.name), **doc} for k, doc in zip(keys, docs)]
    cmd = {"find": c.collection, "filter": {}}
    c.call("find_with_opts", {"filter": {}}, ("client.find",), [cmd], rows=Bag(rows))
    capture(c, DEFAULT, AsciiLog(1000, False), AsciiLog(1000, True),
            start={"command": Contains(cmd)}, end={})
    disable(c, DEFAULT)
    return c.finish()


def simple(c, db, cmd, reply):
    request = {"api": "mongoc_client_command_simple", "database": db, "command": cmd}
    expected = {"success": True, "reply": reply, "events": [{**event(cmd), "database": db}]}
    c.calls.append(Call(("client.monitor",), next(iter(cmd)), request, Contains(expected, ("error",))))


def five():
    c = Client("log_five")
    configure(c, FIVE, 5)
    simple(c, "db", {"hello": True}, ok())
    capture(c, FIVE, '{ "he...', AsciiLog(5, True, '{ "'), start={}, end={})
    rejected(c, {INVALID: True}, '{ "no...', "error")
    disable(c, FIVE)
    return c.finish()


def unicode_find():
    # Standalone, no session or cluster clock. Reissue a deterministic,
    # single-batch read and check its result independently at every limit.
    c = Client("log_utf8")
    doc = {"_id": 1, "msg": TEXT}
    c.insert([doc])
    cmd = {"find": c.collection, "filter": {"msg": TEXT}}
    fields = {"ns": "contract." + c.collection, "firstBatch": [doc]}
    reply = ok(cursor=Contains({"id": Long(0), **fields}))
    # Relaxed JSON need not preserve the cursor id's BSON integer width.
    rendered = ok(cursor=Contains({"id": Number(0, True), **fields}))
    for limit in (log.LENGTH, *range(201)):
        configure(c, UNICODE, limit)
        simple(c, "contract", cmd, reply)
        if limit == log.LENGTH:
            capture(c, UNICODE, Bind("command", TextIncludes((TEXT,))), Bind("reply", TextIncludes((TEXT,))),
                    start={"command": Contains({**cmd, "$db": "contract"})}, end={"reply": rendered})
        else:
            capture(c, UNICODE, LogPrefix(Ref("command"), limit), LogPrefix(Ref("reply"), limit))
    disable(c, UNICODE)
    return c.finish()


INVALID = "notARealCommand"
FAILURE = "client.log_failure"
PREFIX = ('{ "notARealCommand" : true, "twoByteUtf8" : "©", "threeByteUtf8" : '
          '"\ufffd", "fourByteUtf8" : "\U0010ffff", "$db" : "db"').encode("utf-8")
MISSING = (46, 70, 71, 94, 95, 96)


def control(step, name):
    """These negative events are never observations of a public command."""
    return name == INVALID and step.command == INVALID and FAILURE in step.rules


def rejected(c, cmd, text, key):
    request = {"api": "mongoc_client_command_simple", "database": "db", "command": cmd, "observeLogs": True}
    common = {"commandName": INVALID, "databaseName": "db"}
    before = Contains({**common, "message": "Command started", "command": text}, ("reply", "failure"))
    after = Contains({**common, "message": "Command failed", "failure": Ref(key)}, ("command", "reply"))
    logs = [log.entry("started", before, {}), log.entry("failed", after, {})]
    failure = Contains({"ok": Number(0), "code": 59, "codeName": "CommandNotFound", "errmsg": Kind.NONEMPTY})
    result = {"success": False, "error": Kind.NONEMPTY, "reply": Bind(key, failure),
              "events": [{**event(cmd), "database": "db"}], "logs": logs}
    c.calls.append(Call((FAILURE,), INVALID, request, Contains(result)))


def unicode_failure():
    c = Client("log_failure")
    cmd = {INVALID: True, "twoByteUtf8": TEXT[0], "threeByteUtf8": TEXT[1], "fourByteUtf8": TEXT[2]}
    # The release example specifies the exact byte string through $db
    # and the six unattainable lengths. A closing brace still follows.
    end = 0
    for limit in range(len(PREFIX) + 1):
        if limit not in MISSING:
            end = limit
        configure(c, FAILURE, limit)
        rejected(c, cmd, PREFIX[:end].decode("utf-8") + "...", "error" + str(limit))
    disable(c, FAILURE)
    return c.finish()


def histories():
    size = stable_client.ordinary([default(), five(), unicode_find(), unicode_failure()])
    return [*size, *log_output.histories()]
