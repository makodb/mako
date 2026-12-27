"""Classic foreign reads, cache reuse and joined output statistics."""
from bson import Int64
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, PROJECT, SORT, plans
from explain_aggregate_stages_cases import SET, KEY_MATCH, PRESERVE
from explain_count_cases import INDEX, NAMED, prepare
from explain_facets_cases import facet, normalize as branches
from explain_graph_lookup_cases import FOREIGN
from explain_group_stages_cases import COUNT, GROUP

DB = "explain_lookup"
UNWIND = {"$unwind": "$joined"}
KEEP = {"$unwind": {"path": "$joined", "preserveNullAndEmptyArrays": True,
                    "includeArrayIndex": "pos"}}
EDGE = {"$match": {"joined.k": 1}}
IDS = {"$project": {"joined._id": 1, "_id": 0}}
CORRELATED = {"$match": {"$expr": {"$eq": ["$k", "$$outer"]}}}


def lookup(name, pipe=None, local="k", key="k", **opts):
    spec = {"as": "joined", **opts}
    if name:
        spec["from"] = name
    if local:
        spec.update(localField=local, foreignField=key)
    if pipe is not None:
        spec["pipeline"] = pipe
    return {"$lookup": spec}


def metrics(stage):
    if "$lookup" in stage:
        run = "nReturned" in stage
        for name in ("totalDocsExamined", "totalKeysExamined", "collectionScans"):
            assert (name in stage) == run
            if run:
                assert isinstance(stage[name], Int64) and stage[name] >= 0
        assert ("indexesUsed" in stage) == run
        if run:
            assert stage["indexesUsed"] == sorted(set(stage["indexesUsed"]))
    for branch in stage.get("$facet", {}).values():
        for child in branch:
            metrics(child)


def normalize(db, command, reply):
    for stage in reply.get("stages", []):
        metrics(stage)
    branches(db, command, reply)


def specs(foreign):
    basic = lookup(foreign)
    empty = lookup(foreign, [])
    once = lookup(foreign, [], None)
    correlated = lookup(foreign, [CORRELATED], None, let={"outer": "$k"})
    docs = lookup(None, [{"$documents": FOREIGN}, LIMIT], None)
    variants = [
        empty, lookup("absent", []), lookup(foreign, [], "n", "_id"),
        lookup(foreign, [], "missing"), lookup(foreign, [], "k", "prev"),
        lookup(foreign, [PROJECT, LIMIT]), lookup(foreign, [KEY_MATCH]),
        lookup(foreign, [GROUP]), lookup(foreign, [COUNT]),
        lookup(foreign, [SET], let={"tag": 1, "x": {"$add": ["$n", 3]}}),
        once, lookup(foreign, [KEY_MATCH], None), lookup(foreign, [LIMIT], None),
        lookup(foreign, [{"$match": {"_id": 3}}], None), lookup(foreign, [COUNT], None),
        lookup(foreign, [KEY_MATCH, PROJECT, LIMIT], None), correlated,
        lookup(foreign, [PROJECT], None, let={"outer": "$k"}), docs,
    ]
    for i, stage in enumerate(variants):
        for j, suffix in enumerate([[], [UNWIND], [KEEP], [UNWIND, EDGE], [KEEP, EDGE],
                                    [EDGE], [COUNT], [PROJECT], [GROUP], [IDS], [KEY_MATCH],
                                    [LIMIT], [SKIP, LIMIT], [UNWIND, LIMIT], [UNWIND, EDGE, LIMIT]]):
            yield f"foreign-{i}-{j}", [stage, *suffix], {}
    for i, stage in enumerate([basic, empty, correlated, once]):
        for j, prefix in enumerate([[SET], [PRESERVE], [GROUP], [PROJECT, SET]]):
            if i == 0 and prefix == [GROUP]:
                continue
            for k, suffix in enumerate([[], [COUNT], [LIMIT], [UNWIND]]):
                yield f"after-{i}-{j}-{k}", [*prefix, stage, *suffix], {}
    for i, stage in enumerate([basic, empty, once, correlated]):
        for j, suffix in enumerate([[UNWIND], [UNWIND, EDGE], [KEEP, LIMIT], [UNWIND, SORT, LIMIT]]):
            yield f"stream-{i}-{j}", [stage, *suffix], {}
        if i:
            yield f"facet-{i}", [facet([stage, COUNT], [LIMIT])], {}
            yield f"pair-{i}", [stage, empty, COUNT], {}


def cases():
    for i, (schema, populated, indexes, foreign_index) in enumerate([
        (None, False, [], False), ({}, False, [], True), ({}, True, [], False),
        ({}, True, [INDEX], True), ({"clusteredIndex": NAMED}, True, [INDEX], False),
    ]):
        name, foreign = f"left{i}", f"right{i}"
        setup = [*prepare(name, schema, populated, indexes), {"insert": foreign, "documents": FOREIGN}]
        if foreign_index:
            setup.append({"createIndexes": foreign, "indexes": [INDEX]})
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


def explain_lookup_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
