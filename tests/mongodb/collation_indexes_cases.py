"""MongoDB 8.0 catalog rules, uniqueness and storage for collated indexes."""

from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline
from validate_cases import normalize as normalize_validate

DB = "collation_indexes"
WEAK = {"locale": "en", "strength": 1}
SIMPLE = {"locale": "simple"}
LOCALES = [
    WEAK, {"locale": "fr", "strength": 2}, {"locale": "en", "numericOrdering": True},
    {"locale": "de@collation=phonebook", "strength": 1}, {"locale": "sv"},
    {"locale": "tr", "strength": 2}, {"locale": "th"}, {"locale": "fr_CA"},
    {"locale": "mt"}, {"locale": "da"}, {"locale": "en", "caseLevel": True, "strength": 1},
    {"locale": "en", "alternate": "shifted", "maxVariable": "space", "normalization": True},
    SIMPLE,
]


def index(collection, key=None, name="x", **options):
    return {"createIndexes": collection, "indexes": [{"key": key or {"a": 1}, "name": name, **options}]}


def catalog():
    for i, spec in enumerate(LOCALES):
        yield f"options_{i}", {"collation": spec}
    for i, opts in enumerate([
        {"sparse": True, "unique": True, "background": True},
        {"background": True, "unique": True, "sparse": True},
        {"sparse": False, "hidden": False, "background": False},
        {"expireAfterSeconds": 3, "hidden": True, "sparse": True},
    ]):
        yield f"binary_{i}", opts
        yield f"locale_{i}", {"collation": WEAK, **opts}
    for i, options in enumerate([
        {"key": {"a": 1, "b": -1}}, {"key": {"h": "hashed"}}, {"key": {"s": "2dsphere"}},
        {"key": {"$**": 1}}, {"key": {"w.$**": -1}}, {"sparse": True, "hidden": True},
        {"unique": True, "sparse": True, "background": True}, {"expireAfterSeconds": 30},
        {"partialFilterExpression": {"a": {"$gt": "X"}}}, {"prepareUnique": True},
    ]):
        yield f"kind_{i}", {"collation": WEAK, **options}


def bad_options():
    for spec in [None, False, 3, "simple", [], {}, {"locale": 0}, {"locale": "xy"},
                 {"locale": "en_GB"}, {"locale": ""}, {"locale": "en", "version": "4"},
                 {"locale": "en", "strength": 9}, {"locale": "fr_CA", "strength": 1},
                 {"locale": "da", "strength": 1}, {"foo": True}, {"locale": "en", "unknown": True}]:
        yield {"collation": spec}
    for key in [{"t": "text"}, {"g": "2d"}, {"_id": 1}]:
        yield {"key": key, "collation": WEAK}
    for spec in [WEAK, SIMPLE]:
        yield {"v": 1, "collation": spec}
        yield {"collation": spec, "partialFilterExpression": {"a": 1}, "sparse": True}


def definitions():
    for exists in [False, True]:
        for i, options in enumerate(bad_options()):
            name = f"invalid_{int(exists)}_{i}"
            yield name, [{"create": name}] if exists else [], index(name, **options)
    for name, options in catalog():
        yield f"create-{name}", [], index(name, **options)
    for i, options in enumerate([
        {}, {"collation": WEAK}, {"collation": SIMPLE}, {"collation": {"locale": "en"}},
        {"collation": {**WEAK, "caseLevel": False, "version": "57.1"}},
        {"collation": WEAK, "unique": True}, {"collation": WEAK, "hidden": True},
        {"collation": WEAK, "sparse": True},
    ]):
        for name in ["x", "other"]:
            coll = f"dups_{i}_{name}"
            yield coll, [index(coll, collation=WEAK)], index(coll, name=name, **options)
    for i, mark in enumerate(["YES", "yes", "yés", "no"]):
        coll = f"equiv_{i}"
        yield coll, [index(coll, collation=WEAK, partialFilterExpression={"m": "YES"})], index(
            coll, name="other", collation=WEAK, partialFilterExpression={"m": mark})
    for i, spec in enumerate(LOCALES):
        yield f"parallel-{i}", [], index("parallel", name=f"order_{i}", collation=spec)
    yield "ambiguous-drop", [], {"dropIndexes": "parallel", "index": {"a": 1}}
    yield "ambiguous-change", [], {"collMod": "parallel", "index": {"keyPattern": {"a": 1}, "hidden": True}}
    yield "ambiguous-count", [], {"count": "parallel", "hint": {"a": 1}, "collation": WEAK}
    name = "altered"
    for i, options in enumerate([
        {"hidden": True}, {"hidden": False}, {"prepareUnique": True}, {"unique": True},
    ]):
        initial = [index(name, collation=WEAK)] if i == 0 else []
        yield f"change-{i}", initial, {"collMod": name, "index": {"name": "x", **options}}
    yield "enforced", [], {"insert": name, "documents": [{"_id": 1, "a": "a"}, {"_id": 2, "a": "A"}]}
    yield "rebuilt", [], {"reIndex": name}
    yield "rebuilt-enforced", [], {"insert": name, "documents": [{"_id": 3, "a": "ä"}]}
    yield "dropped", [], {"dropIndexes": name, "index": "x"}
    yield "removed", [], {"insert": name, "documents": [{"_id": 3, "a": "ä"}]}


def unique():
    values = ["a", "A", "ä", "Å", "aa", "a a", "æ", "AE", "a2", "a02", "i", "I", "İ",
              "z", "Z", "café", "cafe", "cafe\u0301", "", "", 3, 3, {"v": "a"}, {"v": "A"}]
    for i, spec in enumerate(LOCALES):
        name = f"unique_{i}"
        for j, value in enumerate(values):
            setup = [] if j else [index(name, unique=True, collation=spec)]
            yield f"item-{i}-{j}", setup, {
                "insert": name, "documents": [{"_id": j, "a": value}],
            }
        yield f"validate-{i}", [], {"validate": name}
        yield f"update-{i}", [], {"update": name, "updates": [
            {"q": {"_id": 4}, "u": {"$set": {"a": "Á"}}},
        ]}
        yield f"remove-{i}", [], {"delete": name, "deletes": [{"q": {"_id": 0}, "limit": 1}]}
        yield f"again-{i}", [], {"insert": name, "documents": [{"_id": -1, "a": "A"}]}
        yield f"final-{i}", [], {"validate": name}
    for i, opts in enumerate([
        {"key": {"x": 1, "a": -1, "b": 1}}, {"partialFilterExpression": {"m": "YES"}}, {"sparse": True},
    ]):
        name = f"multi_{i}"
        yield f"batch-{i}", [index(name, collation=WEAK, unique=True, **opts)], {
            "insert": name, "ordered": False, "documents": [
                {"_id": j, "m": m, "x": "yo", "a": a, "b": 0}
                for j, (m, a) in enumerate([("Yes", ["A", "a", "Ä"]), ("YES", "a"),
                                             ("no", "A"), ("yés", ["z", "a"]), ("YES", "Y")])
            ]}
        yield f"multikey-{i}", [], {"validate": name}


def listings():
    for name in [name for name, _ in catalog()] + ["parallel"]:
        for batch in [1, 101]:
            yield f"list-{name}-{batch}", {"listIndexes": name, "cursor": {"batchSize": batch}}, []
    for i in range(len(LOCALES)):
        yield f"content-{i}", {"find": f"unique_{i}", "sort": {"_id": 1}}, []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        records = capture_commands(address, client, DB, definitions())
        records += capture_commands(address, client, DB, unique(), normalize=normalize_validate)
        records += capture_pipeline(address, client, DB, [], listings())
        return records
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
