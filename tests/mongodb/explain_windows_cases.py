"""Window plan lowering, accumulators, partition boundaries and cursor demand."""
from bson import Int64, Decimal128
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, SORT, plans
from explain_aggregate_stages_cases import KEY_MATCH, SET
from explain_count_cases import SCHEMAS, prepare
from explain_facets_cases import facet, normalize as nested
from explain_group_stages_cases import COUNT, GROUP, DATA

DB = "explain_windows"
TOTAL = {"total": {"$sum": "$n"}}
N = {"n": 1}
K = {"k": 1}
KN = {"k": 1, "n": 1}
EXPR = {"$mod": ["$k", 2]}
FRAME = {"documents": [-2, "current"]}
RANGE = {"range": [-2.0, 0]}
PAIR = {"count": {"$count": {}, "window": {"documents": ["unbounded", "current"]}},
        "v": {"$avg": "$n", "window": {"documents": [-1, 0]}}}
RANK = {"rank": {"$rank": {}}, "i": {"$documentNumber": {}}, "d": {"$denseRank": {}}}
SCANS = SCHEMAS + [("ordered", {}, True, [{"key": KN, "name": "by_group"}])]


def window(out=TOTAL, sort=None, partition=None):
    spec = {}
    if partition is not None:
        spec["partitionBy"] = partition
    if sort is not None:
        spec["sortBy"] = sort
    return {"$setWindowFields": {**spec, "output": out}}


def functions():
    for name in ["sum", "avg", "count", "stdDevPop", "stdDevSamp", "min", "max", "first",
                 "last", "push", "addToSet"]:
        yield {"$" + name: {} if name == "count" else "$n"}
    for name in ["firstN", "lastN", "minN", "maxN"]:
        yield {"$" + name: {"input": "$k", "n": 3}}
    for name in ["top", "topN", "bottom", "bottomN"]:
        size = {"n": 3} if name.endswith("N") else {}
        yield {"$" + name: {"output": "$k", "sortBy": K, **size}}
    for name in ["percentile", "median"]:
        q = {"p": [0.25, 0.75]} if name == "percentile" else {}
        yield {"$" + name: {"input": "$n", "method": "approximate", **q}}
    for name in ["covariancePop", "covarianceSamp"]:
        yield {"$" + name: ["$k", "$n"]}
    for name in ["integral", "derivative"]:
        for units in [{}, {"unit": "minute"}]:
            yield {"$" + name: {"input": "$n", **units}, "window": FRAME}
    for name in ["rank", "denseRank", "documentNumber"]:
        yield {"$" + name: {}}
    for name in ["locf", "linearFill"]:
        yield {"$" + name: "$n"}
    for args in [{"N": 4}, {"alpha": 0.4}, {"alpha": Decimal128("0.25")}]:
        yield {"$expMovingAvg": {"input": "$n", **args}}
    for args in [{"by": -1}, {"by": 2, "default": 42}, {"by": 0, "default": None}]:
        yield {"$shift": {"output": "$k", **args}}
    for bounds in [FRAME, RANGE, {"documents": [-2.0, 0]}, {"range": [-2, 1], "unit": "minute"},
                   {"documents": [Int64(-2), Int64(1)]}, {"range": ["unbounded", "current"]}]:
        yield {"$sum": {"$add": ["$n", 3]}, "window": bounds}


def specs():
    for i, func in enumerate(functions()):
        for j, part in enumerate([None, "$k"]):
            yield f"func-{i}-{j}", [window({"a.b": func}, N, part)], {}
    for i, part in enumerate([None, "$k", "$a.b", "$$ROOT.k", "$$CURRENT.k", "$$ROOT",
                              EXPR, {"k": "$k", "n": "$n"}, 2, {"$add": [1, 2]}]):
        for j, sort in enumerate([None, N, K, {"k": -1}, KN, {"n": 1, "k": -1}]):
            yield f"part-{i}-{j}", [window(TOTAL, sort, part)], {}
    for i, stage in enumerate([
        window(), window({}, K), window(TOTAL, N, "$k"), window(RANK, K), window(PAIR, N),
        window(RANK, N, EXPR), window(TOTAL, K), window(TOTAL, {"_id": 1}),
    ]):
        for j, start in enumerate([
            [KEY_MATCH], [SET], [PROJECT], [LIMIT], [SORT], [SORT, LIMIT], [SKIP, LIMIT],
        ]):
            yield f"start-{i}-{j}", [*start, stage], {}
        for j, end in enumerate([
            [SKIP, LIMIT], [LIMIT], [SET], [KEY_MATCH], [PROJECT], [SORT],
            [{"$sort": N}], [stage], [GROUP], [COUNT],
        ]):
            yield f"end-{i}-{j}", [stage, *end], {}
        yield f"branch-{i}", [facet([stage, LIMIT], [stage])], {}


def check_memory(stages):
    # Memory use depends on the engine. Validate measurement types and
    # function names, and compare spill flags and all returned row counts.
    for stage in stages:
        if "$facet" in stage:
            for branch in stage["$facet"].values():
                check_memory(branch)
        if "$_internalSetWindowFields" not in stage or "nReturned" not in stage:
            continue
        usage = stage.pop("maxFunctionMemoryUsageBytes")
        total = stage.pop("maxTotalMemoryUsageBytes")
        assert usage.keys() == stage["$_internalSetWindowFields"]["output"].keys()
        assert all(isinstance(n, Int64) and 0 <= n <= total for n in usage.values())
        assert isinstance(total, Int64) and total >= 0
        assert isinstance(stage["usedDisk"], bool)


def normalize(db, command, reply):
    check_memory(reply.get("stages", []))
    nested(db, command, reply)


def cases():
    setup = [{"dropDatabase": 1}]
    docs = [(f"docs-{i}", [{"$documents": DATA}, window({"a": func}, N, "$k")], {})
            for i, func in enumerate(functions())]
    for label, body in plans(1, docs):
        yield label, setup, body
        setup = []
    for schema in SCANS:
        setup = list(prepare(*schema)) or [{"dropDatabase": 1}]
        for label, body in plans(schema[0], specs()):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_windows_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
