"""MongoDB 8 server-side JavaScript. Keep BSON types and exception details intact."""
from datetime import datetime

from bson import Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline

DB = "javascript_tests"
STRICT = {"apiVersion": "1", "apiStrict": True, "apiDeprecationErrors": True}
DOCS = [{"_id": 1, "n": 3, "name": "alpha", "a": [1, 2], "nested": {"x": 4}},
        {"_id": 2, "n": 6, "name": "beta", "a": [3, 4], "nested": {"x": 7}},
        {"_id": 3, "n": 0, "name": "世界", "a": []}]
IDENTITY = "function(x) { return x; }"


def spec(body=IDENTITY, args=None, **extra):
    return {"body": body, "args": ["$n"] if args is None else args, "lang": "js", **extra}


def call(body=IDENTITY, args=None, **extra):
    return {"$function": spec(body, args, **extra)}


def project(expression, **opts):
    return aggregate([{"$project": {"v": expression}}], source="c", **opts)


def function_cases():
    for i, value in enumerate([None, True, 4, Int64(4), 1.2, Decimal128("5.0"), "x", [], {}, {"args": []},
                               {"body": None}, {"body": "x"}, {"body": "x", "args": 1},
                               spec(lang=None), spec(lang=True), spec(lang="JS"), spec(lang="javascript"),
                               spec(extra=1), spec(args=1), spec(args={"$literal": [3]}),
                               spec(args="$missing"), spec(args="$a"), spec(args="$nested"), spec(args="$n"),
                               spec() | {"args": None}]):
        yield f"function-validation-{i}", project({"$function": value}), []
    for i, body in enumerate([1, None, [], {}, {"a": 1}, ["x"], "$n", "$$ROOT", "$$undefined",
                              {"$concat": ["return ", "1"]}, {"$literal": IDENTITY}, Code(IDENTITY),
                              Code(IDENTITY, {"x": 2}), Code("function(){return true}"), "true", "return true",
                              "this.n == 3", "arguments[0];", "var n=1; n+2;", "x=>true", "function() {}",
                              "function named(x){return x;};", "", "bad code", "function(){throw 'oops'}",
                              "function(){throw new Error('oops')}", "function(){return absent}",
                              "function(){let x = {}; x.x=x;return x}"]):
        yield f"function-body-{i}", project(call(body)), []
    for i, expr in enumerate([
            "x+1", "x === 3", "x ? 'yes' : null", "arguments.length", "null", "undefined",
            "NaN", "Infinity", "-Infinity", "-0", "1n", "({a:x,b:undefined,c:[null,3,x]})",
            "Array(3)", "[typeof db, typeof process, typeof require, typeof obj, typeof print, typeof emit]",
            "[typeof NumberLong, typeof ObjectId, typeof assert, typeof Array.sum, typeof tojson]",
            "[typeof x, Object.keys(this),String(this)]", "this", "Object.keys(this)", "this.n",
            "NumberInt(x)", "NumberLong(x)", "NumberDecimal('3.40')", "ISODate('2021-01-01T00:00:00Z')",
            "new Date(10)", "new Timestamp(5, 7)", "ObjectId('00112233445566778899aabb')",
            "BinData(128, 'aGk=')", "Array.sum([1, x])", "Array.avg([1,x])",
            "function(q){return q}", "++globalThis.n || (globalThis.n=1)", "++this.n || (this.n=1)",
            "x == 0 ? null : x * x"]):
        yield f"function-expression-{i}", project(call("function(x){return " + expr + "}")), []
    for i, value in enumerate([3, 2.5, False, "é\0世界", None, Int64(7), Int64(9007199254740993),
                               Decimal128("1.25"), ObjectId("000000000000000000000005"), Binary(b"A", 0),
                               Binary(b"a", 128), Timestamp(1, 4), datetime(2020, 1, 1), Regex("ab", "mi"),
                               MinKey(), MaxKey(), {"q": 1, "a": [2]}, [1, 2], Code("function(){return 1}")]):
        yield f"function-literal-{i}", project(call(
            "function(x){return [typeof x,Object.prototype.toString.call(x),x]}", [{"$literal": value}])), []
    for i, expression in enumerate([
            call(), call(args=["$$ROOT"]), call("function(x){x.n=77; return x}", ["$$ROOT"]),
            call("function(a,b,c){return [a,b,c]}", ["$missing", "$name", "$nested.x"]),
            call("function(x){return x.toUpperCase()}", ["$name"]),
            call("function(a){return a.map(x => x*3)}", ["$a"]),
            call("function(x,y){return x+y}", ["$n", {"$add": ["$n", 1]}]),
            {"$map": {"input": "$a", "as": "element", "in": call(args=["$$element"])}},
            {"$cond": [False, call("bad code"), "$n"]}, {"$add": [call(), 2]},
            call("function(a,b){return a*b}", [call(), call()])]):
        yield f"function-projection-{i}", project(expression, batch=1, **STRICT), []
    yield "function-empty", aggregate([{"$project": {"z": call("bad code")}}], source="absent"), []
    yield "function-find", {"find": "c", "filter": {"$expr": call("function(n){return n>3}")}}, []
    yield "function-missing-body-validation", aggregate([{"$set": {"z": {"$function": {}}}}], source="c"), []


def document_cases():
    for i, statement in enumerate(["", "void x.a", "void x.b", "void x.c", "Object.keys(x)",
                                    "JSON.stringify(x)", "x.a++", "x.a=7.5", "x.f=4", "x.c.d=22",
                                    "x.q=2", "x.b.push(3)", "x.a=2147483648", "x.a=-0",
                                    "delete x.a;x.a=8", "x={...x}", "x=[x]"]):
        value = {"a": 3, "b": [1, 2.0], "c": {"d": 7, "a": [3]}, "f": 3.0}
        yield f"function-object-{i}", project(call(
            "function(x){" + statement + ";return x}", [{"$literal": value}])), []


