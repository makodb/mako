"""Compare index-bound text and counted keys on non-binary indexes."""
from aggregation_replay import capture_commands, compare_pipeline
from collation_indexes_cases import LOCALES, SIMPLE
from explain_aggregate_cases import aggregate
from explain_aggregate_stages_cases import normalize as aggregation
from text_explain_cases import normalize as query_result

DB = "explain_collation_bounds"
WORDS = ["a", "Á", "A", "B", "b", "ß", "ss", "É", "e", "ö", "oe", "ø", "Z", "x02", "x2", "x9", "x10", "😀"]
DOCS = [{"_id": f"row{i}", "k": word, "n": i} for i, word in enumerate(WORDS)]


def normalize(db, command, reply):
    if "aggregate" in command["explain"]:
        aggregation(db, command, reply)
    else:
        query_result(db, command, reply)


def cases():
    for i, locale in enumerate([SIMPLE, *LOCALES[:6]]):
        name = f"c{i}"
        setup = [{"create": name, "collation": locale}, {"insert": name, "documents": DOCS},
                 {"createIndexes": name, "indexes": [{"key": {"k": 1}, "name": "word"}]}]
        for field in ["_id", "k"]:
            hint = "_id_" if field == "_id" else "word"
            a, b, c = ("ROW1", "row2", "row10") if field == "_id" else ("A", "B", "ß")
            for j, cond in enumerate([
                {"$eq": a}, {"$in": [a, b, c]}, {"$ne": b}, {"$lt": b}, {"$gt": a},
                {"$gte": a, "$lte": c}, {"$in": ["Z", "A", "a"]}, {"$gte": ""},
                {"$eq": "Ö"}, {"$eq": "😀"}, {"$eq": "x02"}, {"$lte": "é"},
            ]):
                q = {field: cond}
                for t, order in enumerate([None, 1, -1]):
                    pipe = [{"$match": q}]
                    if order:
                        pipe.append({"$sort": {field: order}})
                    for k, tail in enumerate([[], [{"$limit": 3}], [{"$project": {"n": 1}}]]):
                        body = aggregate(name, [*pipe, *tail], hint=hint)
                        yield f"{name}-{field}-{j}-{t}-{k}", setup, {"explain": body, "verbosity": "executionStats"}
                        setup = []
                for op, body in [
                    ("find", {"find": name, "filter": q, "projection": {"n": 1}}),
                    ("count", {"count": name, "query": q}),
                    ("distinct", {"distinct": name, "query": q, "key": "n"}),
                ]:
                    # Binary locale keys can be raw BSON inside a count plan.
                    if op == "count" and locale != SIMPLE:
                        continue
                    yield f"{name}-{field}-{j}-{op}", [], {
                        "explain": {**body, "hint": hint}, "verbosity": "allPlansExecution"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_collation_bounds_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
