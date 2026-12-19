"""Explain distinct index seeks for key-only, first and last groups."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, SORT, BY_ID, BY_KEY, plans
from explain_groups_cases import GLOBAL, COUNT, ADD, normalize
from explain_count_cases import INDEX, NAMED, prepare

DB = "explain_group_distinct"
ASC = {"$sort": {"k": 1}}
ONE = {"$limit": 1}
KEY = {"$group": {"_id": "$k"}}
FIRST = {"$group": {"_id": "$k", "v": {"$first": "$n"}}}
LAST = {"$group": {"_id": "$k", "v": {"$last": "$n"}}}
ROOT = {"$group": {"_id": "$k", "v": {"$first": "$$ROOT"}}}
IDENTIFIER = {"$group": {"_id": "$_id"}}
BOTH = {"$group": {"_id": "$k", "a": {"$first": "$n"}, "b": {"$last": "$n"}}}
MULTI = {"$group": {"_id": "$k", "a": {"$first": "$n"}, "b": {"$first": "$x"}}}
GROUPS = [
    KEY, FIRST, LAST, ROOT, MULTI, BOTH,
    {"$group": {"_id": "$k", "v": {"$last": "$_id"}}},
    {"$group": {"_id": "$k", "v": {"$first": "$k"}}},
    {"$group": {"_id": "$k", "v": {"$first": 1}}},
    {"$group": {"_id": "$k", "v": {"$first": {"$add": ["$n", 1]}}}},
]
IDENTIFIERS = [IDENTIFIER, {"$group": {"_id": "$_id", "v": {"$first": "$n"}}},
               {"$group": {"_id": "$_id", "v": {"$last": "$n"}}}]


def bounded():
    for i, key in enumerate(["_id", "k"]):
        for j, condition in enumerate([{"$in": [0, 2]}, {"$in": [0, 12, 45]}, {"$ne": 1},
                                        {"$in": [1, 2, 4, 6, 8]}, {"$gt": 0}]):
            for k, op in enumerate([BOTH, COUNT, GLOBAL]):
                yield f"bounds-{i}-{j}-{k}", [{"$match": {key: condition}}, op], {}
    for i, key in enumerate([{"label": "$k"}, "$current.k", "$root.k", "$$CURRENT.k", "$$ROOT.k"]):
        for j, op in enumerate(["$first", "$last"]):
            yield f"key-{i}-{j}", [{"$group": {"_id": key, "n": {op: "$n"}}}], {}


def fixed_prefix():
    for i, predicate in enumerate([{"n": 1}, {"n": 8, "k": 1}, {"n": 6, "k": {"$gte": 1}},
                                   {"n": {"$in": [1, 2]}}, {"n": {"$gte": 1}}]):
        for j, start in enumerate([[], [ASC], [BY_KEY]]):
            for k, op in enumerate([KEY, FIRST, LAST, ROOT, BOTH]):
                yield f"prefix-{i}-{j}-{k}", [{"$match": predicate}, *start, op], {}


def pipelines(index):
    for i, prefix in enumerate([[], [BY_ID], [{"$sort": {"_id": 1}}], [{"$match": {"_id": 2}}],
                                [{"$match": {"_id": {"$gte": 2}}}], [{"$match": {"_id": {"$in": [2, 5]}}}]]):
        for j, op in enumerate(IDENTIFIERS):
            yield f"id-{i}-{j}", [*prefix, op], {}
    if not index:
        return
    if next(iter(index["key"])) == "n":
        yield from fixed_prefix()
        return
    yield from bounded()
    predicates = [{"k": 2}, {"k": 0}, {"k": {"$lt": 2}}, {"k": {"$gte": 1}}, {"k": 55},
                  {"k": {"$in": [0, 2]}}, {"k": {"$ne": 1}}, {"k": 1, "n": 2}, {"n": 2}]
    for i, prefix in enumerate([[], [ASC], [BY_KEY], *[[{"$match": p}] for p in predicates],
                                [{"$match": {"k": {"$gte": 1}}}, BY_KEY]]):
        for j, group in enumerate(GROUPS):
            yield f"scan-{i}-{j}", [*prefix, group], {}
    for i, group in enumerate([KEY, FIRST, LAST, ROOT]):
        for j, after in enumerate([[ONE], [SKIP, LIMIT], [GLOBAL], [ADD], [SORT, ONE], [PROJECT], [COUNT]]):
            yield f"suffix-{i}-{j}", [group, *after], {}
        for j, opts in enumerate([{"hint": "category"}, {"hint": {"$natural": -1}},
                                  {"hint": index["key"]}, {"allowDiskUse": False}]):
            yield f"options-{i}-{j}", [group], opts
        for j, prefix in enumerate([[LIMIT], [SKIP], [SORT], [PROJECT], [BY_KEY, ONE]]):
            yield f"other-{i}-{j}", [*prefix, group], {}
    if len(index["key"]) == 2:
        for i, direction in enumerate([1, -1]):
            order = {"$sort": {"k": direction, "n": -direction}}
            for j, group in enumerate(GROUPS):
                yield f"compound-{i}-{j}", [order, group], {}


def cases():
    for name, options, index in [
        ("fixed", {}, {"name": "category", "key": {"n": 1, "k": -1}}),
        ("plain", {}, None), ("indexed", {}, INDEX), ("mixed", {"clusteredIndex": NAMED}, INDEX),
        ("descending", {}, {"name": "category", "key": {"k": -1}}),
        ("compound", {}, {"name": "category", "key": {"k": 1, "n": -1}}),
        ("reverse", {}, {"name": "category", "key": {"k": -1, "n": 1}}),
    ]:
        setup = list(prepare(name, options, True, [index] if index else []))
        for label, body in plans(name, pipelines(index)):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_group_distinct_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
