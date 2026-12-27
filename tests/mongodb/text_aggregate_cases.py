"""Native text metadata in pipelines, views, paged sorts and subpipelines."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from text_indexes_cases import KEY, TEXT
from text_options_cases import rows
from text_query_cases import BY_ID, CASE, MATCH, RANK, SCORE, SCORED, STRICT, find, query, seed

DB = "native_text_aggregate"
FIRST = {"$match": MATCH}
ID = {"$sort": BY_ID}
ORDER = {"$sort": RANK}
SHOW = {"$project": SCORED}
DOCS = list(rows())


def agg(stages, source="books", **options):
    return aggregate(stages, source=source, **options)


def setup():
    yield "reset", [], {"dropDatabase": 1}
    for name, opts in [
        ("plain", None), ("books", {}), ("hidden", {"hidden": True}),
        ("prefix", {"key": {"tag": -1, **KEY}}), ("partial", {"partialFilterExpression": {"tag": 1}}),
        ("weighted", {"key": {**KEY, "body": TEXT}, "weights": {"title": 3}}),
    ]:
        yield from seed(name, DOCS, opts)
    yield from seed("outer", [{"_id": 1}, {"_id": 2}], None)
    for name, stages in [("identity", []), ("filtered", [{"$match": {"tag": 1}}]),
                         ("matching", [FIRST]), ("ranked", [FIRST, ORDER, SHOW]),
                         ("forbidden", [{"$limit": 1}, FIRST])]:
        yield f"view-{name}", [], {"create": name, "viewOn": "books", "pipeline": stages}


def cases():
    for name in ["books", "weighted", "missing", "plain", "prefix", "partial", "hidden",
                 "identity", "filtered", "matching", "ranked", "forbidden"]:
        for i, predicate in enumerate([
            MATCH, {"tag": 1, **MATCH}, {"$and": [MATCH, {"tag": 1}]}, {"$or": [MATCH, {"_id": 9}]},
            query("blue sky"), query('"blue sky"'), query("blue -sky"), query("Blue", **{CASE: True}),
            query("the"), query("absent"),
        ]):
            for j, stages in enumerate([[ID, SHOW], [ORDER, SHOW], [{"$count": "n"}]]):
                yield f"lookup-{name}-{i}-{j}", agg([{"$match": predicate}, *stages], name), []
        for i, stages in enumerate([
            [FIRST], [FIRST, ID], [FIRST, {"$limit": 2}], [FIRST, {"$skip": 1}, {"$limit": 1}],
            [FIRST, {"$match": {"tag": 1}}, ID, SHOW], [{"$match": {"tag": 1}}, FIRST, ID],
            [{"$match": {}}, FIRST], [ID, FIRST], [FIRST, FIRST], [{"$project": {"title": 1}}, FIRST],
            [{"$skip": 0}, FIRST], [{"$limit": 1}, FIRST], [{"$match": {"$text": {}}}], [SHOW, ID], [ORDER],
            [ID, SHOW], [{"$group": {"_id": None, "v": {"$max": SCORE}}}],
        ]):
            yield f"placement-{name}-{i}", agg(stages, name), []
        for i, options in enumerate([
            {"hint": "search"}, {"hint": {"_id": 1}}, {"hint": {"$natural": 1}},
            STRICT, {"apiVersion": "1"}, {"allowDiskUse": False}, {"batch": 0}, {"batch": 2},
        ]):
            yield f"option-{name}-{i}", agg([FIRST], name, **options), []
        if name in ["identity", "filtered", "matching", "ranked", "forbidden"]:
            yield f"find-{name}", find(name, sort=BY_ID), []
            yield f"read-{name}", agg([ID], name), []


def scores():
    for name in ["books", "weighted"]:
        for i, stages in enumerate([
            [ID, SHOW], [SHOW, ID], [SHOW, ORDER], [ORDER, SHOW], [ORDER, {"$limit": 3}, SHOW],
            [{"$project": {"title": 1}}, ORDER, SHOW],
            [{"$unset": "title"}, ORDER, SHOW], [{"$set": {"s": SCORE}}, ORDER],
            [{"$replaceWith": {"_id": "$_id", "s": SCORE}}, ORDER, SHOW],
            [{"$project": {"s": {"$multiply": [SCORE, 2]}, "kind": {"$type": SCORE}}}, ID],
            [{"$match": {"$expr": {"$gt": [SCORE, 1]}}}, ID, SHOW],
            [{"$match": {"tag": 1}}, {"$addFields": {"s": SCORE}}, ID, SHOW],
            [ID, {"$unwind": "$title"}, SHOW],
            [{"$addFields": {"a": ["$title", "$tag"]}}, {"$unwind": {"path": "$a", "includeArrayIndex": "n"}},
             {"$sort": {**RANK, "n": 1}}, SHOW],
            [{"$group": {"_id": "$category", "s": {"$max": SCORE}}}, ID],
            [{"$group": {"_id": None, "s": {"$sum": SCORE}}}, SHOW],
            [{"$sort": {"tag": 1, "s": SCORE, "_id": -1}}, SHOW],
            [{"$sort": {"s": SCORE, "t": SCORE, "_id": 1}}, SHOW],
            [{"$facet": {"by_id": [ID, SHOW], "by_score": [ORDER, SHOW], "totals": [{"$count": "count"}]}}],
            [ID, {"$project": {"_id": 1, "title": 1, "s": SCORE}}, {"$sort": {"s": -1, "_id": 1}}],
            [{"$sort": {"s": {"$meta": "textScore", "x": 1}}}, SHOW],
        ]):
            for batch in [0, 1, 3]:
                yield f"page-{name}-{i}-{batch}", agg([FIRST, *stages], name, batch=batch), []
        for i, tail in enumerate([[SHOW], [ORDER], [ORDER, SHOW]]):
            yield f"strict-{name}-{i}", agg([FIRST, *tail], name, **STRICT), []


def subpipelines():
    for i, stages in enumerate([
        [FIRST, ORDER, SHOW], [FIRST, ID, SHOW], [FIRST, {"$count": "total"}],
        [{"$match": {**MATCH, "tag": 1}}, ID, SHOW], [{"$limit": 1}, FIRST],
        [FIRST, {"$match": {"$expr": {"$eq": ["$tag", "$$key"]}}}, ID, SHOW],
    ]):
        for name in ["books", "weighted", "missing", "prefix", "filtered"]:
            lookup = {"from": name, "as": "matched", "let": {"key": "$_id"}, "pipeline": stages}
            yield f"join-{i}-{name}", agg([{"$lookup": lookup}, ID], "outer"), []
            if i != 5:
                union = {"$unionWith": {"coll": name, "pipeline": stages}}
                yield f"union-{i}-{name}", agg([ID, union], "outer"), []
    yield "facet-text", agg([{"$facet": {"inside": [FIRST, ID, SHOW]}}]), []


def capture(address, client):
    def pipelines():
        yield from cases()
        yield from scores()
        yield from subpipelines()

    records = capture_commands(address, client, DB, setup())
    records += capture_pipeline(address, client, DB, [], pipelines())
    with client(address) as conn:
        conn.drop_database(DB)
    return records


def text_aggregate_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
