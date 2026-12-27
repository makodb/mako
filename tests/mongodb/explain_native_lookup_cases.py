"""Native equality lookup plans and combined outer and foreign work."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import KEY, LIMIT, SKIP, PROJECT, SORT, plans
from explain_aggregate_stages_cases import SET, KEY_MATCH, PRESERVE
from explain_count_cases import INDEX, NAMED, prepare
from explain_graph_lookup_cases import FOREIGN
from explain_group_stages_cases import COUNT, GROUP
from explain_lookup_cases import EDGE, IDS, lookup, normalize

DB = "explain_native_lookup"
EMPTY = {"$match": {"k": {"$in": []}}}
MISS = {"$match": {"k": 99}}
POINT = {"$match": {"_id": 6}}


def specs(foreign, view):
    basic = lookup(foreign)
    alt = lookup(foreign, local="n", key="_id")
    absent = lookup("absent")
    for i, (stage, opts) in enumerate([
        (basic, {}), (basic, {"allowDiskUse": False}), (absent, {}), (alt, {}),
        (lookup(foreign, local="missing"), {}), (lookup(foreign, key="prev"), {}),
    ]):
        for j, prefix in enumerate([
            [], [KEY_MATCH], [MISS], [EMPTY], [POINT], [SKIP, LIMIT],
            [PROJECT], [KEY], [SORT], [SORT, LIMIT], [GROUP],
        ]):
            yield f"before-{i}-{j}", [*prefix, stage], opts
        for j, tail in enumerate([
            [LIMIT], [SKIP, LIMIT], [SET], [KEY_MATCH], [SORT], [PROJECT], [KEY],
            [IDS], [EDGE], [COUNT], [GROUP], [absent], [alt], [basic], [basic, GROUP],
            [lookup(foreign, [])],
        ]):
            yield f"after-{i}-{j}", [stage, *tail], opts
    for i, stage in enumerate([basic, alt, lookup(view), lookup(view, [PROJECT])]):
        for j, prefix in enumerate([[], [KEY_MATCH], [POINT], [SET], [PRESERVE], [GROUP]]):
            yield f"view-{i}-{j}", [*prefix, stage], {}
    for i, local in enumerate(["n", "x", "_id", "missing", "k"]):
        for j, target in enumerate(["k", "_id"]):
            stage = lookup(foreign, local=local, key=target)
            classic = lookup(foreign, [], local, target)
            for t, pipe in enumerate([
                [stage], [stage, stage], [stage, SET], [classic],
                [lookup(foreign, [LIMIT], local, target)],
                [lookup(foreign, [COUNT], local, target)],
                [lookup(foreign, [PROJECT], local, target)],
            ]):
                yield f"keys-{i}-{j}-{t}", pipe, {}
    for i, tail in enumerate([[GROUP, basic], [GROUP, alt], [GROUP, COUNT], [SORT, LIMIT],
                              [alt, SET], [SET, basic], [KEY_MATCH, GROUP], [KEY_MATCH, COUNT]]):
        yield f"nested-{i}", [basic, *tail], {}


def cases():
    for i, (schema, populated, indexes, right, keys) in enumerate([
        (None, False, [], {}, []), ({}, False, [], {}, [INDEX]), ({}, True, [], {}, []),
        ({}, True, [INDEX], {}, [INDEX]), ({"clusteredIndex": NAMED}, True, [INDEX], {}, []),
        ({}, True, [], {"clusteredIndex": NAMED}, []),
    ]):
        name, foreign, view = f"left{i}", f"right{i}", f"filtered{i}"
        setup = [*prepare(name, schema, populated, indexes), {"create": foreign, **right},
                 {"insert": foreign, "documents": FOREIGN},
                 {"create": view, "viewOn": foreign, "pipeline": [KEY_MATCH]}]
        if keys:
            setup.append({"createIndexes": foreign, "indexes": keys})
        for label, body in plans(name, specs(foreign, view)):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_native_lookup_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
