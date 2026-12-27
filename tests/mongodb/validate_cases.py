"""validate results for live records, ready indexes and catalog transitions."""
import re
from itertools import combinations

from bson import Binary, Int64

from aggregation_replay import capture_commands, compare_pipeline

DB = "validate_documents_probe"
FLAGS = ("background", "full", "enforceFastCount", "repair", "metadata", "checkBSONConformance")
ROWS = [
    {"_id": 1, "a": [1, 1, 2], "b": "b", "c": 1, "d": 3},
    {"_id": 2, "a": [1, 3, 4], "b": "a", "c": -1, "d": 4},
    {"_id": 3, "a": [], "c": 0, "d": 5},
    {"_id": Int64(2**38), "b": None, "c": 2, "d": 6},
    {"_id": "long" * 2200, "a": ["x" * 8200, "y"], "d": 7},
]
INDEXES = [
    {"key": {"a": 1}, "name": "values"},
    {"key": {"b": 1}, "name": "optional", "sparse": True},
    {"key": {"c": -1}, "name": "part", "partialFilterExpression": {"c": {"$gt": 0}}},
    {"key": {"d": -1}, "name": "unique", "unique": True},
    {"key": {"a": 1, "b": -1}, "name": "compound", "hidden": True},
    {"key": {"d": "hashed"}, "name": "hashed"},
]


def cases():
    base = {"validate": "rows"}
    missing = {"validate": "unknown"}
    yield "missing", [{"dropDatabase": 1}], base
    for i, value in enumerate([None, 1, 1.5, True, {}, [], "", "a.b", ".bad", "$field", "a\x00b", "x" * 260,
                               Binary(bytes(16), 4), Binary(b"no"), "valid"]):
        for j, extra in enumerate([{}, {"help": True}, {"background": True}, {"writeConcern": {}}]):
            yield f"target-{i}-{j}", [], {"validate": value, **extra}
    for key in FLAGS:
        for i, value in enumerate([True, False, None, 0, 1, [], {}, "yes", -1, 0.0]):
            yield f"flag-{key}-{i}", [], {**missing, key: value}
    for count in range(2, len(FLAGS) + 1):
        for i, flags in enumerate(combinations(FLAGS, count)):
            yield f"conflict-{count}-{i}", [], {**missing, **dict.fromkeys(flags, True)}
    for i, options in enumerate([
        {"help": "no"}, {"help": 1}, {"help": None}, {"help": True, "writeConcern": 1},
        {"apiVersion": "2"}, {"apiVersion": "1", "apiStrict": True}, {"apiStrict": True},
        {"apiVersion": "1", "apiStrict": False}, {"apiVersion": "1", "apiDeprecationErrors": True},
        *[{"full": True, "checkBSONConformance": value} for value in [None, False, 0, {}, ""]],
        *[{"readConcern": x} for x in [1, {}, None, {"level": "invalid"}, {"level": "majority"},
                                        {"level": "local"}, {"level": "snapshot"}, {"level": "available"}]],
        *[{"maxTimeMS": x} for x in [-1, "no", 0.5, None, 300000]],
        *[{"writeConcern": x} for x in [1, {}, {"w": 1}, None]],
    ]):
        yield f"envelope-{i}", [], {**missing, **options}

    yield "empty", [{"create": "rows"}], base
    yield "populated", [{"insert": "rows", "documents": ROWS}], base
    yield "indexed", [{"createIndexes": "rows", "indexes": INDEXES}], base
    for i, options in enumerate([
        {"checkBSONConformance": True}, {"enforceFastCount": True}, {"repair": True},
        {"metadata": True}, {"metadata": True, "extra": 1}, {"metadata": True, "repair": 0},
        {"metadata": True, "full": False}, {"metadata": True, "checkBSONConformance": False},
        {"metadata": True, "enforceFastCount": False}, {"metadata": "true"}, {"metadata": {}},
        {"apiVersion": "1"}, {"readConcern": {"level": "local"}}, {"comment": {"note": "test"}},
        {"background": True}, {"checkIndexConsistency": 1}, {"bypassDocumentValidation": True},
        {"full": True}, {"full": True, "checkBSONConformance": True},
    ]):
        yield f"indexed-{i}", [], {**base, **options}
    yield "updated", [{"update": "rows", "updates": [{"q": {"_id": 1}, "u": {
        "$set": {"a": [2, 2, 3, 4, 5], "c": 0}, "$unset": {"b": ""}}}]}], base
    yield "deleted", [{"delete": "rows", "deletes": [{"q": {"_id": 3}, "limit": 1}]}], base
    yield "index-dropped", [{"dropIndexes": "rows", "index": "compound"}], base
    yield "view", [{"create": "virtual", "viewOn": "rows", "pipeline": []}], {"validate": "virtual"}
    yield "view-metadata", [], {"validate": "virtual", "metadata": True}
    yield "view-catalog", [], {"validate": "system.views", "metadata": True}
    yield "recreated", [{"drop": "rows"}, {"create": "rows"}], base
    for i, (validator, action, level) in enumerate([
        ({"x": {"$gt": 0}}, "error", "strict"),
        ({"x": {"$gt": 0}}, "warn", "strict"),
        ({"x": {"$gt": 0}}, "error", "moderate"),
        ({"x": {"$gt": 0}}, "error", "off"),
        ({"$jsonSchema": {"required": ["x"], "properties": {"x": {"bsonType": "string"}}}}, "error", "strict"),
    ]):
        name = f"schema{i}"
        yield f"schema-{i}", [
            {"create": name, "validator": validator, "validationAction": action, "validationLevel": level},
            {"insert": name, "documents": [{"_id": 1, "x": "x"}, {"_id": 2, "x": 1}, {"_id": 3}],
             "bypassDocumentValidation": True}
        ], {"validate": name}
        yield f"schema-bson-{i}", [], {"validate": name, "checkBSONConformance": True}
        yield f"schema-options-{i}", [], {"validate": name, "metadata": True}
    yield "dropped", [{"dropDatabase": 1}], base


def normalize(db, command, reply):
    if "ns" not in reply:
        return
    name = command["validate"]
    assert reply["ns"] == f"{db.name}.{name}"
    catalog = next(db.list_collections(filter={"name": name}))
    assert reply["uuid"] == catalog["info"]["uuid"] and reply["uuid"].subtype == 4
    reply["uuid"] = Binary(bytes(16), 4)
    if not (command.get("full") or command.get("enforceFastCount")):
        return
    # WiredTiger can report transient verification warnings on tables that
    # are in use. Check their exact form before removing storage-specific IDs.
    transient = re.compile(
        r"Could not complete validation of table:(?:index|collection)-\d+-\d+\. "
        r"This is a transient issue as the collection was actively in use by other operations\."
    )
    for details in [reply, *reply["indexDetails"].values()]:
        if "warnings" in details:
            details["warnings"] = [w for w in details["warnings"] if not transient.fullmatch(w)]
            if not details["warnings"] and details is not reply:
                del details["warnings"]


def capture(address, client):
    return capture_commands(address, client, DB, cases(), normalize=normalize)


def validate_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
