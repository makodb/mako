"""Standalone JavaScript grouping, including parsed constants and input errors."""
from bson import Code, Decimal128, Int64, ObjectId

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from javascript_cases import STRICT

DB = "js_accumulator_tests"
DOCS = [{"_id": 1, "k": "A", "n": 3, "a": [1, 2]}, {"_id": 2, "k": "B", "n": 5, "a": [3]},
        {"_id": 3, "k": "A", "n": 4, "a": []}, {"_id": 4, "k": "B", "n": 0, "a": [7, 8]}]
INIT = "function(){return 0}"
ADD = "function(s,x){return s+x}"
MERGE = "function(a,b){return a+b}"
FINAL = "function(x){return x}"


def spec(**kwargs):
    return {"init": INIT, "accumulate": ADD, "accumulateArgs": ["$n"], "merge": MERGE, "lang": "js", **kwargs}


def op(**kwargs):
    return {"$accumulator": spec(**kwargs)}


def group(value, key=None, source="c", **kwargs):
    stages = [{"$group": {"_id": key, "result": {"$accumulator": value}}}]
    if key is not None:
        stages.append({"$sort": {"_id": 1}})
    return aggregate(stages, source=source, **kwargs)


def expressions():
    for i, value in enumerate([None, True, 1, 1.5, Decimal128("1.4"), Int64(4), "x", [], [1], {}, {"lang": "js"},
                               {"init": INIT}, {"init": INIT, "accumulate": ADD}, {"merge": MERGE},
                               {"unknown": 1}, spec(extra=1), spec(), spec(finalize=FINAL)]):
        yield f"shape-{i}", group(value), []
    for field in ["init", "accumulate", "merge", "initArgs", "accumulateArgs", "finalize", "lang"]:
        missing = spec()
        missing.pop(field, None)
        yield f"{field}-missing", group(missing), []
        for i, value in enumerate([None, True, 2, 2.5, Int64(7), "", "JS", [], [1, 2], {}, {"x": 2},
                                   "$n", "$missing", "$$unknown", "$$ROOT", {"$literal": [5]},
                                   {"$literal": FINAL}, {"$concat": ["function(x)", "{return x}"]},
                                   Code(FINAL), Code(FINAL, {"x": 1}), "bad code"]):
            yield f"{field}-{i}", group(spec(**{field: value})), []
    for i, options in enumerate([
            STRICT, {"allowDiskUse": False}, {"allowDiskUse": True}, {"batch": 0}, {"batch": 1}]):
        yield f"options-{i}", group(spec(), "$k", **options), []
    for field in ["init", "accumulate", "merge", "finalize"]:
        failure = spec(**{field: "function(){throw 'failed " + field + "'}"})
        yield f"throw-{field}", group(failure), []
        yield f"empty-{field}", group(failure, source="empty"), []
        yield f"code-{field}", group(spec(**{field: Code(spec().get(field, FINAL))})), []
    for count in range(6):
        for i, body in enumerate(["function(){return missing}", "function(){throw new Error('bad')}"]):
            yield f"call-{count}-{i}", group(spec(accumulate=body, accumulateArgs=[1]*count)), []
    for i, (key, args) in enumerate([(None, ["$$ROOT"]), ("$k", ["$$ROOT"]),
                                     ({"n": "$n"}, ["$n"]), ({"key": "$k"}, ["$$ROOT"]),
                                     ({"k": "$k", "n": "$n"}, ["$k", "$n", "$_id"]),
                                     ("$k", ["$k"]), (None, ["$n", 1])]):
        value = spec(init="function(){return Array.from(arguments)}", initArgs=args,
                     accumulate="function(a,b){a.push(b); return a}")
        yield f"key-{i}", group(value, key), []
    for i, value in enumerate([
            spec(init="function(n){return n}", initArgs=[10]),
            spec(accumulateArgs="$$missing"),
            spec(accumulateArgs=["$missing"]),
            spec(accumulateArgs=[{"$multiply": ["$n", 3]}]),
            spec(accumulateArgs="$$ROOT"),
            spec(accumulateArgs="$a", accumulate="function(s,...xs){return s+Array.sum(xs)}"),
            spec(accumulateArgs=[], accumulate="function(s){return s+1}"),
            spec(accumulateArgs=["$n", "$n"], accumulate="function(s,x,y){return s+x*y}"),
            spec(accumulateArgs=[{"$literal": ObjectId("000000000000000000000005")}],
                 accumulate="function(s,x){return x}"),
            spec(init="function(){return {n:0,total:0}}",
                 accumulate="function(s,x){s.n++;s.total+=x;return s}",
                 merge="function(a,b){return {n:a.n+b.n,total:a.total+b.total}}",
                 finalize="function(s){return {avg:s.total/s.n, count:NumberInt(s.n)}}"),
            spec(init="function(){return []}", accumulate="function(s,x){s.push(x);return s}"),
            spec(accumulate="function(s,x){return s+x}", finalize="function(s){return NumberLong(s)}"),
            spec(accumulate="function(){}", finalize="function(s){return s===null}"),
            spec(initArgs=1, accumulateArgs=1),
            spec(initArgs=[], init="function(){throw 'init'}", accumulateArgs=1),
            spec(accumulate="function(){throw 'accumulate'}", accumulateArgs=1),
            spec(merge="bad code", finalize="function(s){return s*2}"),
            spec(accumulateArgs=[{"$function": {"body": "function(x){return x+1}", "args": ["$n"], "lang": "js"}}]),
    ]):
        yield f"accumulator-{i}", group(value, "$k"), []
    combined = {"total": op(), "native": {"$sum": "$n"}, "doubled": op(finalize="function(x){return x*2}")}
    for i, stage in enumerate([
            {"$group": {"_id": "$k", **combined}},
            {"$bucket": {"groupBy": "$n", "boundaries": [0, 4, 10], "output": combined}},
            {"$bucketAuto": {"groupBy": "$n", "buckets": 2, "output": combined}},
            {"$setWindowFields": {"output": {"total": op()}}},
    ]):
        yield f"stage-{i}", aggregate([stage, {"$sort": {"_id": 1}}], source="c", batch=1), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_pipeline(address, client, DB, [{"insert": "c", "documents": DOCS}], expressions())
        finally:
            conn.drop_database(DB)


def js_accumulator_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
