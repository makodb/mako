"""Strict v1 and the required unstable child of create.encryptedFields."""

from . import api_strict_fields as api, encrypted_catalog as qe, placement
from .operator_trials import failure
from .terms import Contains, History, SourceReview, ok, require


SUITE = "strict-encrypted-fields"
PREFIX = "api_encrypted_field_"
TEST = "api.unstable_schema"
MISSING = "api.schema_required"
FIRST = "api.schema_strict_first"
CONTROL = "api.strict_schema"
CLIENT = "client.strict_schema"
ALTERNATIVE = "client.schema_strict_first"
STATES = {**qe.STATES, "eccCollection": qe.OLD_CACHE}


def catalog(db, exists):
    # The database is unique. Check its entire collection list, including
    # any state collection even if it was given an unexpected name.
    rows = []
    if exists:
        rows.append(Contains({"name": qe.RECORDS, "type": "collection", "options": {}}))
    return api.command(CONTROL, db, {"listCollections": 1},
                       placement.cursor(rows, db + ".$cmd.listCollections"))


def trials():
    # No descendant is present in the empty fields array. Only the
    # required array itself can be the first unstable field here.
    yield "fields", {"fields": []}
    yield "declaration", qe.encrypted()
    yield "missing", {}
    for key, value in STATES.items():
        yield key, {key: value, "fields": []}
        yield key + "_alone", {key: value}


def history(label, schema, *, driver):
    db = ("c_" if driver else "w_") + PREFIX + label.lower()
    create = {"create": qe.RECORDS}
    body = {**create, "encryptedFields": schema}
    excluded = api.excluded(TEST, db, body)
    if "fields" in schema:
        trial = excluded
    else:
        require(not schema or set(schema) < STATES.keys(), "missing required field trial")
        missing = Contains({**failure(40414).fields, "codeName": "IDLFailedToParse"})
        review = SourceReview(FIRST, excluded.expect) if schema else None
        trial = api.command(MISSING, db, body, missing, review)
    good = api.command(CONTROL, db, create, ok())
    steps = (catalog(db, False), trial, catalog(db, False), good, catalog(db, True))
    plan = History(PREFIX + label, steps)
    return api.monitored(plan, CLIENT, ALTERNATIVE) if driver else plan


def histories(*, driver):
    for label, schema in trials():
        yield history(label, schema, driver=driver)


def independent(plan, index):
    return (3 if plan.name.startswith("driver-") else 2) <= index < len(plan.steps)
