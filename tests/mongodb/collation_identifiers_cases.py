"""BSON comparison keys and stored identities can differ even on point reads."""
from bson import BSON, Int64, Regex

from aggregation_replay import aggregate, capture_wire, compare_pipeline
from collation_indexes_cases import SIMPLE, WEAK
from transaction_generic_wire_cases import frame

DB = "collation_identifiers"
NUMERIC = {**WEAK, "numericOrdering": True}
DEFAULTS = [WEAK, NUMERIC, {"locale": "sv", "strength": 1}, {"locale": "tr", "strength": 2}]
IDS = ["a", "ä", "Z", "İ", "i", 4, "key10", "key2", {"x": "a"}, {"foo": {"v": "Zoë"}},
       {"X": "a"}, "家", "Á", "I", "z", "key02", {"x": "A"}, {"foo": {"v": "Zoe"}}, Int64(4)]
QUERIES = [
    {}, {"_id": "A"}, {"_id": "ä"}, {"_id": {"x": "A"}}, {"_id": {"$eq": "z"}},
    {"_id": {"$gte": "I"}}, {"_id": {"$in": ["Z", "i", "A", "key002"]}},
    {"_id": Regex("^k")}, {"_id": 4}, {"_id": {"$lt": "key10"}},
]


def operations(name, spec):
    yield "create", {"create": name, "collation": spec}
    yield "insert", {"insert": name, "documents": [{"_id": v, "n": i} for i, v in enumerate(IDS)],
                     "ordered": False}
    meta = {"k": {"$meta": "indexKey"}}
    for i, query in enumerate(QUERIES):
        for j, opts in enumerate([{}, {"hint": "_id_"}, {"showRecordId": True},
                                  {"hint": {"_id": 1}, "collation": SIMPLE},
                                  {"collation": SIMPLE}, {"sort": {"_id": -1}}]):
            base = {"find": name, "filter": query, **opts}
            yield f"return-{i}-{j}", {**base, "returnKey": True}
            yield f"meta-{i}-{j}", {**base, "projection": meta}
            if j in (0, 1, 3, 4):
                stages = [{"$match": query}, {"$project": meta}]
                yield f"project-{i}-{j}", aggregate(stages, 101, name, **opts)
    yield "reindex", {"reIndex": name}
    clone = name + "_capped"
    yield "clone", {"cloneCollectionAsCapped": name, "toCollection": clone, "size": 32768}
    yield "convert", {"convertToCapped": name, "size": 32768}
    for coll in [name, clone]:
        yield f"indexes-{coll}", {"listIndexes": coll}
        yield f"duplicate-{coll}", {"insert": coll, "documents": [{"_id": "A"}]}
        yield f"natural-{coll}", {"find": coll}
        yield f"keys-{coll}", {"find": coll, "hint": "_id_", "returnKey": True}
        yield f"alias-{coll}", {"find": coll, "filter": {"_id": "KEY02"}}


def requests():
    for i, spec in enumerate(DEFAULTS):
        for label, command in operations(f"c{i}", spec):
            yield f"{label}-c{i}", frame(BSON.encode({**command, "$db": DB}))


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_wire(address, requests(), raw=True)
            for row in records:
                body = row["expected"]["body"]
                assert not body.get("cursor", {}).get("id", 0)
            return records
        finally:
            conn.drop_database(DB)


def collation_identifiers_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
