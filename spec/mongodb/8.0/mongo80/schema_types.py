"""Empty catalog declarations for every public BSON name and indexed query mode."""

from dataclasses import replace

from . import bson_types, encrypted_catalog as qe, qe_range, schema_limits as limits
from .operator_trials import WIRE, failure
from .terms import Long, SourceReview, Step, ok, require


PREFIX = "schema_types_"
SUITE = "schema-types"
NAMES = tuple(bson_types.CODES.values())
RANGE = frozenset(("date", "decimal", "double", "int", "long"))
EXCLUDED = frozenset(("object", "array", "decimal", "double"))
INVALID = {"group": "number", "case": "String", "empty": "", "code": "2"}
UNINDEXED_RESTRICTIONS = frozenset(("minKey", "maxKey", "undefined", "null"))
ADDITIONAL_EQUALITY = UNINDEXED_RESTRICTIONS | {"javascriptWithScope"}


def eligibility(c, mode):
    # A value restriction may have a narrower scope than a schema
    # restriction. Check this implication on the two original replies.
    attempt, listing = c.steps[-2:]
    require((attempt.command, listing.command) == ("create", "listCollections"), "owner creation and inspection")
    key = "qe.payload_" + mode
    c.steps[-2] = replace(attempt, review=SourceReview(key, failure(None)))
    c.steps[-1] = replace(listing, review=SourceReview(key + "_absent", qe.cursor([])))


def supported(mode, name):
    require(mode in ("equality", "range") and name in NAMES, "indexed mode and public BSON name")
    return name in RANGE if mode == "range" else name not in EXCLUDED


def declaration(mode, name, array):
    if mode == "range":
        # Keep invalid types free of any independent bound or precision
        # errors. The repair uses an int with optional bounds omitted.
        query = {"queryType": "range", "sparsity": Long(1), "contention": Long(0), "trimFactor": 1}
        if name in ("decimal", "double"):
            query.update(qe_range.Domain(name.title() + "Precision").options())
    else:
        require(mode == "equality", "equality mode")
        query = qe.QUERY
    opts = qe.encrypted(query, array=array, **qe.STATES)
    opts["fields"][0]["bsonType"] = name
    return opts


def subjects():
    for mode in ("equality", "range"):
        for array in (False, True):
            tag = mode + ("_array_" if array else "_single_")
            for name in NAMES:
                yield tag + name, mode, name, array
            for label, value in INVALID.items():
                yield tag + "invalid_" + label, mode, value, array


def history(label, mode, name, array, *, driver):
    c = qe.Catalog(("tc_" if driver else "tw_") + label.lower())
    c.listed(qe.RECORDS, False)
    opts = declaration(mode, name, array)
    rule = "qe.type_" + mode
    if name not in NAMES or not supported(mode, name):
        if name not in NAMES:
            rule = "qe.type_name"
        req = {"create": qe.RECORDS, "encryptedFields": opts, "$db": c.db}
        c.steps.append(Step((*WIRE, rule), req, failure(None)))
        for coll in (qe.RECORDS, qe.ESC, qe.ECOC):
            c.listed(coll, False)
        opts = declaration(mode, "int" if mode == "range" else "string", array)
        rule = "qe.type_" + mode
    control = {"create": qe.RECORDS, "encryptedFields": opts, "$db": c.db}
    c.steps.append(Step((*WIRE, rule), control, ok()))
    c.inspect(opts, initial=True)
    if mode == "equality" and name in ADDITIONAL_EQUALITY:
        eligibility(c, mode)
    return replace(c.finish(), name=PREFIX + label)


def unindexed(name, *, driver):
    require(name in NAMES, "public BSON name")
    label = "unindexed_" + name
    c = qe.Catalog(("tc_" if driver else "tw_") + label.lower())
    c.listed(qe.RECORDS, False)
    items = [{**qe.FIELD, "bsonType": name}]
    limits.create(c, {"fields": items, **qe.STATES}, "qe.type_unindexed", ok())
    limits.inspect(c, items)
    if name in UNINDEXED_RESTRICTIONS:
        eligibility(c, "unindexed")
    return replace(c.finish(), name=PREFIX + label)


def indexed(*, driver):
    for args in subjects():
        plan = history(*args, driver=driver)
        yield limits.client(plan, "client.schema_types") if driver else plan


def histories(*, driver):
    yield from indexed(driver=driver)
    for name in NAMES:
        plan = unindexed(name, driver=driver)
        yield limits.client(plan, "client.schema_types") if driver else plan
