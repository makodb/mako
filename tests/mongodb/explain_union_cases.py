"""Nested, lazy union branches and their independently measured cursors."""
from bson import Int64
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, BY_ID, SORT, KEY, plans
from explain_aggregate_stages_cases import SET, KEY_MATCH, COMPUTE, ROOT, UNWIND, ADD
from explain_count_cases import INDEX, NAMED, prepare
from explain_group_stages_cases import COUNT, GROUP, measured
from explain_groups_cases import query as native
from explain_facets_cases import facet, normalize as facets
from explain_graph_lookup_cases import FOREIGN, graph
from text_explain_cases import normalize as classic

DB = "explain_union"


def normalize_branch(db, command, spec):
    for stage in spec["pipeline"]:
        if "$cursor" in stage:
            cursor = stage["$cursor"]
            planner = cursor["queryPlanner"]
            assert "optimizedPipeline" not in planner
            body = {"aggregate": spec["coll"]}
            run = "nReturned" in stage
            assert ("executionStats" in cursor) == run
            if "queryPlan" in planner["winningPlan"]:
                stage["$cursor"] = native(db, body, cursor, run)
            else:
                cursor.update(explainVersion="1", ok=1., command={**body, "$db": db.name})
                classic(db, {"explain": body, "verbosity": command.get("verbosity")}, cursor)
        if "nReturned" in stage:
            assert isinstance(stage["nReturned"], Int64)
            assert isinstance(stage.pop("executionTimeMillisEstimate"), Int64)
            if "$sort" in stage:
                assert stage.pop("totalDataSizeSortedBytesEstimate") >= 0
                assert stage.pop("spilledDataStorageSize") >= 0
            if "$group" in stage:
                measured(stage)
        nested(db, command, stage)


def nested(db, command, stage):
    if "$unionWith" in stage:
        normalize_branch(db, command, stage["$unionWith"])
    for branch in stage.get("$facet", {}).values():
        for child in branch:
            nested(db, command, child)


def normalize(db, command, reply):
    for stage in reply.get("stages", []):
        nested(db, command, stage)
    facets(db, command, reply)


def union(name, pipe):
    spec = {} if name is None else {"coll": name}
    return {"$unionWith": {**spec, "pipeline": pipe}}


def specs(foreign):
    branch = union(foreign, [])
    for i, right in enumerate([
        [], [KEY_MATCH], [PROJECT], [SET], [ROOT], [COUNT], [KEY_MATCH, COUNT],
        [SORT, LIMIT], [KEY_MATCH, SORT, SKIP], [GROUP], [SET, GROUP], [UNWIND],
        [KEY_MATCH, PROJECT, LIMIT], [{"$match": {"_id": 3}}, ADD], [BY_ID, SKIP, PROJECT],
        [graph(foreign, maxDepth=0)], [branch], [LIMIT, branch, COUNT],
    ]):
        for j, tail in enumerate([[], [LIMIT], [{"$limit": 18}], [COUNT], [SKIP, SORT, LIMIT]]):
            yield f"branch-{i}-{j}", [union(foreign, right), *tail], {}
    for i, prefix in enumerate([[], [SET], [KEY_MATCH], [GROUP], [SKIP, LIMIT], [PROJECT], [BY_ID]]):
        for j, tail in enumerate([[KEY_MATCH], [PROJECT], [COMPUTE], [SET], [ROOT], [SET, KEY_MATCH],
                                  [GROUP], [KEY], [SKIP, LIMIT], [SORT], [branch, LIMIT]]):
            yield f"suffix-{i}-{j}", [*prefix, {"$unionWith": foreign}, *tail], {}
    for i, edge in enumerate([union("absent", []), union(None, [{"$documents": FOREIGN}]),
                              union(None, [{"$documents": FOREIGN}, PROJECT, LIMIT]),
                              facet([branch, COUNT], [branch, LIMIT]), union(foreign, [branch, SET])]):
        for j, tail in enumerate([[], [LIMIT], [COUNT]]):
            yield f"edge-{i}-{j}", [edge, *tail], {}


def cases():
    for i, (schema, populated, indexes) in enumerate([
        (None, False, []), ({}, False, []), ({}, True, []), ({}, True, [INDEX]),
        ({"clusteredIndex": NAMED}, True, [INDEX]),
    ]):
        name, foreign = f"left{i}", f"right{i}"
        setup = [*prepare(name, schema, populated, indexes), {"insert": foreign, "documents": FOREIGN}]
        if indexes:
            setup.append({"createIndexes": foreign, "indexes": indexes})
        for label, body in plans(name, specs(foreign)):
            yield label, setup, body
            setup = []
    setup = [{"insert": "edges", "documents": FOREIGN}]
    for label, body in plans(1, ((label, [{"$documents": FOREIGN}, *stages], opts)
                                 for label, stages, opts in specs("edges"))):
        yield label, setup, body
        setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_union_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
