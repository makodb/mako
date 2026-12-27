"""Index filter commands, catalog lifecycle, index selection and cache invalidation."""
from bson import Binary, Decimal128, Int64

from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from plan_cache_stats_cases import ID, MULTI, SETUP, STABLE, warm

DB = "plan_cache_filter_probe"
SET = "planCacheSetFilter"
LIST = "planCacheListFilters"
CLEAR = "planCacheClearFilters"
READ = {LIST: "c"}
RESET = {CLEAR: "c"}
OTHER = {"createIndexes": "c", "indexes": [{"key": {"n": 1}, "name": "other"}]}


def select(indexes, query=None, **options):
    return {SET: "c", "query": {"k": 1} if query is None else query, "indexes": indexes, **options}


def commands():
    yield "initial", SETUP, READ
    for name in [SET, LIST, CLEAR]:
        for i, target in enumerate([
            1, Int64(1), 0.5, None, True, {}, [], Binary(bytes(16), 4), "", ".dot", "a\x00b", "a.b",
            "x" * 260, "a$b", "missing", "v", "alias", "c", "empty",
        ]):
            for j, options in enumerate([{}, {"help": True}, {"query": 1}, {"writeConcern": {}}]):
                yield f"target-{name}-{i}-{j}", [], {name: target, **options}
        for i, options in enumerate([
            {"help": 1}, {"help": None}, {"help": "yes"}, {"help": True, "writeConcern": 1},
            {"apiVersion": "2"}, {"apiVersion": "1", "apiStrict": True}, {"apiStrict": True},
            {"apiVersion": "1", "apiStrict": False}, {"apiVersion": "1", "apiDeprecationErrors": True},
            {"comment": {"value": 4}}, {"junk": True},
            *[{"readConcern": arg} for arg in [1, None, {}, {"level": "invalid"}, {"level": "local"},
                                                {"level": "majority"}, {"level": "snapshot"}, {"level": "available"}]],
            *[{"writeConcern": arg} for arg in [None, 1, {}, {"w": 1}]],
            *[{"maxTimeMS": arg} for arg in [None, "slow", 0.5, -1, 0, 100000]],
        ]):
            yield f"envelope-{name}-{i}", [], {name: "c", "query": {}, "indexes": ["other"], **options}
        for i, options in enumerate([
            {"projection": {}}, {"collation": {}}, {"sort": {}}, {"indexes": ["candidate"]},
            {"sort": {}, "indexes": ["candidate"]}, {"query": {}}, {"query": 7, "indexes": []},
        ]):
            yield f"fields-{name}-{i}", [RESET], {name: "c", **options}
        for i, options in enumerate([
            *[{k: v} for k in ["query", "projection", "sort", "collation"] for v in [None, True, 0, "", [], [1], {}]],
            {"query": {"$no": 1}}, {"query": {"k": {"$bad": 1}}}, {"query": {"k": {"$in": 1}}},
            {"query": {"$expr": {"$eq": ["$k", 3]}}}, {"sort": {"k": 2}}, {"sort": {"$natural": 1}},
            {"projection": {"k": 1, "n": 0}}, {"collation": {"locale": "simple"}}, {"collation": {"bad": 4}},
            {"query": {"$no": 1}, "projection": None}, {"sort": 1, "collation": 4},
        ]):
            yield f"shape-{name}-{i}", [RESET], {name: "c", "query": {}, "indexes": ["candidate"], **options}

    for i, indexes in enumerate([
        None, False, 1, "name", {"k": 1}, [], [{}], [True], ["a", False], ["ok", {}], [None], [[]],
        [Decimal128("1.5")], [Binary(b"abc")], [{"invalid": 2}, {"k": 0}], [""], ["a\x00b"], ["unknown"],
        [{"k": "hashed"}], [{"k": {"nested": 1}}], ["a", "a"], [{"k": 1}, {"k": 1.0}, {"k": Int64(1)}],
        [{"b": 1, "a": 1}, {"a": 1, "b": 1}], ["a", {"z": -1}, {"a": 1}, "a", {"z": -1}],
    ]):
        yield f"indexes-{i}", [RESET, select(["old"])], select(indexes)
        yield f"listed-{i}", [], READ
    for i, options in enumerate([
        {"sort": {"$natural": -1}}, {"sort": {"k": 1}}, {"sort": {"_id": -1}}, {"projection": {"_id": 1}},
        {"projection": {"k": 1, "_id": 0}}, {"collation": {"locale": "simple"}}, {"query": []},
        {"query": {"k": {"$eq": "value"}}}, {"query": MULTI}, {"query": ID}, {"query": {"k": {"$in": [1, 2]}}},
    ]):
        yield f"listed-shape-{i}", [RESET, select(["candidate"], **options)], READ
        yield f"removed-shape-{i}", [{CLEAR: "c", "query": {"k": 1}, **options}], READ
    original = select(["candidate"])
    for i, q in enumerate([{"k": "test"}, {"k": {"$eq": 20}}, {"k": 0.0}, {"k": Int64(5)}]):
        yield f"replace-{i}", [RESET, original, select(["next"], q)], READ
        yield f"clear-{i}", [{CLEAR: "c", "query": {"k": 42}}], READ
    for i, options in enumerate([{"query": {"n": 1}}, {"query": MULTI}, {"sort": {"k": 1}},
                                 {"projection": {"_id": 1}}]):
        yield f"retain-{i}", [RESET, original, select(["other"], **options),
                             {CLEAR: "c", "query": {"k": 1}, **options}], READ
    for i, change in enumerate([
        {"planCacheClear": "c"}, OTHER, {"collMod": "c", "index": {"name": "candidate", "hidden": True}},
        {"dropIndexes": "c", "index": "candidate"},
    ]):
        yield f"ddl-{i}", [change], READ
    rename = {"renameCollection": DB + ".c", "to": DB + ".d", "$db": "admin"}
    yield "rename", [rename], {LIST: "d"}
    yield "rename-source", [], READ
    yield "recreate", [{"drop": "d"}, {"create": "d"}], {LIST: "d"}
    yield "cross", [{"dropDatabase": 1, "$db": DB + "_target"}, {"create": "c"}, original,
                    {**rename, "to": DB + "_target.c"}], {**READ, "$db": DB + "_target"}
    yield "cleanup", [{"dropDatabase": 1, "$db": DB + "_target"}, {"create": "c"}, original,
                      {"dropDatabase": 1}, {"create": "c"}], READ



