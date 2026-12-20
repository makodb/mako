"""Apply only the parts of a predicate that survive redaction."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from explain_aggregate_cases import plans, PROJECT, SORT
from explain_aggregate_stages_cases import SET
from explain_bucket_stages_cases import REDACT, TREE, PRUNE
from explain_count_cases import INDEX, NAMED, prepare
from explain_facets_cases import normalize

DB = "explain_redact_filters"
FILTERS = [
    {"k": 2},
    {"_id": 1},
    {"k": {"$eq": None}},
    {"k": {"$ne": 1}},
    {"k": {"$ne": None}},
    {"k": {"$gt": 0, "$lt": 3}},
    {"k": {"$in": [1, 2]}},
    {"k": {"$in": [1, None]}},
    {"k": {"$nin": [1]}},
    {"k": {"$exists": True}},
    {"k": {"$exists": False}},
    {"k": {"$type": "int"}},
    {"k": {"$mod": [2, 1]}},
    {"k": {"$bitsAllSet": 2}},
    {"k": {"$size": 1}},
    {"k": {"$regex": "foo"}},
    {"k": {"$not": {"$gt": 0}}},
    {"k": {"$all": [1, 2]}},
    {"k": {"$elemMatch": {"$gt": 0}}},
    {"k": [1]},
    {"k": {"a": 1}},
    {"x.0": 1},
    {"x.k": 2},
    {"x.00": 2},
    {"x.1a": 2},
    {"k": True},
    {"$expr": {"$eq": ["$k", 1]}},
    {"k": 1, "n": None},
    {"$or": [{"k": 1}, {"n": None}]},
    {"$or": [{"k": 1}, {"n": 7}]},
    {"$nor": [{"k": 1}]},
    {"a": {"$gte": None}},
    {"k": {"$lt": [1]}},
    {"k": {"$gt": {"a": 1}}},
    {"k": {"$in": [1, {}]}},
    {"a": {"$in": []}},
    {"k": {"$type": "null"}},
    {"a": {"$elemMatch": {"b": 1, "c": None}}},
    {"a": {"$elemMatch": {"$gt": 1, "$ne": 2}}},
    {"a": {"$elemMatch": {"$ne": 2}}},
    {"n": {"$gt": 3, "$exists": True}},
    {"k": {"$all": [1, None]}},
    {"k": {"$all": [[2], 1]}},
    {"n": {"$gt": None}},
    {"n": {"$gte": 2, "$lt": None}},
    {"0": 1},
    {"x.-1": 1},
    {"x.0k": 1},
    {"n": {"$in": [3, 2, 1, 3]}},
    {"x": {"$elemMatch": {"$gt": 0}}},
    {"$and": [{"k": 2}, {"n": {"$ne": 1}}]},
    {"k": 1, "$or": [{"n": 2}, {"x.0": 1}]},
]


def filters():
    for i, f in enumerate(FILTERS):
        # The planner can emit the same OR branches in either order.
        # Compare execution and error behavior in reads() for those cases.
        if "$or" in f:
            continue
        match = {"$match": f}
        for j, item in enumerate([REDACT, TREE, PRUNE]):
            yield f"filter-{i}-{j}", [item, match], {}
    for i, start in enumerate([[], [SET], [PROJECT], [SORT], [{"$match": {"n": 3}}]]):
        for j, tail in enumerate([[], [SET], [SORT]]):
            yield f"prefix-{i}-{j}", [*start, REDACT, *tail, {"$match": {"k": 2}}], {}


def reads(name):
    # Early pruning can suppress an error on a document that cannot match.
    checked = {"$redact": {"$cond": [{"$eq": ["$n", 1]}, 0, "$$KEEP"]}}
    for i, f in enumerate(FILTERS):
        for j, stage in enumerate([checked, REDACT]):
            yield f"{name}-read-{i}-{j}", aggregate([stage, {"$match": f}], 1, name), []


def cases(name, schema, indexes):
    setup = list(prepare(name, schema, True, indexes))
    for label, body in plans(name, filters()):
        yield label, setup, body
        setup = []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, (schema, indexes) in enumerate([({}, []), ({}, [INDEX]), ({"clusteredIndex": NAMED}, [])]):
                name = f"docs{i}"
                records.extend(capture_commands(address, client, DB, cases(name, schema, indexes),
                                                normalize, independent_setups=True))
                records.extend(capture_pipeline(address, client, DB, [], reads(name)))
        finally:
            conn.drop_database(DB)
    return records


def explain_redact_filters_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
