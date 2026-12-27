"""DBRef is an embedded BSON document. Its conventional field order matters on encoding."""

from . import fail_points
from .bson_time import PROFILE, call
from .client import ClientHistory
from .driver_helpers import Program
from .pool_events import Check
from .terms import Binary, Contains, Long, Millis, ObjectId, Timestamp, require

SUITE = "dbrefs"
SOURCE = "drivers/dbref/dbref.md"
C_TEST = "src/libbson/tests/test-validate.generated.c"
CORE = ("$ref", "$id", "$db")
OID = ObjectId(bytes.fromhex("60a6fe9a54f4180c86309efa"))
BASE = {"$ref": "coll0", "$id": 1}
FULL = {**BASE, "$db": "db0"}
CASES = {
    "basic": ({"$ref": "coll0", "$id": OID}, BASE, {"$ref": "coll0", "$id": None}, FULL),
    "extra": ({**FULL, "foo": "bar"}, {**BASE, "foo": True, "bar": False},
              {**BASE, "meta": {"foo": 1, "bar": 2}}, {**BASE, "$foo": "bar"}, {**BASE, "foo.bar": 0}),
    "reorder": ({"$id": 1, "$ref": "coll0"}, {"$db": "db0", **BASE}, {"foo": 1, "$id": 1, "$ref": "coll0"},
                {"foo": 1, **FULL}, {"foo": 1, **FULL, "bar": 1}),
    "missing": ({"$ref": "coll0"}, {"$id": OID}, {"$db": "db0"}),
    "type": ({"$ref": True, "$id": 1}, {**BASE, "$db": 1}),
}
PROBES = {
    "null_db": ({**BASE, "$db": None},),
    "names": ({"$ref": "", "$id": False, "$db": ""}, {"$ref": "c.0", "$id": 0, "$db": "a.b"}),
    "identity": tuple({"$ref": "coll0", "$id": value} for value in
                      (Long(1), True, [1, 2], {"alpha": 1, "beta": 2}, Binary(b"\x00\x01"), Millis(1000),
                       Timestamp(100 << 32 | 1))),
}


def valid(doc):
    return (type(doc.get("$ref")) is str and "$id" in doc and
            ("$db" not in doc or type(doc["$db"]) is str))


def normalize(doc):
    require(valid(doc), "expected present DBRef fields of the correct BSON types")
    return {**{key: doc[key] for key in CORE if key in doc}, **{k: v for k, v in doc.items() if k not in CORE}}


def pairs(doc):
    return [[k, v] for k, v in doc.items()]


def program(group, number, doc):
    name = f"dbref_{group}_{number}"
    # Keep the incoming order explicit in both the history digest and the predicate.
    req = {"database": "refs", "collection": "records", "input": pairs(doc)}
    expected = {"stored": pairs(doc), "sameBytes": True, "typed": valid(doc)}
    if valid(doc):
        output = pairs(normalize(doc))
        expected.update(encoded=output, exposed=output,
                        attributes=[doc["$ref"], doc["$id"], doc.get("$db")])
        if group != "reorder":
            req["construct"] = True
            expected["constructed"] = output
    else:
        expected.update(encoded=pairs(doc))
        if group == "type":
            req["construct"] = True
            expected["constructorError"] = True
    step = Check("find", req, ("client.dbref_" + group,), Contains(expected))
    return Program(name, (step,), fail_points.PROFILE, SUITE, number)


def dereference(name, index):
    target = "db0" if name == "named" else "refs"
    value = FULL if name in ("named", "foreign") else BASE
    rows = [] if name == "missing" else [{"_id": 1, "value": "found"}]
    req = {"database": "refs", "collection": "records", "input": pairs(value),
           "resolve": target, "targetRows": rows}
    events = [{"databaseName": "refs", "command": Contains({"find": "records", "filter": {"_id": 1}})}]
    out = {"typed": True, "events": events, "attributes": ["coll0", 1, value.get("$db")]}
    if name == "foreign":
        out.update(databaseError=True)
    else:
        events.append({"databaseName": target, "command": Contains({"find": "coll0", "filter": {"_id": 1}})})
        out.update(resolved=rows[0] if rows else None)
    step = Check("find", req, ("client.dbref_" + ("foreign" if name == "foreign" else "resolve"),), Contains(out))
    return Program("dbref_resolve_" + name, (step,), fail_points.PROFILE, SUITE, index)


def histories():
    reads = [program(group, number, doc) for group, docs in {**CASES, **PROBES}.items()
             for number, doc in enumerate(docs, 1)]
    return [*reads, *(dereference(name, i) for i, name in enumerate(("local", "named", "missing", "foreign")))]


def validations(rows):
    """Default BSON validity and opt-in key checks make different claims on the same bytes."""
    programs = []
    for row in rows:
        source = Binary(bytes.fromhex(row["bson"]))
        control = call("validate_with_error", "client.dbref_bson", {"accepted": True}, source=source, flags=0)
        expect = {"accepted": row["valid"], "code": row["code"], "message": row["message"]}
        if not row["valid"]:
            expect.update(invalid=True, offset=row["offset"])
        rule = "client.dbref_valid" if row["valid"] else "client.dbref_rejected"
        check = call("validate_with_error_and_offset", rule, expect, source=source, flags=row["flags"])
        programs.append(ClientHistory("bson-dbref-" + row["case"].replace("/", "-"), (control, check), profile=PROFILE))
    return programs