def planning():
    cache = aggregate([{"$planCacheStats": {}}, *STABLE], 0, "c")
    access = aggregate([{"$indexStats": {}}, {"$project": {"name": 1, "ops": "$accesses.ops"}},
                        {"$sort": {"name": 1}}], 0, "c")
    allow = select(["candidate"], MULTI)
    deny = select(["missing"], MULTI)
    reset = {"planCacheClear": "c"}
    for kind in ["find", "aggregate"]:
        request = warm(MULTI, kind)
        for i, steps in enumerate([
            [RESET, reset, request], [allow], [request], [request], [deny], [request],
            [allow, request], [select(["other"])], [{CLEAR: "c", "query": {"n": 2}}],
            [RESET], [request], [RESET], [{CLEAR: "c", "query": MULTI}],
        ]):
            yield f"cached-{kind}-{i}", cache, steps
    yield "counter-start", access, [OTHER, RESET]
    for qid, query in enumerate([{"k": 2}, {"_id": 2}, {"_id": {"$gte": 3}}, MULTI]):
        for fid, chosen in enumerate([["missing"], ["candidate"], [{"k": 1}], ["_id_"], [{"_id": 1}]]):
            yield f"filter-{qid}-{fid}", access, [RESET, select(chosen, query)]
            for i, request in enumerate([
                warm(query), warm(query, "aggregate"), {"count": "c", "query": query},
                {"distinct": "c", "key": "n", "query": query},
                {**warm(query), "hint": "missing"}, {**warm(query, "aggregate"), "hint": "missing"},
                {"count": "c", "query": query, "hint": "missing"},
                {**warm(query), "hint": {"$natural": -1}}, {**warm(query), "hint": "other"},
                {"update": "c", "updates": [{"q": query, "u": {"$set": {"n": 1}}, "multi": True, "hint": "missing"}]},
                {"findAndModify": "c", "query": query, "update": {"$set": {"n": 1}}, "hint": "missing"},
            ]):
                yield f"operation-{qid}-{fid}-{i}", access, [request]
    for i, shape in enumerate([
        {"sort": {"k": 1}}, {"sort": {"_id": 1}},
        {"projection": {"_id": 1}}, {"projection": {"k": 1, "_id": 0}},
    ]):
        for j, chosen in enumerate([["missing"], ["candidate"], ["_id_"]]):
            for kind in ["find", "aggregate"]:
                yield f"filtered-{i}-{j}-{kind}", access, [
                    RESET, select(chosen, MULTI, **shape), warm(MULTI, kind, **shape)]
                yield f"unfiltered-{i}-{j}-{kind}", access, [warm(MULTI, kind)]
    for i, chosen in enumerate([["candidate"], ["other"], ["missing"]]):
        query = {"k": 1, "n": 1}
        yield f"competing-{i}", access, [RESET, select(chosen, query), warm(query), warm(query, "aggregate")]
    for i, chosen in enumerate([["candidate"], ["missing"]]):
        query = {"k": i + 1}
        yield f"delete-{i}", access, [RESET, select(chosen, query),
                                      {"delete": "c", "deletes": [{"q": query, "limit": 1, "hint": "missing"}]}]


