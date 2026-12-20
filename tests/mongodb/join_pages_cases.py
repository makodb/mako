"""Outer scan continuation across the join's row and byte page boundaries."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from explain_aggregate_cases import BY_ID, KEY, LIMIT
from explain_count_cases import NAMED
from explain_facets_cases import facet
from explain_graph_lookup_cases import FOREIGN, graph
from explain_group_stages_cases import COUNT
from explain_union_cases import union, normalize

DB = "join_pages"
ROWS = [{"_id": (i * 109) % 237, "n": i, "k": i % 9} for i in range(237)]
RIGHT = [{"_id": i + 1000, "n": i, "k": i % 9} for i in range(111)]
EDGES = graph("edges", "$k", maxDepth=0)
EXPAND = {"$unwind": "$items"}
APPEND = union("right", [])
BY_N = {"$sort": {"n": 1, "_id": 1}}
KEY_MATCH = {"$match": {"k": 3}}
MID = {"$match": {"_id": {"$gte": 5, "$lt": 222}}}


def setup(name, cluster, wide):
    yield {"create": name, **({"clusteredIndex": NAMED} if cluster else {})}
    yield {"insert": name, "documents": ROWS}
    if wide:
        # Send the text once and let each server expand the stored rows.
        yield {"update": name, "updates": [{"q": {}, "u": {"$set": {"payload": "p" * 12500}}, "multi": True}]}
    yield {"insert": "right", "documents": RIGHT}
    yield {"insert": "edges", "documents": FOREIGN}


def page_plans(name, cluster, wide):
    changes = list(setup(name, cluster, wide))
    for i, before in enumerate([[], [MID], [BY_ID], [MID, BY_ID], [{"$skip": 100}]]):
        for j, tail in enumerate([[EDGES], [EDGES, EXPAND, COUNT], [APPEND, COUNT],
                                  [facet([EDGES, EXPAND, COUNT], [LIMIT])],
                                  [APPEND, KEY_MATCH, KEY, COUNT], [APPEND, {"$limit": 238}]]):
            # Preserve the outer query's natural order or force reverse scans.
            for order in ([{}, {"hint": {"$natural": -1}}] if i < 2 else [{}]):
                cmd = aggregate([*before, *tail], source=name, **order)
                label = f"{name}-scan-{i}-{j}-{len(order)}"
                yield label, changes, {"explain": cmd, "verbosity": "executionStats"}
                changes = []


def read_cases(name):
    for i, suffix in enumerate([
        [APPEND, KEY_MATCH], [APPEND, {"$set": {"alias": "$k"}}, {"$match": {"alias": 2}}],
        [APPEND, {"$replaceWith": "$$ROOT"}, {"$project": {"k": 1, "n": 1}}],
        [EDGES, EXPAND, {"$match": {"items._id": 3}}],
        [APPEND, {"$unset": "k"}, {"$match": {"k": {"$exists": False}}}],
        [APPEND, {"$project": {"n": 1, "key": "$k"}}, {"$match": {"key": 8}}],
        [APPEND, {"$set": {"z": {"$sum": ["$n", "$k"]}}}, {"$match": {"z": {"$gt": 210}}}],
    ]):
        pipe = [*suffix, BY_N, {"$limit": 32}, {"$unset": "payload"}]
        for batch in (0, 1, 31):
            yield f"{name}-read-{i}-{batch}", aggregate(pipe, batch, name), []
    # Both limits expire on the same row. Starting the middle branch would
    # attempt to evaluate a division by zero.
    bad = {"$set": {"x": {"$divide": [1, "$n"]}}}
    for batch in (0, 1, 3, 4):
        yield f"{name}-stop-{batch}", aggregate([LIMIT, union("right", [bad]), LIMIT], batch, name), []


def capture(address, client):
    records = []
    with client(address) as conn:
        for cluster, wide in ((False, False), (True, False), (False, True), (True, True)):
            name = f"rows{int(cluster)}{int(wide)}"
            # Serial replay shares one store across all four setups.
            database = f"{DB}_{name}"
            conn.drop_database(database)
            try:
                records.extend(capture_commands(address, client, database, page_plans(name, cluster, wide),
                                                normalize, independent_setups=True))
                records.extend(capture_pipeline(address, client, database, [], read_cases(name)))
            finally:
                conn.drop_database(database)
    return records


def join_pages_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
