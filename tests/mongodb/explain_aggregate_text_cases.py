"""Text cursor plans, relevance dependencies, and downstream aggregation work."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import LIMIT, SKIP, plans
from explain_facets_cases import facet, normalize as normalize_plan
from explain_group_stages_cases import COUNT
from text_aggregate_cases import FIRST, ID, ORDER, SHOW, DOCS
from text_indexes_cases import KEY, TEXT, index
from text_query_cases import CASE, MATCH, SCORE, query

DB = "explain_aggregate_text"
TAG = {"$match": {"tag": 1}}
TITLE = {"$project": {"title": 1}}
ADD = {"$set": {"s": SCORE}}
GROUP = {"$group": {"_id": "$tag", "n": {"$sum": 1}}}
BEST = {"$group": {"_id": "$category", "s": {"$max": SCORE}}}
QUERIES = [
    MATCH, query("blue sky"), query('"blue sky"'), query("blue -sky"), query("the"),
    query("absent"), query("Blue", **{CASE: True}), {"tag": 1, **MATCH},
    {"$and": [MATCH, {"tag": 1}]}, {**MATCH, "tag": {"$gte": 1}},
    {"tag": 1, **query("blue sky")}, {**MATCH, "_id": {"$lt": 6}},
]


def text_work(root):
    """Keep physical text probes and row counts independent of private slot IDs."""
    measured = ("stage", "planNodeId", "nReturned", "numTested", "dupsTested", "dupsDropped",
                "indexName", "keysExamined", "seeks", "totalDocsExamined", "totalKeysExamined",
                "collectionSeeks", "indexSeeks", "indexesUsed")
    visits = []

    def visit(stage):
        visits.append({key: stage[key] for key in measured if key in stage})
        for key in ("inputStage", "outerStage"):
            if key in stage:
                visit(stage[key])
        for branch in stage.get("inputStages", []):
            visit(branch)

    while root["stage"] not in ("filter", "nlj", "unique"):
        root = root["inputStage"]
    visit(root)
    return visits


def normalize(db, command, reply):
    work = None
    if reply.get("explainVersion") == "2":
        cursor = reply["stages"][0]["$cursor"] if "stages" in reply else reply
        if "executionStats" in cursor:
            work = text_work(cursor["executionStats"]["executionStages"])
    normalize_plan(db, command, reply)
    if work:
        cursor = reply["stages"][0]["$cursor"] if "stages" in reply else reply
        cursor["executionStages"]["text"] = work


def specs(extended):
    for i, predicate in enumerate(QUERIES):
        for j, tail in enumerate([
            [], [LIMIT], [ORDER, SHOW], [SKIP, LIMIT], [ID, SHOW], [SHOW],
            [GROUP], [COUNT], [TAG, ID, LIMIT], [LIMIT, ADD], [BEST],
        ]):
            # A scored cursor visits tied candidates in unspecified order.
            # Run residual and phrase checks to completion before measuring
            # them. Limit counters stay repeatable for unfiltered terms.
            if tail == [LIMIT, ADD] and i not in (0, 1, 4, 5):
                tail = [ADD]
            yield f"term-{i}-{j}", [{"$match": predicate}, *tail], {}
    if not extended:
        return
    for i, suffix in enumerate([
        [ID], [ORDER], [ORDER, SKIP, LIMIT], [ID, LIMIT, SHOW], [LIMIT, SHOW],
        [SHOW, ID], [SHOW, ORDER], [SHOW, LIMIT], [SKIP, SHOW], [TAG],
        [ADD], [ADD, ORDER], [TITLE], [TITLE, ORDER], [ORDER, TITLE], [ID, TITLE],
        [{"$unset": "title"}], [{"$set": {"v": "$title"}}], [{"$unwind": "$title"}],
        [{"$project": {"v": {"$multiply": [SCORE, 2]}}}], [{"$replaceWith": {"s": SCORE}}],
        [{"$sort": {"tag": 1, "r": SCORE, "_id": -1}}, SHOW],
        [{"$sort": {"s": SCORE, "t": SCORE, "_id": 1}}, SHOW],
        [facet([ID, SHOW], [ORDER, LIMIT], [COUNT])], [facet([LIMIT], [COUNT])],
        [ID, GROUP], [ORDER, GROUP], [SKIP, LIMIT, GROUP], [SHOW, GROUP], [GROUP, SHOW],
        [{"$sortByCount": "$tag"}], [{"$group": {"_id": None, "s": {"$sum": SCORE}}}],
        [{"$match": {"$expr": {"$gt": [SCORE, 1]}}}, ID, SHOW],
        [{"$project": {"s": {"$literal": SCORE}}}], [FIRST],
    ]):
        yield f"stage-{i}", [FIRST, *suffix], {}
    for i, options in enumerate([
        {"hint": "search"}, {"hint": {"_id": 1}}, {"hint": {"$natural": 1}},
        {"allowDiskUse": False}, {"collation": {"locale": "simple"}},
    ]):
        yield f"option-{i}", [FIRST, ORDER, LIMIT], options
    for i, stages in enumerate([[TAG, FIRST], [ID, FIRST], [SHOW], [ORDER], [BEST]]):
        yield f"placement-{i}", stages, {}


def cases():
    for name, definition in [
        ("missing", None), ("plain", None), ("books", {}), ("hidden", {"hidden": True}),
        ("prefix", {"key": {"tag": -1, **KEY}}), ("suffix", {"key": {**KEY, "tag": 1}}),
        ("partial", {"partialFilterExpression": {"tag": 1}}),
        ("weighted", {"key": {**KEY, "body": TEXT}, "weights": {"title": 3}}),
        ("empty", {}),
    ]:
        setup = [{"dropDatabase": 1}] if name == "missing" else []
        if name not in ("missing", "empty"):
            setup.append({"insert": name, "documents": DOCS})
        if definition is not None:
            setup.append(index(name, **definition))
        for label, body in plans(name, specs(name in ("books", "weighted", "empty"))):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_aggregate_text_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