def capture(address, client):
    return (capture_commands(address, client, DB, commands()) +
            capture_pipeline(address, client, DB, SETUP, planning()))


def driver_checks(address, client):
    details = []
    with client(address) as connection:
        db = connection[DB]
        for command in SETUP + [OTHER]:
            db.command(command)
        # MongoDB returns the outer set of filters and the names in each
        # filter in unspecified order. Preserve BSON order inside patterns.
        for field in ["k", "n", "unindexed"]:
            db.command(select(["other", "candidate", "other", {"n": 1}, {"k": 1}], {field: 1}))
        listed = db.command(READ)["filters"]
        assert len(listed) == 3
        assert sorted(next(iter(row["query"])) for row in listed) == ["k", "n", "unindexed"]
        for row in listed:
            assert row["indexes"][:2] == [{"k": 1}, {"n": 1}]
            assert sorted(row["indexes"][2:]) == ["candidate", "other"]
        details.append(len(listed))
        db.command(RESET)
        for choice in [["missing"], ["other"], ["candidate"], [{"k": Int64(1)}]]:
            db.command(select(choice))
            for value in [None, 2, "value", {"$eq": 2}, {"$in": [2]}, {"$gte": 1}]:
                for hint in [None, {"$natural": -1}, "other"]:
                    query = {"k": value}
                    request = warm(query)
                    if hint is not None:
                        request["hint"] = hint
                    plan = db.command({"explain": request, "verbosity": "queryPlanner"})["queryPlanner"]
                    winning = plan["winningPlan"]
                    scan = winning.get("inputStage", winning)
                    details.append((choice, query, hint, plan["indexFilterSet"], winning["stage"],
                                    scan.get("indexName")))
        db.command(RESET)
        for shape in [{"sort": {"k": -1}}, {"projection": {"_id": 0, "k": 1}}]:
            db.command(select(["missing"], **shape))
            query = {"k": 3}
            for strict in [True, False]:
                request = warm(query, **shape)
                result = db.command({**request, "hint": "absent", "apiStrict": strict, "apiVersion": "1"})
                details.append(result["cursor"]["firstBatch"])
            db.command(RESET)
        # Existing cursors continue with their pinned plan after a change.
        db.command(select(["candidate"], MULTI))
        with db.c.find(MULTI, batch_size=1) as cursor:
            first = next(cursor)
            db.command(select(["missing"], MULTI))
            details.append([first, *cursor])
        db.command(RESET)
    return details


def plan_cache_filters_cases(addresses, client):
    count = compare_pipeline(addresses, client, capture)
    actual, expected = [driver_checks(address, client) for address in addresses]
    for left, right in zip(actual, expected, strict=True):
        assert left == right, (left, right)
    return count + len(expected)
