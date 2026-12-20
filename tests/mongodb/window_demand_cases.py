"""Check how many rows a window reads and which inputs survive frame eviction."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from explain_aggregate_cases import plans
from explain_windows_cases import PAIR, RANK, K, N, TOTAL, normalize, window

DB = "window_demand"
EDGES = ["unbounded", -3, -1, 0, "current", 1, 2, 3]
ROWS = [{"_id": i, "g": i // 375, "k": i % 11, "n": i, "m": i // 4} for i in range(750)]
COLLECTIONS = [
    ("plain", None), ("ordered", N), ("partition", {"g": 1, "n": 1}),
]


def setup(name, key):
    yield {"insert": name, "documents": ROWS}
    if key:
        yield {"createIndexes": name, "indexes": [{"name": "ordered", "key": key}]}


def bounded(op, low, high, unit="documents"):
    return {**op, "window": {unit: [low, high]}}


def funcs():
    for kind in ["range", "documents"]:
        for low in ["unbounded", -3]:
            for high in EDGES:
                yield {"a": bounded({"$avg": "$k"}, low, high, kind)}
    for offset in [-3, 0, 1, 2, 4]:
        yield {"a": {"$shift": {"output": "$k", "by": offset, "default": -1}}}
    yield PAIR
    yield RANK
    yield TOTAL
    yield {**PAIR, "f": bounded({"$sum": "$k"}, -2, 3)}
    yield {**RANK, "f": bounded({"$max": "$k"}, -3, 2, "range")}


def specs():
    for i, out in enumerate(funcs()):
        for j, (order, part) in enumerate([(N, None), ({"m": 1}, None), (N, "$g")]):
            for size in [1, 3]:
                yield f"need-{i}-{j}-{size}", [window(out, order, part), {"$limit": size}], {}


def cases():
    for name, key in COLLECTIONS:
        changes = list(setup(name, key))
        for label, body in plans(name, specs()):
            yield label, changes, body
            changes = []


def results():
    selected = [i for i in range(len(ROWS)) if i % 375 % 128 in [0, 1, 2, 65, 125, 126, 127]
                or i % 375 in [373, 374]]
    for i, op in enumerate([
        {"$sum": "$k"}, {"$avg": "$k"}, {"$min": "$k"}, {"$max": "$k"},
        {"$first": "$n"}, {"$last": "$n"}, {"$count": {}},
        {"$firstN": {"input": "$k", "n": 2}}, {"$lastN": {"input": "$k", "n": 2}},
        {"$topN": {"output": "$n", "sortBy": K, "n": 3}},
        {"$bottom": {"output": "$n", "sortBy": K}},
        {"$derivative": {"input": "$n"}}, {"$integral": {"input": "$n"}},
    ]):
        for j, edges in enumerate([(-4, 1), (-3, -1), (1, 3), ("unbounded", -1)]):
            out = {"v": bounded(op, *edges)}
            for k, part in enumerate([None, "$g"]):
                pipe = [window(out, N, part), {"$match": {"n": {"$in": selected}}},
                        {"$project": {"_id": 1, "v": 1}}]
                yield f"read-{i}-{j}-{k}", aggregate(pipe, 3, "r"), []


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records.extend(capture_commands(address, client, DB, cases(), normalize, independent_setups=True))
            records.extend(capture_pipeline(address, client, DB, list(setup("r", N)), results()))
        finally:
            conn.drop_database(DB)
    return records


def window_demand_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
