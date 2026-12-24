"""Separate catalog rules for omitted fields and unbounded range declarations."""

from dataclasses import replace

from . import encrypted_catalog as qe, qe_range, stable_client
from .client import ComparedCall
from .operator_trials import WIRE, failure, server_failure
from .option_pairs import monitored
from .terms import Bag, Binary, Contains, History, Kind, SourceReview, Step, ok, require


PREFIX = "schema_limits_"
SUITE = "schema-limits"
CLIENT = "client.schema_limits"
SECOND = Binary(bytes.fromhex("11d58b8a0c6c4d69a0bd70c6d9befae9"), 4)


def create(c, fields, rule, expected, review=None):
    req = {"create": qe.RECORDS, "encryptedFields": fields, "$db": c.db}
    c.steps.append(Step((*WIRE, rule), req, expected, review=review))


def unbounded(c, name, array):
    # Each public fixture has no precision and no bounds. The release
    # tests also cover omission. Score the manual independently.
    options = qe_range.Domain(name).fields()
    doc, = options["fields"]
    doc["keyId"] = qe.FIELD["keyId"]
    if array:
        doc["queries"] = [doc["queries"]]
    create(c, options, "qe.unbounded", ok(), SourceReview("qe.required_bounds", failure(None)))
    c.inspect(options, initial=True)


def listed(fields):
    # Match each field once. Configuration order is immaterial.
    items = [Contains(item, ("queries",) if "bsonType" in item else ("queries", "bsonType")) for item in fields]
    stored = Contains({**qe.STATES, "fields": Bag(items)})
    row = Contains({"name": qe.RECORDS, "type": "collection", "info": Contains({"uuid": Kind.UUID}),
                    "options": Contains({"encryptedFields": stored})})
    return qe.cursor([row])


def inspect(c, fields, *, omitted=False):
    req = {"listCollections": 1, "filter": {"name": qe.RECORDS}, "nameOnly": False, "$db": c.db}
    if omitted:
        review = SourceReview("qe.optional_catalog", listed(fields))
        c.steps.append(Step((*WIRE, "qe.missing_type"), req, qe.cursor([]), review=review))
    else:
        c.steps.append(Step((*WIRE, "qe.unindexed_list"), req, listed(fields)))


def unindexed(c, fields):
    create(c, {"fields": fields}, "qe.unindexed", ok())
    inspect(c, fields)


def metadata(c, label):
    origin = {**qe.FIELD, "path": "patientInfo.ssn"}
    other = {**qe.FIELD, "path": "patientId", "bsonType": "int", "keyId": SECOND}
    fields = [origin]
    if label == "identifier":
        invalid = [{**origin, "path": "_id"}]
    elif label == "repeated":
        invalid = [origin, {**other, "keyId": origin["keyId"]}]
        fields.append(other)
    elif label == "missing":
        invalid = [{k: v for k, v in origin.items() if k != "bsonType"}]
    else:
        require(label == "unindexed", "documented schema case")
        fields = [other, origin, {**other, "path": "medications", "bsonType": "array",
                                  "keyId": Binary(bytes.fromhex("71f3d924372a4aa78ccab2968d5d6420"), 4)},
                  {**other, "path": "patientInfo.billing", "bsonType": "object",
                   "keyId": Binary(bytes.fromhex("dc1f51f89ec64743a5709a4864b22d66"), 4)}]
        unindexed(c, fields)
        return
    rule = "qe.missing_type" if label == "missing" else "qe.field_identity"
    review = SourceReview("qe.optional_type", ok()) if label == "missing" else None
    create(c, {"fields": invalid}, rule, failure(None), review)
    if review:
        # A create outcome disputed by the sources cannot serve as a
        # known empty namespace for a subsequent create.
        inspect(c, invalid, omitted=True)
        return
    for name in (qe.RECORDS, qe.ESC, qe.ECOC):
        c.listed(name, False)
    unindexed(c, fields)


def client(plan, primary=CLIENT):
    original = monitored(plan, primary)
    calls = list(original.steps)
    for i, step in enumerate(plan.steps):
        if not step.review:
            continue
        call = calls[i]
        event, = stable_client.annotate(call, None).expect.fields["events"]
        rule = "client." + step.review.rule.split(".")[1]
        if step.review.rule in ("qe.required_bounds", "qe.payload_equality", "qe.payload_unindexed"):
            expected = server_failure(step.review.expect, event)
        else:
            expected = Contains({"events": [event], "success": True, "reply": step.review.expect}, ("error",))
        calls[i] = ComparedCall.alongside(call, rule, expected)
    return replace(original, steps=tuple(calls))


def histories(*, driver):
    side = "lc_" if driver else "lw_"
    for name in ("Decimal", "Double"):
        for array in (False, True):
            label = name.lower() + ("_array" if array else "_single")
            c = qe.Catalog(side + label)
            c.listed(qe.RECORDS, False)
            unbounded(c, name, array)
            plan = History(PREFIX + label, tuple(c.steps), "replica")
            yield client(plan) if driver else plan
    for label in ("identifier", "repeated", "missing", "unindexed"):
        c = qe.Catalog(side + label)
        c.listed(qe.RECORDS, False)
        metadata(c, label)
        plan = History(PREFIX + label, tuple(c.steps), "replica")
        yield client(plan) if driver else plan
