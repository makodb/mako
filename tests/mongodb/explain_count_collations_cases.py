"""Count plans can store ICU comparison bytes as BSON strings in index bounds."""
from aggregation_replay import capture_commands, compare_pipeline
from bulk_write_cases import raw_command
from collation_indexes_cases import LOCALES, SIMPLE
from explain_collation_bounds_cases import DOCS
from text_explain_cases import normalize

DB = "explain_count_collations"


def cases():
    for i, locale in enumerate([SIMPLE, *LOCALES[:6]]):
        name = f"counts{i}"
        setup = [{"create": name, "collation": locale}, {"insert": name, "documents": DOCS},
                 {"createIndexes": name, "indexes": [{"key": {"k": -1}, "name": "word"}]}]
        for field in ["_id", "k"]:
            hint = "_id_" if field == "_id" else "word"
            a, b, c = ("ROW1", "row2", "row10") if field == "_id" else ("A", "B", "ß")
            for j, cond in enumerate([
                {"$eq": a}, {"$in": [a, b, c]}, {"$ne": b}, {"$lt": b}, {"$gt": a},
                {"$gte": a, "$lte": c}, {"$in": ["Z", "A", "a"]}, {"$gte": ""},
                {"$eq": "Ö"}, {"$eq": "😀"}, {"$eq": "x02"}, {"$lte": "é"},
                {"$eq": "a\0b"}, {"$eq": "東"}, {"$lt": ""}, {"$gte": "ø"},
            ]):
                for k, opts in enumerate([{}, {"hint": hint}, {"hint": hint, "limit": 3, "skip": 1},
                                          {"hint": hint, "collation": SIMPLE}]):
                    body = {"count": name, "query": {field: cond}, **opts}
                    for level in ["queryPlanner", "allPlansExecution"]:
                        yield f"{name}-{field}-{j}-{k}-{level}", setup, {"explain": body, "verbosity": level}
                        setup = []


def capture(address, client):
    def send(db, body):
        if "explain" in body:
            # Decode only the envelope. Keep startKey and endKey verbatim.
            return dict(raw_command(address, db.name, body))
        return db.command(body)

    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize,
                                    send=send, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_count_collations_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
