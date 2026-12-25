"""Physical sections for plain and compressed libmongoc writes with command monitoring."""

from dataclasses import replace

from . import bulk_client, client_compression as codecs, collection_bulk, stable_client
from .client import ClientHistory
from .boundaries import LIMIT
from .terms import Contains, RepeatedText, require

SUITE = "message-sections"
RULE = "client.message_sections"
SIZES = "client.message_sizes"
CASES = ("one", "two", "large")
NAMES = {"insert": ("documents",), "update": ("updates",), "delete": ("deletes",), "bulkWrite": ("ops", "nsInfo")}


def writes(label):
    batch = collection_bulk.CollectionBulk("sections_" + label)
    batch.configure(comment="collection pieces")
    for i in range(4):
        batch.append("insert", doc={"_id": i, "a": i + 1})
    for i in range(2):
        batch.append("update_one", {"_id": i}, {"$inc": {"a": 5}})
    for i in (3, 2):
        batch.append("remove_one", {"_id": i})
    yield from batch.submit().steps
    first, second = ("contract.pieces_" + label + "_" + str(i) for i in range(2))
    args = {"comment": "client pieces", "writeConcern": {"w": "majority"}, "models": [
        {"insertOne": {"namespace": first, "document": {"_id": 1, "a": 1}}},
        {"insertOne": {"namespace": second, "document": {"_id": 1, "b": 2}}},
        {"insertOne": {"namespace": first, "document": {"_id": 2, "c": [3, 4]}}},
        {"updateMany": {"namespace": first, "filter": {}, "update": {"$set": {"ok": True}}}},
        {"deleteOne": {"namespace": second, "filter": {"b": 2}}},
    ]}
    operation, after = bulk_client.execute({}, args)
    yield operation
    yield from bulk_client.readback(after)


def physical(event, codec, *, minimum=2):
    """Partition the predicted logical command before any observations are available."""
    name, command = event["name"], event["command"]
    require(name in (*NAMES, "find") and type(command) is Contains, "section fixture command")
    body = {**command.fields, "$db": event["database"]}
    names = NAMES.get(name, ())
    groups = {key: body.pop(key) for key in names}
    require(all(len(rows) >= minimum for rows in groups.values()), "required sequence length")
    return {"name": name, "codec": codecs.IDS.get(codec), "flags": 0,
            "body": Contains(body, (*command.absent, *names)), "sequences": groups}


def capture(name, steps, rule, codec=None, api=False, *, minimum=2):
    # Use the same URI copy, replacement and installation as the negotiation cases.
    prefix = codecs.session("prefix", codec, api).steps
    start = next(i for i, step in enumerate(prefix) if step.command is not None)
    calls = list(prefix[:start])
    config = {"version": "1"} if api else None
    commands = []
    for step in steps:
        annotated = stable_client.annotate(step, config)
        commands.extend(physical(event, codec, minimum=minimum) for event in annotated.expect.fields["events"])
        calls.append(annotated)
    last = calls[-1]
    offer = [codec] if codec else []
    transport = {"handshakes": codecs.trace(offer, api)["handshakes"], "requests": commands}
    expected = replace(last.expect, fields={**last.expect.fields, "transport": transport})
    calls[-1] = replace(last, rules=(*last.rules, rule), expect=expected)
    return ClientHistory(name, tuple(calls))


def program(codec, api):
    label = ("api_" if api else "legacy_") + (codec or "plain")
    return capture("driver-sections-" + label, writes(label), RULE, codec, api)


def sized(case):
    """One bulk call. Each group of writes must fit in one OP_MSG."""
    require(case in CASES, "message test case")
    # int32 length and terminator, int32 _id element, string a element excluding its data.
    overhead = 5 + (1 + 4 + 4) + (1 + 2 + 4 + 1)
    count = 1 if case == "one" else 2

    def row(i, char):
        large = case == "large" and i == 1
        return {"_id": i, "a": RepeatedText(char, LIMIT - overhead) if large else char}

    batch = collection_bulk.CollectionBulk("message_" + case)
    for i in range(count):
        batch.append("insert", doc=row(i, "x"))
    for i in range(count):
        batch.append("replace_one", {"_id": i}, row(i, "y"))
    for i in range(count):
        # Match the complete replacement to exercise the maximum-sized delete filter too.
        batch.append("remove_one", row(i, "y"))
    return capture("driver-message-" + case, batch.submit().steps, SIZES, minimum=count)


def transport_cases():
    return [program(codec, api) for codec in (None, *codecs.IDS) for api in (False, True)]


def histories():
    return [*transport_cases(), *(sized(case) for case in CASES)]
