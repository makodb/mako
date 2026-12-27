"""First and last values, prefix order and cursor continuation across distinct seeks."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from explain_aggregate_cases import BY_KEY, BY_ID, SKIP, PROJECT
from explain_group_distinct_cases import (
    INDEX, NAMED, ASC, ONE, FIRST, LAST, ROOT, KEY, BOTH, GROUPS, IDENTIFIERS, GLOBAL, COUNT, prepare,
)

DB = "group_distinct"
NAMED_KEY = {"$group": {"_id": {"key": "$k"}, "n": {"$last": "$n"}}}
MISSING = {"$group": {"_id": "$k", "a": {"$first": "$absent"}}}
KEYS = [g for g in GROUPS if g != BOTH] + [NAMED_KEY, MISSING]


def cases(name, options, index):
    if not options:
        for i, start in enumerate([[], [BY_ID], [{"$match": {"_id": {"$gte": 2}}}],
                                   [{"$match": {"_id": {"$in": [2, 5, 8]}}}]]):
            for j, group in enumerate(IDENTIFIERS):
                for batch in [0, 1, 101]:
                    cmd = aggregate([*start, group], batch, name)
                    yield f"{name}-id-{i}-{j}-{batch}", cmd, []
    predicates = [{"k": 0}, {"k": 1}, {"k": 55}, {"k": {"$lte": 1}}, {"k": {"$gte": 1}},
                  {"k": {"$ne": 1}}, {"k": {"$in": [0, 2]}}]
    inputs = [[], [ASC], [BY_KEY], *[[{"$match": spec}] for spec in predicates],
              [{"$match": {"k": {"$gte": 1}}}, BY_KEY]]
    if len(index["key"]) == 2:
        inputs += [[{"$sort": {"k": d, "n": -d}}] for d in [1, -1]]
    for i, prefix in enumerate(inputs):
        for j, group in enumerate(KEYS):
            for batch in [0, 1, 101]:
                yield f"{name}-key-{i}-{j}-{batch}", aggregate([*prefix, group], batch, name), []
    for i, group in enumerate([KEY, FIRST, LAST, ROOT]):
        for j, tail in enumerate([[SKIP], [ONE], [GLOBAL], [PROJECT], [COUNT], [BY_ID, ONE]]):
            for k, opts in enumerate([{}, {"hint": "category"}, {"hint": index["key"]}]):
                yield f"{name}-end-{i}-{j}-{k}", aggregate([group, *tail], 1, name, **opts), []


def compound_values(name, reverse):
    values = [None, -3, 0, 2.5, "Z", "z", "É", False, {"a": 1}]
    rows = [{"_id": i, "tenant": i % 2, "n": i, "k": values[(i // 2) % len(values)]}
            for i in range(72)]
    setup = [{"create": name}, {"insert": name, "documents": rows},
             {"createIndexes": name, "indexes": [
                 {"name": "tenant", "key": {"tenant": 1, "k": reverse, "n": -reverse}},
             ]}]
    cases = []
    for i, predicate in enumerate([{"tenant": 1}, {"tenant": 0, "k": {"$gte": 0}},
                                   {"tenant": 1, "k": {"$in": [0, "z", "É"]}},
                                   {"tenant": 1, "k": {"$ne": False}}]):
        for j, start in enumerate([[], [BY_KEY], [ASC], [{"$sort": {"k": -1, "n": 1}}]]):
            for k, group in enumerate([KEY, FIRST, LAST, ROOT, NAMED_KEY]):
                query = aggregate([{"$match": predicate}, *start, group], 2, name)
                cases.append((f"{name}-{i}-{j}-{k}", query, []))
    return setup, cases


def pages(name, start, group, batch, change):
    n = 96
    setup = [{"create": name}, {"insert": name, "documents": [
        {"_id": i, "k": i // 2, "n": i} for i in range(n * 2)
    ]}, {"createIndexes": name, "indexes": [INDEX]}]
    changes = [
        {"update": name, "updates": [{"q": {}, "u": {"$inc": {"n": 1000}}, "multi": True}]},
        {"delete": name, "deletes": [{"q": {}, "limit": 0}]},
        {"dropIndexes": name, "index": "category"},
    ]
    return setup, [(name, aggregate([*start, group], batch, name), [changes[change]])]


def capture(address, client):
    records = []

    def record(setup, stream):
        part = capture_pipeline(address, client, DB, setup, stream)
        part[0] = {"freshStore": True, **part[0]}
        records.extend(part)

    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for name, options, index in [
                ("indexed", {}, INDEX), ("mixed", {"clusteredIndex": NAMED}, INDEX),
                ("descending", {}, {"name": "category", "key": {"k": -1}}),
                ("compound", {}, {"name": "category", "key": {"k": 1, "n": -1}}),
                ("reverse", {}, {"name": "category", "key": {"k": -1, "n": 1}}),
            ]:
                record(list(prepare(name, options, True, [index])), cases(name, options, index))
            record(*compound_values("fixed", 1))
            record(*compound_values("fixed_reverse", -1))
            for i, (prefix, group) in enumerate([([], FIRST), ([ASC], LAST), ([BY_KEY], ROOT)]):
                for batch in [0, 1, 32, 35]:
                    for change in range(3):
                        record(*pages(f"page_{i}_{batch}_{change}", prefix, group, batch, change))
            return records
        finally:
            conn.drop_database(DB)


def group_distinct_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
