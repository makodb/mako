"""MapReduce explain runs the scripts while keeping the write stages read-only."""
from bson import Code
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_stages_cases import normalize as stages
from explain_count_cases import prepare, SCHEMAS, SIMPLE, WEAK
from explain_group_stages_cases import measured
from map_reduce_cases import mr, BY_KEY, MAP, REDUCE, FINALIZE, INLINE

DB = "explain_map_reduce"


def normalize(db, command, reply):
    if "stages" not in reply:
        return
    for stage in reply["stages"]:
        if "$group" in stage and "nReturned" in stage:
            measured(stage)
    stages(db, command, reply)


def requests(name, target, view):
    for i, mode in enumerate([INLINE, target, {"replace": target}, {"merge": target}, {"reduce": target},
                              {"merge": target, "db": DB}, {"reduce": target, "db": "explain_map_reduce_other"}]):
        for j, opts in enumerate([
            {}, {"query": {"k": 1}}, {"sort": {"n": -1}, "limit": 2}, {"query": {"_id": 2}},
            {"query": {"n": 3}, "limit": 3}, {"query": {"k": 0}, "sort": {"_id": -1}},
            {"sort": {"k": 1}}, {"query": {"k": {"$in": [0, 2]}}},
            {"map": BY_KEY, "reduce": REDUCE, "finalize": FINALIZE},
            {"map": Code(BY_KEY), "finalize": Code(FINALIZE), "reduce": Code(REDUCE)},
            {"map": "function(){if(this.n>2)emit(this.k,this.n*scale)}", "scope": {"scale": 2}},
            {"map": "function(){emit(1,1);emit(2,this.n)}", "jsMode": True, "verbose": True},
        ]):
            yield f"output-{i}-{j}", mr(name, "mapReduce" if j % 2 else "mapreduce", out=mode, **opts)
    for i, opts in enumerate([
        {"map": "function(){}"}, {"map": "function(){emit(1)}"},
        {"map": "function(){throw 'map'}"}, {"reduce": "function(){throw 'reduce'}"},
        {"finalize": "function(){throw 'finalize'}"}, {"map": "bad code"},
        {"query": {"n": -1}, "map": "bad code"}, {"query": {"$unknown": 1}}, {"map": 3},
        {"query": {"n": 1, "k": 2}}, {"query": {"k": 1, "_id": {"$gt": 2}}},
        {"query": {"k": {"$gte": 1}}, "sort": {"n": 1}, "limit": 2.5},
        {"out": name}, {"out": view}, {"out": {"merge": view}}, {"out": {"reduce": name}},
        {"out": {"inline": 0}}, {"out": target, "bypassDocumentValidation": True},
        {"sort": {}}, {"sort": {"n": 0}}, {"limit": 0}, {"limit": -3}, {"limit": 1.7},
        {"map": Code(MAP)}, {"comment": "diagnostic"}, {"help": True}, {"unknown": 1},
        {"maxTimeMS": 0}, {"maxTimeMS": "bad"}, {"writeConcern": {"w": 2}},
        {"readConcern": {"level": "bad"}}, {"writeConcern": 42}, {"readConcern": 42},
        {"collation": SIMPLE}, {"collation": WEAK}, {"collation": {"locale": "bad"}},
        {"apiVersion": "1", "apiStrict": True},
    ]):
        yield f"options-{i}", mr(name, **opts)
    yield "view", mr(view)
    yield "required", {"mapReduce": name}
    yield "api", mr(name)


def cases():
    for name, options, populated, indexes in SCHEMAS:
        target = "target_" + name
        view = "view_" + name
        setup = [
            *prepare(name, options, populated, indexes),
            {"create": view, "viewOn": name, "pipeline": []},
            {"insert": target, "documents": [{"_id": 1, "value": 99, "tag": "original"}]},
        ]
        for label, command in requests(name, target, view):
            for level in ["queryPlanner", "executionStats", "allPlansExecution"]:
                outer = {"apiVersion": "1", "apiStrict": True} if label == "api" else {}
                yield f"{name}-{label}-{level}", setup, {"explain": command, "verbosity": level, **outer}
                setup = []
        # Match both content and cardinality after the simulated writes.
        yield f"{name}-destination", [], {"distinct": target, "key": "value"}
        yield f"{name}-untouched", [], {"count": target, "query": {"_id": 1, "value": 99, "tag": "original"}}
        yield f"{name}-source", [], {"count": name}
        yield f"{name}-other", [], {"count": target, "$db": "explain_map_reduce_other"}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        conn.drop_database("explain_map_reduce_other")
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)
            conn.drop_database("explain_map_reduce_other")


def explain_map_reduce_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