def predicate_cases():
    for i, body in enumerate([None, True, 0, [], {}, {"$code": "function(){return true}"}, "", "1", "false",
                              "true", "this.n > 3", "obj.n < 5", "return this.name == 'beta'",
                              "function(){return this.n >= 3}", "function(){return obj.n === this.n}",
                              "function(){return obj === this}", "function(x){return x;}", "x=>false",
                              "function() {}", "bad code", Code("function(){return this.a.length === 0}"),
                              Code("function(){return x}", {"x": True}), "function(){throw 'bad value'}",
                              "function(){throw new Error('problem')}", "function(){return absent}",
                              "Array.sum(this.a) >= 3", "this.n", "this.n=1", "arguments.length", "fullObject",
                              "this.name.startsWith('a')", "this.a.some(x=> x>2)", "this.n+1 === this.n",
                              "typeof db === 'undefined'", "function(){this.n = 99;return this.n===99}"]):
        yield f"where-find-{i}", {"find": "c", "filter": {"$where": body}, "batchSize": 1}, []
    predicate = {"$where": "this.n < 6"}
    for i, condition in enumerate([
            {"$and": [{"n": {"$ne": 0}}, predicate]}, {"$or": [{"name": "beta"}, predicate]},
            {"$nor": [predicate]}, {"$and": [predicate, {"$where": "this.n > 0"}]},
            {"a": {"$elemMatch": predicate}}, {"nested": predicate},
            {"$expr": call(), **predicate}, {**predicate, "$expr": call()},
            {"$where": "throw 'bad value'", "_id": 11}]):
        yield f"where-match-{i}", {"find": "c", "filter": condition}, []
    yield "where-empty", {"find": "absent", "filter": {"$where": "bad code"}}, []
    yield "where-strict", {"find": "c", "filter": predicate, **STRICT}, []
    yield "where-projection", {"find": "c", "filter": predicate, "projection": {"name": 1}}, []
    yield "where-sort", {"find": "c", "filter": predicate, "sort": {"_id": -1}, "limit": 1}, []
    yield "where-after-mutation", {"find": "c"}, []
    for i, value in enumerate([1, "", "true", Code("function(){return this.n > 3}")]):
        yield f"where-aggregate-{i}", aggregate([{"$match": {"$where": value}}], source="c"), []


def write_cases():
    def change(body, **extra):
        return {"update": "c", "updates": [{"q": {"$where": body}, "u": {"$inc": {"n": 1}}, **extra}]}

    q = {"$where": "this.n === 6"}
    yield "where-count", [], {"count": "c", "query": q}
    pipeline = [{"$set": {"doubled": call("function(n){return n*2}")}}]
    first = {"q": q, "u": {"$set": {"selected": True}}}
    second = {"q": {"selected": True}, "u": pipeline}
    yield "mixed-in-one-statement", [], {"update": "c", "updates": [{"q": q, "u": pipeline}]}
    yield "mixed-in-split-statements", [], {"update": "c", "updates": [first, second]}
    yield "mixed-in-split-reverse", [], {"update": "c", "updates": [second, first]}
    yield "mixed-find-modify", [], {"findAndModify": "c", "query": q, "update": pipeline}
    yield "where-distinct", [], {"distinct": "c", "key": "name", "query": q}
    yield "where-validator", [], {"create": "invalid", "validator": q}
    yield "where-partial", [], {"createIndexes": "c", "indexes": [
        {"key": {"n": 1}, "name": "filtered", "partialFilterExpression": q}]}
    yield "where-view", [], {"create": "view", "viewOn": "c", "pipeline": [{"$match": q}]}
    yield "function-validator", [], {"create": "fn", "validator": {"$expr": call()}}
    for i, body in enumerate([1, "bad code", "throw 'unexpected'", "this.n === 6", "obj.n > 0"]):
        yield f"where-update-{i}", [], change(body, multi=True)
    yield "where-upsert", [], change("this.n === 0", upsert=True)
    yield "where-modify", [], {"findAndModify": "c", "query": {"$where": "this.n > 5"},
                               "update": {"$set": {"changed": True}}, "new": True}
    yield "function-update", [], {"update": "c", "updates": [{"q": {}, "multi": True, "u": [
        {"$set": {"f": call("function(n){return n+3}")}}]}]}
    yield "where-delete", [], {"delete": "c", "deletes": [{"q": {"$where": "this.n <= 1"}, "limit": 0}]}


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            rows = capture_pipeline(address, client, DB, [{"insert": "c", "documents": DOCS}], function_cases())
            rows += capture_pipeline(address, client, DB, [], document_cases())
            rows += capture_pipeline(address, client, DB, [], predicate_cases())
            rows += capture_commands(address, client, DB, write_cases())
            rows += capture_pipeline(address, client, "admin", [], [("mixed-bulk", {
                "bulkWrite": 1, "errorsOnly": False,
                "ops": [
                    {"update": 0, "filter": {"$where": "this.n === 4"}, "updateMods": {"$set": {"marked": True}}},
                    {"update": 0, "filter": {"marked": True}, "updateMods": [{"$set": {"bulk": call()}}]},
                ],
                "nsInfo": [{"ns": DB + ".c"}],
            }, [])])
            rows += capture_pipeline(address, client, DB, [], [("writes", {"find": "c", "sort": {"_id": 1}}, [])])
            return rows
        finally:
            conn.drop_database(DB)


def javascript_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
