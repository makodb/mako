"""MapReduce command parsing, script behavior and durable output modes."""
from bson import BSON, Code, Decimal128, Int64

from aggregation_replay import capture_commands, capture_pipeline, capture_wire, compare_pipeline
from replica_commands_cases import envelopes, standalone, STRICT
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame

DB = "map_reduce_tests"
DEST = "map_reduce_other"
NAMES = ["mapReduce", "mapreduce"]
MAP = "function(){emit(1,this.n)}"
BY_KEY = "function(){emit(this.k,this.n)}"
REDUCE = "function(k,values){return Array.sum(values)}"
FINALIZE = "function(k,v){return v*10}"
INLINE = {"inline": 1}
OPTIONS = {"map": MAP, "reduce": REDUCE, "out": INLINE}
DOCS = [{"_id": 1, "k": "a", "n": 2}, {"_id": 2, "k": "b", "n": 3},
        {"_id": 3, "k": "a", "n": 4}, {"_id": 4, "k": "c", "n": 8}]


def mr(source="c", name="mapReduce", **options):
    return {name: source, **OPTIONS, **options}


def requests():
    yield from envelopes(NAMES, {n: ("empty", OPTIONS) for n in NAMES})
    for name in NAMES:
        for i, extra in enumerate([{}, {"help": True}, STRICT, {"foo": 1}, {"map": MAP},
                                   {"map": MAP, "reduce": REDUCE}, {"map": MAP, "out": INLINE},
                                   {"reduce": REDUCE, "map": 2, "out": {}},
                                   {"map": None, "help": True}, {"map": "bad code", "help": True}]):
            yield f"required-{name}-{i}", [], {name: "c", **extra}
    for field in ["map", "reduce", "finalize", "scope", "query", "sort", "limit", "verbose", "jsMode",
                  "bypassDocumentValidation", "collation", "out"]:
        for i, value in enumerate([None, False, True, 1, 0, -1, 0.5, 2.5, Int64(2), Decimal128("1.5"),
                                   "garbage", "", {}, [], [1], Code(MAP), Code(MAP, {"a": 2})]):
            yield f"field-{field}-{i}", [], mr(source="empty", **{field: value})
    for field in ["explain", "extra", "output", "sharded", "nonAtomic", "allowDiskUse", "cursor",
                  "hint", "let", "keeptemp", "queryOptions", "collectionUUID"]:
        for i, value in enumerate([None, 1, True, {}]):
            yield f"unknown-{field}-{i}", [], mr(source="empty", **{field: value})
    for i, level in enumerate(["local", "available", "linearizable", "majority", "snapshot", "bad"]):
        yield f"read-{i}", [], mr(source="empty", readConcern={"level": level})
    for i, concern in enumerate([{}, {"w": 1}, {"w": 2}, {"w": "tag"}, {"w": "majority"},
                                 {"wtimeout": -1}, {"j": "x"}, {"unknown": 1}, 1, None]):
        for j, target in enumerate([INLINE, "target"]):
            yield f"write-{i}-{j}", [], mr(source="empty", writeConcern=concern, out=target)
    for key in ["replace", "merge", "reduce", "inline", "unknown"]:
        for i, value in enumerate([None, False, True, 1, 0, -1, 1.0, 1.1, Int64(1), Decimal128("1.00"),
                                   "dest", "", {}, [], "system.foo"]):
            yield f"out-{key}-{i}", [], mr(source="empty", out={key: value})
    for key in ["replace", "merge", "reduce", "inline"]:
        for field in ["sharded", "nonAtomic", "db", "other"]:
            for i, value in enumerate([None, False, True, 1, DEST, "admin"]):
                output = {key: 1 if key == "inline" else "out", field: value}
                yield f"modifier-{key}-{field}-{i}", [], mr(source="empty", out=output)
    for i, value in enumerate([{"replace": "x", "merge": "y"}, {"inline": 1, "replace": "z"},
                               {"inline": 0, "x": 2}, {"x": 1, "merge": "z"}, {"db": DB}, {"db": "a.b", "merge": "t"},
                               {"db": "", "reduce": "t"}, {"db": "config", "merge": "t"}, {"replace": "x$y"},
                               "system.users", "system.foo", "system.indexes", "system.views"]):
        yield f"out-special-{i}", [], mr(source="empty", out=value)
    for i, sort in enumerate([{"val": 0}, {"n": 2}, {"n": "x"}, {"$natural": 1}, {"a": {}}, {"": 1}]):
        yield f"sort-{i}", [], mr(source="empty", sort=sort)
    for i, coll in enumerate([{"locale": "simple"}, {"locale": "xx"}, {"other": 1}, {"locale": 1},
                              {"locale": ""}, {"locale": "en-US"}, {"locale": "zz"}, {"locale": "de_DE"},
                              {"locale": "en_GB"}, {"locale": "xyz", "strength": 2}]):
        yield f"collation-{i}", [], mr(source="empty", collation=coll)


