"""Native group plans. Compare logical nodes and actual per-group row counts."""
from bson import BSON, Int64
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, SORT, BY_ID, KEY, plans
from explain_group_stages_cases import GROUP, COUNT, FREQUENCY, BASIC, N, RANK, P, PLAIN, ADD, UNWIND
from explain_group_stages_cases import normalize as classic, measured
from explain_count_cases import SCHEMAS, prepare
from text_explain_cases import stage as classic_plan, trials

DB = "explain_groups"
GLOBAL = {"$group": {"_id": None, "sum": {"$sum": "$n"}}}
KEYED = {"$group": {"_id": "$k", "v": {"$sum": 1}}}
COUNTS = {"$group": {"_id": None, "x": {"$sum": 1}}}
AVG = {"$group": {"_id": "$n", "x": {"$avg": "$k"}}}
ARRAY = {"$group": {"_id": "$k", "a": {"$push": "$$ROOT"}}}


def execution(stage):
    # Slot numbers, instructions, yields and allocation sizes are specific
    # to the executing engine. Keep the physical group nodes and spills.
    groups = []
    output = {k: stage[k] for k in ("stage", "planNodeId", "nReturned")}
    # The top physical join includes work from both inputs. A hash join
    # also has a projection that supplies an empty array on a miss.
    lookup = {}
    if stage["stage"] in ("mkobj", "mkbson"):
        join = stage["inputStage"]
        if join["stage"] == "project":
            join = join["inputStage"]
        if join["stage"] in ("hash_lookup", "nlj") and join["planNodeId"] == stage["planNodeId"]:
            fields = ("stage", "totalDocsExamined", "totalKeysExamined", "collectionScans",
                      "collectionSeeks", "indexScans", "indexSeeks", "indexesUsed")
            if join["stage"] == "hash_lookup":
                fields += ("usedDisk", "spilledRecords", "spilledBytesApprox")
            lookup["lookup"] = {k: join[k] for k in fields}
    while stage:
        assert isinstance(stage["stage"], str) and isinstance(stage["planNodeId"], int)
        assert stage["nReturned"] >= 0
        if stage["stage"] == "group":
            # A group that only emits its key can omit the accumulator map.
            assert isinstance(stage.get("expressions", {}), dict)
            assert isinstance(stage["groupBySlots"], list)
            groups.append({k: stage[k] for k in ("planNodeId", "nReturned", "usedDisk", "spills", "spilledRecords")})
        stage = stage.get("inputStage")
    return {**output, "groups": groups, **lookup}


def query(db, body, response, run):
    planner = response["queryPlanner"]
    assert planner["namespace"] == f'{db.name}.{body["aggregate"]}'
    assert planner["indexFilterSet"] is False and isinstance(planner["rejectedPlans"], list)
    plan = planner["winningPlan"]
    assert plan["isCached"] is False
    slots = plan["slotBasedPlan"]
    assert isinstance(slots["slots"], str) and slots["stages"].strip()
    logical = plan["queryPlan"]
    result = {"parsedQuery": planner["parsedQuery"],
              "winningPlan": {"isCached": False, "queryPlan": logical}}
    if planner["rejectedPlans"]:
        result["rejectedPlans"] = [classic_plan(plan) for plan in planner["rejectedPlans"]]
    assert ("executionStats" in response) == run
    if run:
        stats = response["executionStats"]
        assert stats["executionSuccess"]
        result.update({key: stats[key] for key in ("nReturned", "totalKeysExamined", "totalDocsExamined")})
        result["executionStages"] = execution(stats["executionStages"])
        if "allPlansExecution" in stats:
            trials(result, stats)
    return result


def normalize(db, command, reply):
    if reply.get("explainVersion") != "2":
        classic(db, command, reply)
        return
    direct = "aggregate" in command
    body = command if direct else command["explain"]
    original = reply["command"]
    if direct:
        original.pop("lsid", None)
    assert BSON.encode(original) == BSON.encode({**body, "$db": db.name})
    run = not direct and command.get("verbosity") != "queryPlanner"
    if "stages" in reply:
        stages = reply["stages"]
        cursor = stages[0]["$cursor"]
        assert "optimizedPipeline" not in cursor["queryPlanner"]
        stages[0]["$cursor"] = query(db, body, cursor, run)
        for stage in stages:
            assert ("nReturned" in stage) == run
            if run:
                assert isinstance(stage["nReturned"], Int64)
                assert isinstance(stage.pop("executionTimeMillisEstimate"), Int64)
                if "$sort" in stage:
                    assert stage.pop("totalDataSizeSortedBytesEstimate") >= 0
                    assert stage.pop("spilledDataStorageSize") >= 0
                if "$group" in stage:
                    measured(stage)
        result = {"stages": stages}
    else:
        assert reply["queryPlanner"]["optimizedPipeline"] is True
        result = {**query(db, body, reply, run), "optimizedPipeline": True}
    reply.clear()
    reply.update(result, command=original)


def pipelines():
    for i, group in enumerate([COUNT, FREQUENCY, GROUP, GLOBAL, KEYED, COUNTS, PLAIN, AVG, ARRAY, BASIC, N, RANK, P]):
        for j, suffix in enumerate([[], [LIMIT], [SKIP, LIMIT], [ADD], [PROJECT], [SORT, LIMIT],
                                    [COUNT], [GLOBAL], [UNWIND]]):
            yield f"end-{i}-{j}", [group, *suffix], {}
    filters = [
        {"n": 3}, {"k": 0}, {"k": {"$gte": 1}}, {"k": 99}, {"_id": 5},
        {"_id": {"$eq": 5}}, {"_id": {"$gte": 5}}, {"n": {"$gt": 3}},
        {"k": {"$lte": 1}, "n": 2}, {"_id": {"$lt": 4}},
    ]
    for i, before in enumerate([
        *[[{"$match": predicate}] for predicate in filters],
        [LIMIT], [SKIP], [SKIP, LIMIT], [SORT], [SORT, LIMIT], [BY_ID], [PROJECT], [KEY],
        [SORT, PROJECT], [PROJECT, LIMIT],
    ]):
        for j, group in enumerate([COUNT, GROUP, KEYED, GLOBAL, COUNTS, AVG]):
            yield f"prefix-{i}-{j}", [*before, group], {}
    for i, pipe in enumerate([[GROUP, GLOBAL], [COUNT], [FREQUENCY], [GROUP, LIMIT], [PLAIN]]):
        for j, opts in enumerate([{"allowDiskUse": True}, {"allowDiskUse": False}, {"hint": {"$natural": -1}},
                                  {"comment": "plan"}, {"collation": {"locale": "simple"}}]):
            yield f"opts-{i}-{j}", pipe, opts


def cases():
    for name, options, populated, indexes in [*SCHEMAS[1:], SCHEMAS[0]]:
        setup = list(prepare(name, options, populated, indexes))
        for label, body in plans(name, pipelines()):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_groups_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
