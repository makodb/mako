"""Bounds for field versus constant expression comparisons on ordered indexes."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from explain_groups_cases import normalize as aggregation
from text_explain_cases import normalize as read

DB = "explain_expression_indexes"
DATA = [{"_id": 0}, *({"_id": i, "k": k} for i, k in enumerate(
    [None, -2, 0, 1, 1., 3, "abc", "def", True, {"a": 1}], 1))]
SCHEMAS = [
    (None, {}, []), ({"k": 1}, {}, []), ({"k": -1}, {}, []),
    ({"k": 1}, {}, [{"_id": 11, "k": [0, 1]}]), ({"k": 1}, {"sparse": True}, []),
    ({"k": 1, "other": -1}, {}, []),
]


def setup(name, key, options, extra):
    yield {"insert": name, "documents": [*DATA, *extra]}
    if key:
        yield {"createIndexes": name, "indexes": [{"name": "by_k", "key": key, **options}]}


def filters():
    for op in ("$eq", "$lt", "$lte", "$gt", "$gte", "$ne"):
        for i, value in enumerate([1, "abc", None, 300, True, [1, 2], {"$add": [1, 2]}]):
            for j, pair in enumerate([["$k", value], [value, "$k"]]):
                yield f"{op[1:]}-{i}-{j}", {"$expr": {op: pair}}


def plans(name, changes):
    for i, (label, query) in enumerate(filters()):
        for j, body in enumerate([{"find": name, "filter": query}, {"count": name, "query": query},
                                  aggregate([{"$match": query}], source=name)]):
            level = "executionStats" if i % 2 else "allPlansExecution"
            yield f"{name}-{label}-{j}", changes, {"explain": body, "verbosity": level}
            changes = []


def results(name):
    for label, query in filters():
        # Preserve scan order to detect changes in physical index selection.
        yield f"{name}-{label}-rows", aggregate([{"$match": query}], 2, name), []


def normalize(db, command, reply):
    if "aggregate" in command["explain"]:
        aggregation(db, command, reply)
    else:
        read(db, command, reply)


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, schema in enumerate(SCHEMAS):
                name = f"rows{i}"
                commands = plans(name, list(setup(name, *schema)))
                records.extend(capture_commands(address, client, DB, commands, normalize, independent_setups=True))
                records.extend(capture_pipeline(address, client, DB, [], results(name)))
        finally:
            conn.drop_database(DB)
    return records


def explain_expression_indexes_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