def wire():
    for name in NAMES:
        for i, extra in enumerate([
            [(name, 1)], [("map", MAP)], [("reduce", False)], [("out", INLINE)],
            [("finalize", None), ("finalize", FINALIZE)], [("limit", 1), ("limit", 1)],
            [("help", True), ("help", False)], [("comment", 1), ("comment", 2)],
            [("unknown", True), ("unknown", 1)], [("writeConcern", {}), ("writeConcern", {"w": 1})],
            [("readConcern", rawdoc([("level", "local"), ("level", "bad")]))],
        ]):
            command = rawdoc([(name, "empty"), *OPTIONS.items(), *extra, ("$db", DB)]).raw
            for flags in [0, 1]:
                yield f"raw-{name}-{i}-{flags}", frame(command, flags)
        for i, extra in enumerate([{}, {"help": True}, STRICT, {"maxTimeMS": -1}]):
            command = BSON.encode({**mr(source="empty", name=name), **extra, "$db": DB})
            yield f"sequence-{name}-{i}", frame(command, i % 2, sequence=("extra", [{}]))


def inputs():
    # A single key keeps the inline result deterministic. The reference does
    # not guarantee order across groups. Compare output collections by _id.
    cases = [
        {}, {"name": "mapreduce"}, {"map": Code(MAP), "reduce": Code(REDUCE)},
        {"map": Code(MAP), "reduce": Code(REDUCE), "finalize": Code(FINALIZE)},
        {"query": {"n": {"$gt": 3}}}, {"query": {"k": "missing"}}, {"query": {"$where": "true"}},
        {"query": {"$unknown": 1}}, {"verbose": True, "jsMode": True},
        {"sort": {"n": -1}, "limit": 2}, {"sort": {"_id": -1}, "limit": 1.7},
        {"scope": {"scale": 2}, "map": "function(){emit(this.n*0,this.n*scale)}"},
        {"scope": {"d": 3}, "map": "function(){emit(1,d)}",
         "reduce": "function(k,v){return d+v.length}", "finalize": "function(k,v){return [d,k,v]}"},
        {"map": "function(){emit(1,1);emit(1,this.n)}"},
        {"map": "function(){if(this.n>4)emit(1,this.n)}"},
        {"map": "function(){emit(undefined, 1)}"}, {"map": "function(){emit(null,1)}"},
        {"map": "function(){emit(1,undefined)}", "reduce": "function(k,v){return v}"},
        {"map": "function(){emit(this.k, this.n)}", "limit": 1, "reduce": "function(k,v){return v.length}"},
        {"map": "function(){emit(1,arguments.length)}"},
        {"map": "function(){let x={n:1};emit(1,x);x.n=3}", "limit": 1},
        {"map": "function(){emit(1,this.n)}", "reduce": "function(k,v){return v}"},
        {"map": "function(){emit(1,this.n)}", "reduce": "function(k,v){return {k:k,total:Array.sum(v)}}"},
        {"map": "function(){emit(1, {x:this.n})}", "reduce": "function(k,v){return v.length}"},
        {"map": "function(){emit(ObjectId('00112233445566778899aabb'),1)}"},
        {"map": "function(){emit(NumberLong(9),1)}"}, {"map": "function(){emit({x:1},1)}"},
        {"map": "function(){emit([1,2],1)}"}, {"map": "function(){emit(1)}"},
        {"map": "function(){emit(1,2,3)}"}, {"map": "function(){}"},
        {"map": "bad code"}, {"map": "function(){throw 'map'}"},
        {"reduce": "bad code"}, {"reduce": "function(){throw 'reduce'}"},
        {"finalize": "bad code"}, {"finalize": "function(){throw 'finalize'}"},
        {"query": {"n": -1}, "map": "bad code", "reduce": "bad code", "finalize": "bad code"},
        {"source": "v"}, {"out": "v"}, {"out": {"merge": "v"}}, {"out": "capped"},
        {"collation": {"locale": "simple"}}, {"source": "missing"},
        {"limit": float("inf")}, {"limit": float("-inf")}, {"limit": float("nan")},
    ]
    for arg in ["[]", "['a']", "['a',2]", "[false]", "[null]", "[{x:1}]", "[NumberLong(3)]"]:
        cases.append({"reduce": "function(k,v){return [Array.sum(" + arg + "),Array.avg([])]}"})
    seed = [{"insert": "c", "documents": DOCS}, {"create": "v", "viewOn": "c", "pipeline": []},
            {"create": "capped", "capped": True, "size": 4096}]
    for i, options in enumerate(cases):
        yield f"data-{i}", seed if i == 0 else [], mr(**options)


