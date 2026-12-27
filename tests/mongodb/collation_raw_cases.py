"""Compare exact wire replies when locale comparison keys contain non-UTF-8 bytes."""

from bson import BSON

from aggregation_replay import aggregate, capture_wire, compare_pipeline
from collation_reads_cases import OPTIONS
from transaction_generic_wire_cases import frame

DB = "collation_raw"


def capture(address, client):
    words = ["A", "a", "école", "ÉCOLE", "東", "ø", "δ", "ß", "🦊", "a\0b", "10", "2"]
    docs = [{"_id": i, "k": word, "nested": {"x": word}} for i, word in enumerate(words)]
    setup = [{"insert": "c", "documents": docs, "$db": DB}]
    with client(address) as conn:
        conn.drop_database(DB)
        conn[DB].c.insert_many(docs)
    cases = []
    try:
        for i, spec in enumerate(OPTIONS):
            for field in ("k", "nested", "nested.x"):
                key = {field: 1, "_id": -1}
                project = {"key": {"$meta": "sortKey"}}
                for command in [
                    {"find": "c", "sort": key, "projection": project, "collation": spec},
                    aggregate([{"$sort": key}, {"$project": project}], 101, "c", collation=spec),
                ]:
                    request = frame(BSON.encode({**command, "$db": DB}))
                    cases.append((f"{next(iter(command))}-{i}-{field}", request))
        records = capture_wire(address, cases, raw=True)
        records[0]["setup"] = setup
        for row in records:
            body = row["expected"]["body"]
            assert body["ok"] == 0 or body["cursor"]["id"] == 0
        return records
    finally:
        with client(address) as conn:
            conn.drop_database(DB)


def collation_raw_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
