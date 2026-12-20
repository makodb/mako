"""Nearest-neighbor explain plans and measured distance cursor work."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import plans
from explain_facets_cases import normalize as aggregate_result
from geo_indexes_cases import create
from geo_near_cases import BASE, GEO, GLOBE, LIMIT, MATCH
from near_find_cases import (
    CENTER, DISTANCE, MAX, META, MIN, NEAR, PICK, PLANE, SPHERE, SPHERICAL, documents, near,
)
from text_explain_cases import normalize as query_result

DB = "explain_proximity"
CURSOR = "$geoNearCursor"
GEO_STAGES = {"GEO_NEAR_2D", "GEO_NEAR_2DSPHERE"}


def portable(cursor):
    # Each search expands successive rings of cells. The two engines
    # use different coverings. Check the FETCH and IXSCAN structure on
    # every ring and reconcile their counters with the query totals.
    def rings(root):
        docs = 0
        while root["stage"] not in GEO_STAGES:
            if "inputStage" not in root:
                return None
            docs += root.get("docsExamined", 0)
            root = root["inputStage"]
        children = root.pop("inputStages", [])
        if "inputStage" in root:
            assert not children
            children = [root.pop("inputStage")]
        shape = None
        keys = 0
        for entry in children:
            assert entry["stage"] == "FETCH"
            scan = entry["inputStage"]
            assert scan["stage"] == "IXSCAN"
            assert set(scan["indexBounds"]) == set(scan["keyPattern"])
            fields = ["stage", "keyPattern", "indexName", "isMultiKey", "multiKeyPaths",
                      "isUnique", "isSparse", "isPartial", "indexVersion", "direction", "filter"]
            child = {k: scan[k] for k in fields if k in scan}
            ordinary = {k: v for k, v in scan["indexBounds"].items()
                        if scan["keyPattern"][k] not in (PLANE, SPHERE)}
            if ordinary:
                child["indexBounds"] = ordinary
            current = {"stage": "FETCH", "inputStage": child}
            if "filter" in entry:
                current["filter"] = entry["filter"]
            assert shape is None or current == shape
            shape = current
            if "nReturned" in root:
                assert scan["keysExamined"] >= scan["nReturned"] >= 0
                assert scan["seeks"] >= 0 and entry["docsExamined"] >= entry["nReturned"] >= 0
                keys += scan["keysExamined"]
                docs += entry["docsExamined"]
        if shape:
            root["inputStage"] = shape
        return keys, docs

    plan = rings(cursor["queryPlanner"]["winningPlan"])
    if plan is not None and "executionStats" in cursor:
        stats = cursor["executionStats"]
        totals = rings(stats["executionStages"])
        assert totals == (stats["totalKeysExamined"], stats["totalDocsExamined"]), totals
        return True
    return False


def normalize(db, command, reply):
    if not reply.get("ok"):
        return
    if "stages" in reply and CURSOR in reply["stages"][0]:
        first = reply["stages"][0]
        cursor = first[CURSOR]
        measured = portable(cursor)
        reply["stages"][0] = {"$cursor": cursor, **{k: v for k, v in first.items() if k != CURSOR}}
        aggregate_result(db, command, reply)
        first = reply["stages"][0]
        cursor = first.pop("$cursor")
        reply["stages"][0] = {CURSOR: cursor, **first}
        if measured:
            cursor.pop("totalKeysExamined")
            cursor.pop("totalDocsExamined")
    elif "queryPlanner" in reply and "aggregate" not in command.get("explain", {}):
        measured = portable(reply)
        query_result(db, command, reply)
        if measured:
            reply.pop("totalKeysExamined")
            reply.pop("totalDocsExamined")
    elif "stages" in reply or "queryPlanner" in reply:
        aggregate_result(db, command, reply)


def reads(name, sphere):
    anchor = CENTER if sphere else [0, 0]
    base = near(value=anchor)
    queries = [
        base, {**base, "tag": 1}, {**base, "_id": 0}, {**base, "tag": 5},
        near(SPHERICAL, [0, 0]), near(NEAR, anchor, (MAX, 50000 if sphere else 3)),
        near(NEAR, anchor, (MIN, 25000 if sphere else 1), (MAX, 800000 if sphere else 5)),
        near(NEAR, anchor, (MAX, 0)),
    ]
    if sphere:
        queries += [
            near(NEAR, {**CENTER, MAX: 50000}),
            near(NEAR, {**CENTER, MIN: 25000, MAX: 800000}),
            near(SPHERICAL, {**CENTER, MAX: 0}),
        ]
    for i, predicate in enumerate(queries):
        for j, opts in enumerate([
            {}, {"projection": PICK}, {"skip": 2}, {"limit": 3},
            {"skip": 2, "limit": 3, "projection": PICK}, {"projection": META},
            {"sort": {"tag": 1}}, {"sort": PICK, "projection": PICK},
            {"returnKey": True}, {"showRecordId": True},
            {"sort": PICK, "skip": 1, "limit": 2, "projection": {"loc": 1}},
            {"sort": {"d": DISTANCE}}, {"hint": "g"},
        ]):
            for level in ["executionStats", "allPlansExecution" if j % 2 else "queryPlanner"]:
                yield f"{name}-find-{i}-{j}-{level}", {
                    "explain": {"find": name, "filter": predicate, **opts}, "verbosity": level,
                }


def sparse(name, sphere):
    for i, center in enumerate([
        [0, 90], [179, 2], [180, 0], [50, 30], [3, 4], [1, 0], [.001, 0], [0, .00017], [.12, .21],
    ]):
        for op in [SPHERICAL] if sphere else [NEAR, SPHERICAL]:
            for limit in [0, 1, 4]:
                yield f"{name}-sparse-{i}-{op}-{limit}", {
                    "explain": {"find": name, "filter": near(op, center), "limit": limit},
                    "verbosity": "executionStats",
                }


def specs(sphere):
    for i, options in enumerate([
        {}, {"maxDistance": 0}, {"spherical": True}, {"query": {"tag": 1}},
        {"includeLocs": "where", "distanceMultiplier": 2, "key": "loc"},
        {"minDistance": 0.25, "maxDistance": 400000 if sphere else 6},
        {"query": {"tag": 1, "_id": {"$gt": 3}}},
    ]):
        first = {GEO: {**(GLOBE if sphere else BASE), **options}}
        for j, suffix in enumerate([
            [], [MATCH], [LIMIT], [MATCH, LIMIT], [LIMIT, MATCH], [{"$skip": 2}, LIMIT],
            [{"$sort": PICK}], [{"$project": PICK}], [{"$project": META}], [{"$count": "n"}],
            [{"$group": {"_id": "$tag", "n": {"$sum": 1}}}],
            [{"$limit": 1}, {"$set": {"v": "$d"}}],
        ]):
            yield f"aggregate-{i}-{j}", [first, *suffix], {}


def cases():
    for name, sphere, empty in [
        ("flat", False, False), ("globe", True, False),
        ("flatEmpty", False, True), ("globeEmpty", True, True),
    ]:
        setup = [] if empty else [{"insert": name, "documents": documents(sphere)}]
        setup.append(create(name, key={"loc": SPHERE if sphere else PLANE}))
        for label, body in [*reads(name, sphere), *plans(name, specs(sphere)), *sparse(name, sphere)]:
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_proximity_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