def operators():
    # Check both internal stages independently, including literal Code and
    # malformed input that cannot arise from the command's pipeline.
    pair = {"k": "$k", "v": "$n"}
    for i, arg in enumerate([
        None, True, 1, "x", [], {}, {"eval": MAP}, {"this": "$ROOT"}, {"data": "$ROOT"},
        {"eval": 1}, {"eval": 2, "this": "$ROOT"}, {"eval": None, "data": 1},
        {"eval": MAP, "this": "$ROOT"}, {"eval": MAP, "this": "$ROOT", "extra": 1},
        {"eval": Code(MAP), "this": {"n": "$n"}}, {"eval": MAP, "this": 1},
        {"eval": MAP, "this": "$missing"}, {"eval": MAP, "this": "$bad"},
        {"eval": REDUCE, "data": pair}, {"eval": Code(REDUCE), "data": pair},
        {"eval": REDUCE, "data": "$ROOT"}, {"eval": REDUCE, "data": 1},
        {"eval": REDUCE, "data": None}, {"eval": REDUCE, "data": "$missing"},
        {"eval": REDUCE, "data": {"k": 1}}, {"eval": REDUCE, "data": {"v": 1}},
        {"eval": REDUCE, "data": {**pair, "more": 1}},
        {"eval": REDUCE, "data": {"k": "$k", "v": "$absent"}},
        {"eval": REDUCE, "data": {"k": "$missing", "v": "$n"}},
        {"eval": "function(k,v){return [k,v]}", "data": pair},
    ]):
        for name, stage in [
            ("emit", {"$project": {"v": {"$_internalJsEmit": arg}}}),
            ("reduce", {"$group": {"_id": None, "v": {"$_internalJsReduce": arg}}}),
        ]:
            yield f"operator-{name}-{i}", {"aggregate": "c", "pipeline": [stage], "cursor": {}}, []


def outputs():
    for mode in ["replace", "merge", "reduce"]:
        for i, (database, extra) in enumerate([
            (None, {}), (DB, {"finalize": FINALIZE}), (DEST, {}),
            (None, {"query": {"n": -1}}), (None, {"sort": {"n": -1}, "limit": 2}),
            (None, {"reduce": "function(k,v){return v.length}"}),
            (None, {"scope": {"bonus": 1}, "reduce": "function(k,v){return Array.sum(v)+bonus}"}),
        ]):
            destination = database or DB
            output = {mode: "target"}
            if database:
                output["db"] = database
            changes = [{"drop": "target", "$db": destination},
                       {"insert": "target", "documents": [
                           {"_id": "a", "value": 10, "tag": 1}, {"_id": "other", "value": 4}], "$db": destination}]
            yield f"{mode}-{i}", changes, mr(map=BY_KEY, out=output, **extra), destination
    for i, output in enumerate(["target", {"merge": "target"}, {"reduce": "target"}]):
        for bypass in [False, True]:
            setup = [{"drop": "target"}, {"create": "target", "validator": {"value": {"$gt": 5}}}]
            yield f"validation-{i}-{bypass}", setup, mr(out=output, bypassDocumentValidation=bypass, limit=1), DB
    yield "out-string", [], mr(map=BY_KEY, out="target"), DB
    yield "out-empty", [], mr(source="empty", out="target"), DB


def capture(address, client):
    standalone(address, client)
    with client(address) as conn:
        conn.drop_database(DB)
        conn.drop_database(DEST)
        try:
            rows = capture_commands(address, client, DB, requests())
            rows += capture_commands(address, client, DB, inputs())
            rows += capture_pipeline(address, client, DB, [], operators())
            for name, setup, command, destination in outputs():
                rows += capture_commands(address, client, DB, [(name, setup, command)])
                rows += capture_pipeline(address, client, destination, [], [
                    (name + "-rows", {"find": "target", "sort": {"_id": 1}, "batchSize": 1}, [])])
            rows.extend(capture_wire(address, wire()))
            return rows
        finally:
            conn.drop_database(DB)
            conn.drop_database(DEST)


def map_reduce_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
