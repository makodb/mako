"""Classic group plans on literal streams, transformed rows and collection scans."""
from bson import Int64
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, SORT, plans
from explain_aggregate_stages_cases import ADD, UNWIND, normalize as collection
from explain_count_cases import prepare
from explain_documents_cases import normalize as documents

DB = "explain_group_stages"
DATA = [{"n": n, "k": n % 3, "a": [n, n + 1]} for n in range(7)]
COUNT = {"$count": "total"}
FREQUENCY = {"$sortByCount": "$k"}
GROUP = {"$group": {"_id": "$k", "v": {"$sum": "$n"}}}
PLAIN = {"$group": {"_id": None, "count": {"$count": {}}}}
NAMES = ["sum", "avg", "min", "max", "first", "last", "stdDevPop", "stdDevSamp", "push", "addToSet"]
BASIC = {"$group": {"_id": {"category": "$k"}, **{n: {"$" + n: "$n"} for n in NAMES},
                    "m": {"$mergeObjects": "$$ROOT"}, "cnt": {"$count": {}}}}
N = {"$group": {"_id": None, **{n: {"$" + n: {"input": "$n", "n": 2}}
                              for n in ("firstN", "lastN", "minN", "maxN")}}}
RANK = {"$group": {"_id": "$k", **{n: {"$" + n: {"output": "$n", "sortBy": {"n": -1},
                                               **({"n": 2} if n.endswith("N") else {})}}
                               for n in ("top", "bottom", "topN", "bottomN")}}}
P = {"$group": {"_id": None, "m": {"$median": {"input": "$n", "method": "approximate"}},
                "p": {"$percentile": {"input": "$n", "p": [0.1, 0.75], "method": "approximate"}}}}
JS = {"$group": {"_id": "$k", "v": {"$accumulator": {
    "init": "function(){return 0}", "accumulate": "function(s,n){return s+n}",
    "accumulateArgs": ["$n"], "merge": "function(a,b){return a+b}", "lang": "js",
}}}}
NO_SUM = {"$group": {"_id": "$k"}}
GROUPS = [
    GROUP, COUNT, FREQUENCY, PLAIN, BASIC, N, RANK, P, NO_SUM,
    {"$group": {"_id": {"n": "$n", "k": "$k"}, "v": {"$avg": "$n"}}},
    {"$group": {"_id": {"$mod": ["$n", 2]}, "s": {"$sum": 1}}},
    {"$group": {"_id": {}, "a": {"$sum": {"$add": [1, 2]}}}},
    {"$group": {"_id": {"label": {"$literal": "fixed"}}, "n": {"$sum": "$n"}}},
    {"$group": {"_id": "$k", "v": {"$first": "$n"}}},
    {"$group": {"_id": "$k", "v": {"$last": "$n"}}},
    {"$group": {"_id": "$k", "rows": {"$push": "$$ROOT"}}},
    {"$sortByCount": {"$mod": ["$n", 2]}},
]


def measured(stage):
    # Compare the accumulator names, measurement types and spill counters.
    # Resident and output bytes depend on each engine's representation.
    usage = stage.pop("maxAccumulatorMemoryUsageBytes")
    fields = [name for name in stage["$group"] if name != "_id"]
    assert list(usage) == fields, (fields, usage)
    assert all(isinstance(n, Int64) and n >= 0 for n in usage.values())
    size = stage.pop("totalOutputDataSizeBytes")
    assert isinstance(size, Int64) and (size > 0) == (stage["nReturned"] > 0)
    for key in ("spills", "spilledDataStorageSize", "numBytesSpilledEstimate", "spilledRecords"):
        assert isinstance(stage[key], Int64) and stage[key] >= 0
    assert stage["usedDisk"] == (stage["spills"] > 0)


def normalize(db, command, reply):
    for stage in reply.get("stages", []):
        if "$group" in stage and "nReturned" in stage:
            measured(stage)
    body = command if "aggregate" in command else command["explain"]
    if body["aggregate"] == 1:
        documents(db, command, reply)
    else:
        collection(db, command, reply)


def specs(prefixes):
    for i, prefix in enumerate(prefixes):
        for j, group in enumerate(GROUPS):
            for k, tail in enumerate([[], [LIMIT], [SKIP, LIMIT], [PROJECT], [COUNT],
                                      [{"$sort": {"_id": 1}}, LIMIT], [ADD, LIMIT]]):
                yield f"g-{i}-{j}-{k}", [*prefix, group, *tail], {}
    for i, stage in enumerate([JS, {"$group": {}}, {"$group": None}, {"$group": {"_id": 0, "v": 1}},
                               {"$group": {"_id": None, "v": {"$unknown": 1}}}, {"$count": ""},
                               {"$count": "_id"}, {"$count": "a.b"}, {"$count": "$x"},
                               {"$sortByCount": "n"}, {"$sortByCount": 1}]):
        yield f"special-{i}", [*prefixes[0], stage], {}


def cases():
    for label, body in plans(1, specs([[{"$documents": data}] for data in (DATA, [], DATA[:1])])):
        yield label, [], body
    for name in ["rows", "empty"]:
        setup = list(prepare(name, {}, name == "rows", []))
        for label, body in plans(name, specs([[ADD], [UNWIND], [ADD, SORT], [UNWIND, LIMIT]])):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_group_stages_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
