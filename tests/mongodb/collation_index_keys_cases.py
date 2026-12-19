"""Raw OP_MSG checks for index metadata, including non-UTF-8 comparison keys."""
from bson import BSON

from aggregation_replay import aggregate, capture_wire, compare_pipeline
from collation_index_reads_cases import KINDS, SIMPLE, index
from transaction_generic_wire_cases import frame

DB = "collation_index_keys"


def requests():
    for name, _, spec, options in KINDS:
        for i, collation in enumerate([spec, SIMPLE, {"locale": "sv", "strength": 1}]):
            for j, query in enumerate([{"a": {"$exists": True}}, {"a": "a"}, {"a": {"$gte": "a"}}]):
                query.update(options.get("partialFilterExpression", {}))
                opts = {"hint": "x", "collation": collation}
                meta = {"k": {"$meta": "indexKey"}}
                for k, command in enumerate([
                    {"find": name, "filter": query, "returnKey": True, **opts},
                    {"find": name, "filter": query, "projection": meta, **opts},
                    aggregate([{"$match": query}, {"$project": meta}], 101, name, **opts),
                ]):
                    yield f"keys-{name}-{i}-{j}-{k}", frame(BSON.encode({**command, "$db": DB}))


def setup():
    words = ["A", "a", "école", "ÉCOLE", "東", "ø", "δ", "ß", "🦊", "a\0b", "10", "2"]
    for name, key, spec, opts in KINDS:
        docs = []
        for i, word in enumerate(words):
            value = [word, "xy"] if name == "array" else {"v": word} if name == "object" else word
            docs.append({"_id": i, "a": value, "m": "y" if i % 2 else "Y"})
        yield {"insert": name, "documents": docs}
        yield index(name, key, collation=spec, **opts)


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
    try:
        changes = list(setup())
        with client(address) as conn:
            for change in changes:
                assert not conn[DB].command(change).get("writeErrors")
        records = capture_wire(address, requests(), raw=True)
        records[0]["setup"] = [{**item, "$db": DB} for item in changes]
        for row in records:
            body = row["expected"]["body"]
            assert body["ok"] == 0 or body["cursor"]["id"] == 0
        return records
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_index_keys_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
