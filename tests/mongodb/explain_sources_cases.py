"""Read-only plans for collection, catalog, query and session sources."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, PROJECT, SKIP, plans
from explain_aggregate_stages_cases import ADD, ROOT, SET
from explain_documents_cases import normalize

DB = "explain_sources"
ZERO = {"$sample": {"size": 0}}
SORT = {"$sort": {"name": 1}}
MISSING = {"$match": {"name": "unlisted"}}
FIRST = {"$limit": 1}
MATRIX = [
    [], [FIRST], [SKIP], [PROJECT, LIMIT], [ADD, SKIP], [SET, FIRST],
    [MISSING], [MISSING, LIMIT], [SORT], [SORT, SKIP, LIMIT],
    [ROOT, FIRST], [ZERO], [{"$project": {"name": 1, "_id": 0}}],
]
INDEX = {"$indexStats": {}}
CACHE = {"$planCacheStats": {}}
CATALOG = {"$listCatalog": {}}
STATS = {"$collStats": {"count": {}}}


def specs():
    for i, src in enumerate([INDEX, CACHE, CATALOG, STATS,
                              {"$collStats": {}}, {"$collStats": {"storageStats": {}}}]):
        for j, tail in enumerate(MATRIX):
            yield f"src-{i}-{j}", [src, *tail], {}
        for j, pipe in enumerate([[src, src], [LIMIT, src], [src, {"$invalid": {}}]]):
            yield f"position-{i}-{j}", pipe, {}
    for i, opts in enumerate([
        {"count": None}, {"storageStats": None}, {"count": 1}, {"storageStats": True},
        {"unknown": {}}, {"count": {"x": 1}}, {"count": {}, "storageStats": {}},
    ]):
        yield f"stats-{i}", [{"$collStats": opts}], {}
    for i, opts in enumerate([
        {"scale": 1}, {"scale": 2.5}, {"scale": -1}, {"scale": "1"}, {"verbose": True},
        {"numericOnly": True}, {"waitForLock": False}, {"other": True}, {"verbose": 1},
        {"numericOnly": True, "waitForLock": False, "scale": 8, "verbose": True},
    ]):
        yield f"storage-{i}", [{"$collStats": {"storageStats": opts}}], {}
    for i, src in enumerate([
        {"$planCacheStats": {"allHosts": v}} for v in [False, True, 1]
    ] + [{"$indexStats": {"x": 1}}, {"$listCatalog": 1}, {"$planCacheStats": {"y": 0}}]):
        yield f"opts-{i}", [src], {}
    for i, match in enumerate([{"name": "_id_"}, {"ns": DB + ".events"},
                               {"count": 3}, {"count": {"$gt": 1}}, {"name": {"$in": ["a", "b"]}}]):
        for j, src in enumerate([CACHE, INDEX, STATS, CATALOG]):
            # Index enumeration order can change between server processes.
            # Require all matching keys so source counts stay deterministic.
            tail = LIMIT if src == INDEX else FIRST
            yield f"match-{i}-{j}", [src, {"$match": match}, PROJECT, tail], {}


def admin_specs():
    for i, src in enumerate([
        {"$queryStats": {}}, {"$queryStats": {"transformIdentifiers": None}},
        {"$querySettings": {}}, {"$querySettings": {"showDebugQueryShape": True}},
        {"$listLocalSessions": {"users": [{"db": "test", "user": "absent"}]}},
    ]):
        for j, tail in enumerate(MATRIX):
            yield f"admin-{i}-{j}", [src, *tail], {}
    for i, opt in enumerate([{}, {"allUsers": True}, {"users": []}, {"users": [], "allUsers": True},
                             {"users": [{"db": "db1", "user": "first"}, {"user": "second", "db": "db2"}]}]):
        yield f"local-{i}", [{"$listLocalSessions": opt}, ZERO], {}
    for i, opt in enumerate([{}, {"localOps": True}, {"idleConnections": True, "allUsers": True},
                             {"targetAllNodes": True}, {"idleCursors": 0}, {"unknown": False},
                             {name: False for name in ["allUsers", "idleCursors", "idleConnections",
                                                       "idleSessions", "localOps", "backtrace",
                                                       "truncateOps", "targetAllNodes"]}]):
        yield f"current-{i}", [{"$currentOp": opt}, ZERO], {}
    for i, stage in enumerate([CACHE, INDEX, STATS, CATALOG, {"$listLocalSessions": {}},
                               {"$queryStats": {}}, {"$querySettings": {}}, {"$currentOp": {}}]):
        yield f"placement-{i}", [stage, ZERO], {}


def cases():
    setup = [
        {"create": "events"},
        {"insert": "events", "documents": [{"_id": i, "n": 5 - i} for i in range(3)]},
        {"createIndexes": "events", "indexes": [{"name": "a", "key": {"n": 1}},
                                               {"name": "b", "key": {"k": -1}}]},
    ]
    for name in ("events", "absent"):
        for label, body in plans(name, specs()):
            yield label, setup, body
            setup = []
    for label, body in plans(1, admin_specs()):
        yield label, [], {**body, "$db": "admin"}
    for label, body in plans("events", admin_specs()):
        yield label, [], body


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize)
        finally:
            conn.drop_database(DB)


def explain_sources_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
