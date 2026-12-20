"""Graph traversal over a real foreign namespace during aggregation explain."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, BY_ID, plans
from explain_aggregate_stages_cases import SET, KEY_MATCH
from explain_count_cases import INDEX, NAMED, prepare
from explain_group_stages_cases import COUNT, GROUP
from explain_facets_cases import facet, normalize

DB = "explain_graph_lookup"
FOREIGN = [{"_id": i, "k": i % 3, "prev": i - 1, "n": i + 1} for i in range(9)]
UNWIND = {"$unwind": "$items"}
PRESERVE = {"$unwind": {"path": "$items", "preserveNullAndEmptyArrays": True,
                        "includeArrayIndex": "position"}}
EDGE = {"$match": {"items.k": 1}}


def graph(name, start="$_id", key="_id", path="prev", **opts):
    return {"$graphLookup": {"from": name, "startWith": start, "connectToField": key,
                             "connectFromField": path, "as": "items", **opts}}


def specs(foreign):
    stages = [graph(foreign), graph(foreign, maxDepth=0), graph(foreign, "$k", depthField="hop"),
              graph(foreign, "$n", maxDepth=2, depthField="edge.depth", restrictSearchWithMatch={"k": 1}),
              graph(foreign, 4), graph(foreign, [1, 3]), graph(foreign, {"$add": ["$k", 1]}),
              graph(foreign, "$k", "k", "k", maxDepth=4), graph(foreign, "$notThere"),
              graph("absent"), graph(foreign, "$n", key="prev", path="_id", maxDepth=2)]
    for i, stage in enumerate(stages):
        for j, suffix in enumerate([[], [PROJECT], [COUNT], [EDGE], [UNWIND], [PRESERVE],
                                    [UNWIND, LIMIT], [UNWIND, EDGE], [PRESERVE, SKIP, LIMIT],
                                    [PRESERVE, COUNT], [UNWIND, {"$group": {"_id": "$items.k"}}]]):
            yield f"traverse-{i}-{j}", [stage, *suffix], {}
    for i, prefix in enumerate([
        [KEY_MATCH], [BY_ID, LIMIT], [LIMIT], [SET], [GROUP, BY_ID], [{"$match": {"_id": 6}}],
        [{"$match": {"k": 1, "_id": {"$lt": 6}}}],
        [{"$match": {"k": {"$gte": 1}}}, BY_ID, SKIP, LIMIT],
    ]):
        for j, tail in enumerate([[], [UNWIND], [PRESERVE, LIMIT], [COUNT], [EDGE]]):
            yield f"before-{i}-{j}", [*prefix, graph(foreign), *tail], {}
    for i, branch in enumerate([[], [UNWIND], [PRESERVE, EDGE], [COUNT], [LIMIT, COUNT]]):
        yield f"facet-{i}", [facet([graph(foreign), *branch], [LIMIT])], {}


def cases():
    for i, (schema, populated, indexes) in enumerate([
        (None, False, []), ({}, False, []), ({}, True, []), ({}, True, [INDEX]),
        ({"clusteredIndex": NAMED}, True, [INDEX]),
    ]):
        name, foreign = f"left{i}", f"right{i}"
        setup = [*prepare(name, schema, populated, indexes), {"insert": foreign, "documents": FOREIGN}]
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


def explain_graph_lookup_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
