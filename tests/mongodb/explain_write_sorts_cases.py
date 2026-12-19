"""Write selection in forward, backward, natural and blocking sort order."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_count_cases import prepare, SCHEMAS
from explain_writes_cases import delete, modify, update
from text_explain_cases import normalize

DB = "explain_write_sorts"
FILTERS = [
    {}, {"n": 3}, {"n": 555}, {"_id": 2}, {"_id": {"$gt": 1}}, {"k": 1}, {"k": {"$gte": 1}},
]
SORTS = [{"_id": 1}, {"_id": -1}, {"n": 1}, {"n": -1}, {"k": 1}, {"k": -1},
         {"$natural": -1}, {"k": -1, "n": 1}]


def requests(name):
    for i, q in enumerate(FILTERS):
        for j, sort in enumerate(SORTS):
            for k, body in enumerate([
                update(name, q, sort=sort), modify(name, q, sort=sort),
                modify(name, q, None, sort=sort, fields={"n": 1}),
            ]):
                yield f"sort-{i}-{j}-{k}", body
    for i, q in enumerate([{}, {"_id": 2}, {"k": 1}, {"n": 7}]):
        for j, hint in enumerate(["_id_", {"_id": 1}, "tenant", {"$natural": 1},
                                  {"$natural": -1}, {"k": 1}, "category", "unknown"]):
            for k, body in enumerate([
                delete(name, q, hint=hint), update(name, q, hint=hint),
                modify(name, q, None, hint=hint), modify(name, q, hint=hint, sort={"n": -1}),
            ]):
                yield f"hint-{i}-{j}-{k}", body


def cases():
    for schema in [*SCHEMAS[2:], ("two", {}, True, [
            {"key": {"k": 1}, "name": "category"}, {"key": {"n": 1}, "name": "ordinal"},
    ])]:
        name = schema[0]
        setup = list(prepare(*schema))
        for i, (label, body) in enumerate(requests(name)):
            yield f"{name}-{label}", setup, {"explain": body, "verbosity": "executionStats"}
            setup = []
            if label.startswith("sort-") and name in {"indexed", "mixed", "two"}:
                yield f"{name}-{label}-trial", [], {"explain": body, "verbosity": "allPlansExecution"}
            if i % 3 == 0:
                yield f"{name}-{label}-plan", [], {"explain": body, "verbosity": "queryPlanner"}
        yield f"{name}-final", [], {"count": name}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_write_sorts_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
