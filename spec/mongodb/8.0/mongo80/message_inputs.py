"""User-originated BSON and the physical encoding of generic database commands."""

from dataclasses import replace

from . import client_compression as codecs, message_sections, stable_client
from .client import Call, ClientHistory, ComparedCall
from .operator_trials import server_failure
from .terms import Contains, Kind, Long, Number, ok


SUITE = "message-inputs"
PRESERVE = "client.unchanged_input"
BODY = "client.generic_body"
SEQUENCES = "client.generic_sequences"


def command(body, reply, *, reject=False):
    name = next(iter(body))
    request = {"api": "mongoc_database_command_simple", "database": "contract",
               "command": body, "compareInput": True}
    absent = tuple(k for k in ("readConcern", "writeConcern", "$readPreference") if k not in body)
    event = {"name": name, "database": "contract", "command": Contains(body, absent)}
    if reject:
        expected = server_failure(reply, event)
    else:
        expected = Contains({"events": [event], "success": True, "reply": reply}, ("error",))
    expected = replace(expected, fields={**expected.fields, "unchanged": True})
    return Call((PRESERVE, "client.monitor"), name, request, expected)


def commands(coll):
    docs = [{"_id": i, "n": Long(i), "a": [1, "two", {"v": True}]} for i in range(3)]
    options = {"ordered": True, "writeConcern": {"w": 1}, "comment": {"source": ["caller", coll]}}
    yield command({"insert": coll, "documents": docs, **options}, ok(n=3))
    changes = [{"q": {"_id": i}, "u": {"$inc": {"n": 10}}} for i in (2, 1)]
    yield command({"update": coll, "updates": changes, **options}, ok(n=2, nModified=2))
    deletes = [{"q": {"_id": i}, "limit": 1} for i in (1, 0)]
    yield command({"delete": coll, "deletes": deletes, **options}, ok(n=2))
    find = {"find": coll, "filter": {"n": {"$gte": 0}}, "readConcern": {"level": "local"}}
    yield command({**find, "batchSize": "invalid"},
                  Contains({"ok": Number(0), "code": Kind.POSITIVE, "errmsg": Kind.NONEMPTY}), reject=True)
    rows = [{**docs[2], "n": Long(12)}]
    yield command({**find, "batchSize": 3},
                  ok(cursor=Contains({"id": Long(0), "ns": "contract." + coll, "firstBatch": rows})))


def embedded(event, codec):
    """The generic command API has a BSON body and no driver batch models."""
    body = event["command"]
    return {"name": event["name"], "codec": codecs.IDS.get(codec), "flags": 0,
            "body": replace(body, fields={**body.fields, "$db": event["database"]}), "sequences": {}}


def program(codec, api):
    label = ("api_" if api else "legacy_") + (codec or "plain")
    calls = [c for c in codecs.session("prefix", codec, api).steps if c.command is None]
    config = {"version": "1"} if api else None
    operations = [stable_client.annotate(c, config) for c in commands("input_" + label)]
    events = [c.expect.fields["events"][0] for c in operations]
    observed = operations[-1]

    def predicate(encode):
        handshakes = codecs.trace([codec] if codec else [], api)["handshakes"]
        transport = {"handshakes": handshakes, "requests": [encode(event, codec) for event in events]}
        return replace(observed.expect, fields={**observed.expect.fields, "transport": transport})

    call = replace(observed, rules=(*observed.rules, BODY), expect=predicate(embedded))
    operations[-1] = ComparedCall.alongside(call, SEQUENCES, predicate(message_sections.physical))
    return ClientHistory("driver-input-" + label, tuple(calls + operations))


def histories():
    return [program(codec, api) for codec in (None, *codecs.IDS) for api in (False, True)]
